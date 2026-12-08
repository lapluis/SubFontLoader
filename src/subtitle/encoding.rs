use std::path::Path;

use anyhow::{Context, Result, bail};
use encoding_rs::{BIG5, EUC_KR, Encoding, GB18030, SHIFT_JIS, UTF_16BE, UTF_16LE, WINDOWS_1252};

pub fn read_subtitle_text(path: &Path) -> Result<String> {
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;

    decode_subtitle_bytes(&bytes).with_context(|| format!("failed to decode {}", path.display()))
}

pub fn decode_subtitle_bytes(bytes: &[u8]) -> Result<String> {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8(rest.to_vec()).context("invalid UTF-8 after BOM");
    }

    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        let (text, had_errors) = UTF_16LE.decode_without_bom_handling(rest);
        if had_errors {
            bail!("invalid UTF-16 LE sequence");
        }

        return Ok(text.into_owned());
    }

    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        let (text, had_errors) = UTF_16BE.decode_without_bom_handling(rest);
        if had_errors {
            bail!("invalid UTF-16 BE sequence");
        }

        return Ok(text.into_owned());
    }

    let utf8 = std::str::from_utf8(bytes).ok();
    if let Some(text) = utf8
        && !bytes.contains(&0)
    {
        return Ok(text.to_owned());
    }

    let utf16 = try_decode_bomless_utf16(bytes);
    match (utf8, utf16) {
        (Some(utf8_text), Some((utf16_text, utf16_struct))) => {
            let utf8_struct = ass_structure_score(utf8_text);
            if utf16_struct > utf8_struct {
                return Ok(utf16_text);
            }
            return Ok(utf8_text.to_owned());
        }
        (Some(utf8_text), None) => return Ok(utf8_text.to_owned()),
        (None, Some((utf16_text, _))) => return Ok(utf16_text),
        (None, None) => {}
    }

    for hinted in detect_ass_charset_encodings(bytes) {
        let (text, had_errors) = hinted.decode_without_bom_handling(bytes);
        if !had_errors {
            return Ok(text.into_owned());
        }
    }

    if let Some(best_cjk) = decode_best_legacy_cjk(bytes) {
        return Ok(best_cjk);
    }

    let (win1252_text, win1252_errors) = WINDOWS_1252.decode_without_bom_handling(bytes);
    if !win1252_errors && !contains_undefined_win1252_bytes(bytes) {
        return Ok(win1252_text.into_owned());
    }

    let (text, _, _) = GB18030.decode(bytes);
    Ok(text.into_owned())
}

fn try_decode_bomless_utf16(bytes: &[u8]) -> Option<(String, usize)> {
    let mut trimmed = bytes;
    while trimmed.ends_with(&[0, 0]) {
        trimmed = &trimmed[..trimmed.len() - 2];
    }
    if trimmed.len() < 4 || !trimmed.len().is_multiple_of(2) || !trimmed.contains(&0) {
        return None;
    }

    let mut best: Option<(String, usize, i64)> = None;
    for encoding in [UTF_16LE, UTF_16BE] {
        let (cow, had_errors) = encoding.decode_without_bom_handling(trimmed);
        if had_errors {
            continue;
        }
        if has_disallowed_utf16_controls(&cow) {
            continue;
        }
        let struct_score = ass_structure_score(&cow);
        if struct_score == 0 {
            continue;
        }
        let plausibility = utf16_text_plausibility(&cow) + (struct_score as i64) * 16;
        if plausibility <= 0 {
            continue;
        }
        if best.as_ref().is_none_or(|(_, best_struct, best_score)| {
            (struct_score, plausibility) > (*best_struct, *best_score)
        }) {
            best = Some((cow.into_owned(), struct_score, plausibility));
        }
    }

    best.map(|(text, struct_score, _)| (text, struct_score))
}

fn has_disallowed_utf16_controls(text: &str) -> bool {
    text.chars().any(|ch| {
        let code = ch as u32;
        ch == '\0'
            || ch == '\u{FFFD}'
            || (ch.is_control() && !matches!(ch, '\r' | '\n' | '\t'))
            || (0x0080..=0x009F).contains(&code)
    })
}

fn ass_structure_score(text: &str) -> usize {
    let mut score = 0usize;
    for raw_line in text.lines().take(256) {
        let line = raw_line.trim_start_matches('\u{FEFF}').trim();
        if line.is_empty() {
            continue;
        }
        if let Some(sec) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let sec = sec.trim();
            if sec.eq_ignore_ascii_case("Script Info")
                || sec.eq_ignore_ascii_case("V4+ Styles")
                || sec.eq_ignore_ascii_case("V4 Styles")
                || sec.eq_ignore_ascii_case("Events")
                || sec.eq_ignore_ascii_case("Fonts")
                || sec.eq_ignore_ascii_case("Graphics")
            {
                score += 6;
            } else if sec.is_ascii() {
                score += 2;
            }
            continue;
        }

        for prefix in [
            "Format:",
            "Style:",
            "Dialogue:",
            "Comment:",
            "Title:",
            "ScriptType:",
            "PlayResX:",
            "PlayResY:",
            "WrapStyle:",
        ] {
            if line
                .get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
            {
                score += 4;
                break;
            }
        }
    }
    score
}

fn utf16_text_plausibility(text: &str) -> i64 {
    let mut score = 0i64;
    for ch in text.chars() {
        let code = ch as u32;
        if matches!(ch, '\r' | '\n' | '\t') || (' '..='~').contains(&ch) {
            score += 2;
        } else if (0x3000..=0x30FF).contains(&code)
            || (0x4E00..=0x9FFF).contains(&code)
            || (0xAC00..=0xD7A3).contains(&code)
            || (0xFF01..=0xFF5E).contains(&code)
            || (0x00A0..=0x024F).contains(&code)
        {
            score += 3;
        } else if (0xE000..=0xF8FF).contains(&code) || code >= 0xF0000 {
            score -= 15;
        } else if (0x3400..=0x4DBF).contains(&code) || code >= 0x20000 {
            score -= 2;
        } else {
            score -= 1;
        }
    }
    score
}

fn contains_undefined_win1252_bytes(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .any(|&b| matches!(b, 0x81 | 0x8D | 0x8F | 0x90 | 0x9D))
}

fn decode_best_legacy_cjk(bytes: &[u8]) -> Option<String> {
    let candidates = [GB18030, BIG5, SHIFT_JIS, EUC_KR];
    let mut best: Option<(i64, String)> = None;

    for encoding in candidates {
        let (cow, had_errors) = encoding.decode_without_bom_handling(bytes);
        if had_errors {
            continue;
        }

        let text = cow.into_owned();
        let score = score_legacy_cjk_candidate(encoding, &text);
        if score > 0
            && best
                .as_ref()
                .is_none_or(|(best_score, _)| score > *best_score)
        {
            best = Some((score, text));
        }
    }

    best.map(|(_, text)| text)
}

fn score_legacy_cjk_candidate(encoding: &'static Encoding, text: &str) -> i64 {
    let mut score = 0i64;
    let mut utf8_buf = [0u8; 4];
    let mut enc_buf = [0u8; 8];
    let mut encoder = encoding.new_encoder();

    for ch in text.chars() {
        if ch.is_ascii() {
            if ch.is_ascii_control() && !matches!(ch, '\r' | '\n' | '\t') {
                score -= 20;
            }
            continue;
        }

        let code = ch as u32;
        if ch == '\u{FFFD}'
            || (0x0080..=0x009F).contains(&code)
            || (0xE000..=0xF8FF).contains(&code)
            || code >= 0xF0000
        {
            score -= 18;
            continue;
        }

        if (0xFF61..=0xFF9F).contains(&code) {
            score -= 4;
            continue;
        }

        if (0x3400..=0x4DBF).contains(&code) || code >= 0x20000 {
            score -= 5;
            continue;
        }

        let is_common_cjk_punct_or_fw = (0x3000..=0x303F).contains(&code)
            || (0xFF01..=0xFF5E).contains(&code)
            || matches!(
                ch,
                '—' | '…' | '·' | '“' | '”' | '‘' | '’' | '※' | '♪' | '★' | '☆'
            );

        if encoding == GB18030 {
            score += score_gb18030_char(ch, &mut encoder, &mut utf8_buf, &mut enc_buf);
        } else if encoding == BIG5 {
            score += score_big5_char(ch, &mut encoder, &mut utf8_buf, &mut enc_buf);
        } else if encoding == SHIFT_JIS {
            score += score_shift_jis_char(
                ch,
                code,
                is_common_cjk_punct_or_fw,
                &mut encoder,
                &mut utf8_buf,
                &mut enc_buf,
            );
        } else if encoding == EUC_KR {
            score += score_euc_kr_char(
                ch,
                code,
                is_common_cjk_punct_or_fw,
                &mut encoder,
                &mut utf8_buf,
                &mut enc_buf,
            );
        }
    }

    score
}

fn encode_single_char_to_two_bytes(
    ch: char,
    encoder: &mut encoding_rs::Encoder,
    utf8_buf: &mut [u8; 4],
    enc_buf: &mut [u8; 8],
) -> Option<(u8, u8)> {
    let s = ch.encode_utf8(utf8_buf);
    let (result, _, written) = encoder.encode_from_utf8_without_replacement(s, enc_buf, false);
    if matches!(result, encoding_rs::EncoderResult::InputEmpty) && written == 2 {
        Some((enc_buf[0], enc_buf[1]))
    } else {
        None
    }
}

fn score_gb18030_char(
    ch: char,
    encoder: &mut encoding_rs::Encoder,
    utf8_buf: &mut [u8; 4],
    enc_buf: &mut [u8; 8],
) -> i64 {
    let Some((lead, trail)) = encode_single_char_to_two_bytes(ch, encoder, utf8_buf, enc_buf)
    else {
        return -6;
    };
    if (0xB0..=0xD7).contains(&lead) && (0xA1..=0xFE).contains(&trail) {
        6
    } else if (0xA1..=0xA3).contains(&lead) && (0xA1..=0xFE).contains(&trail) {
        5
    } else if (0xD8..=0xF7).contains(&lead) && (0xA1..=0xFE).contains(&trail) {
        2
    } else if (0xA4..=0xA9).contains(&lead) && (0xA1..=0xFE).contains(&trail) {
        1
    } else if trail.is_ascii_alphabetic() {
        // Western Latin-1 high byte followed by ASCII letter (e.g. "Señorita", "Straße")
        -8
    } else {
        -3
    }
}

fn score_big5_char(
    ch: char,
    encoder: &mut encoding_rs::Encoder,
    utf8_buf: &mut [u8; 4],
    enc_buf: &mut [u8; 8],
) -> i64 {
    let Some((lead, trail)) = encode_single_char_to_two_bytes(ch, encoder, utf8_buf, enc_buf)
    else {
        return -6;
    };
    if (0xA4..=0xC6).contains(&lead) && !(lead == 0xC6 && trail >= 0xA1) {
        6
    } else if (0xA1..=0xA3).contains(&lead) {
        5
    } else if (0xC9..=0xF9).contains(&lead) {
        if trail.is_ascii_alphabetic() { -6 } else { 1 }
    } else {
        -6
    }
}

fn score_shift_jis_char(
    ch: char,
    code: u32,
    is_common_cjk_punct_or_fw: bool,
    encoder: &mut encoding_rs::Encoder,
    utf8_buf: &mut [u8; 4],
    enc_buf: &mut [u8; 8],
) -> i64 {
    if (0x3040..=0x309F).contains(&code) || (0x30A0..=0x30FF).contains(&code) {
        return 8;
    }
    if is_common_cjk_punct_or_fw {
        return 5;
    }
    let Some((lead, trail)) = encode_single_char_to_two_bytes(ch, encoder, utf8_buf, enc_buf)
    else {
        return -5;
    };
    if (0x88..=0x98).contains(&lead) {
        5
    } else if (0x81..=0x84).contains(&lead) {
        4
    } else if ((0x99..=0x9F).contains(&lead) || (0xE0..=0xEA).contains(&lead))
        && !trail.is_ascii_alphabetic()
    {
        2
    } else {
        -5
    }
}

fn score_euc_kr_char(
    ch: char,
    code: u32,
    is_common_cjk_punct_or_fw: bool,
    encoder: &mut encoding_rs::Encoder,
    utf8_buf: &mut [u8; 4],
    enc_buf: &mut [u8; 8],
) -> i64 {
    if (0xAC00..=0xD7A3).contains(&code) {
        return 8;
    }
    if is_common_cjk_punct_or_fw {
        return 5;
    }
    let Some((lead, _)) = encode_single_char_to_two_bytes(ch, encoder, utf8_buf, enc_buf) else {
        return -5;
    };
    if (0xA1..=0xAC).contains(&lead) {
        4
    } else if (0xCA..=0xFD).contains(&lead) {
        2
    } else {
        -4
    }
}

fn detect_ass_charset_encodings(bytes: &[u8]) -> Vec<&'static Encoding> {
    let mut counts: Vec<(&'static Encoding, usize)> = Vec::new();
    let mut in_styles = false;
    let mut format_fields: Option<(usize, usize)> = None;

    for raw_line in bytes.split(|&byte| byte == b'\n') {
        let line = raw_line.trim_ascii();
        if let Some(section) = line.strip_prefix(b"[").and_then(|s| s.strip_suffix(b"]")) {
            let section = section.trim_ascii();
            in_styles = section.eq_ignore_ascii_case(b"V4+ Styles")
                || section.eq_ignore_ascii_case(b"V4 Styles");
            continue;
        }

        if !in_styles {
            continue;
        }

        if let Some(rest) = strip_prefix_bytes_ci(line, b"Format:") {
            let fields = rest
                .split(|&byte| byte == b',')
                .map(|field| field.trim_ascii())
                .collect::<Vec<_>>();
            format_fields = fields
                .iter()
                .position(|field| field.eq_ignore_ascii_case(b"Encoding"))
                .map(|encoding_idx| (fields.len(), encoding_idx));
            continue;
        }

        let Some((field_count, encoding_idx)) = format_fields else {
            continue;
        };
        let Some(rest) = strip_prefix_bytes_ci(line, b"Style:") else {
            continue;
        };
        let fields = rest
            .splitn(field_count, |&byte| byte == b',')
            .collect::<Vec<_>>();
        if fields.len() != field_count {
            continue;
        }

        if let Some(encoding) = charset_id_to_encoding(fields[encoding_idx].trim_ascii()) {
            record_encoding_vote(&mut counts, encoding);
        }
    }

    if counts.is_empty() {
        detect_inline_fe_charsets(bytes, &mut counts);
    }

    counts.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    counts.into_iter().map(|(enc, _)| enc).collect()
}

fn detect_inline_fe_charsets(bytes: &[u8], counts: &mut Vec<(&'static Encoding, usize)>) {
    for idx in 0..bytes.len() {
        let slice = &bytes[idx..];
        let Some(after_fe) = strip_prefix_bytes_ci(slice, b"\\fe") else {
            continue;
        };
        let digits_len = after_fe
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits_len > 0
            && let Some(encoding) = charset_id_to_encoding(&after_fe[..digits_len])
        {
            record_encoding_vote(counts, encoding);
        }
    }
}

fn record_encoding_vote(counts: &mut Vec<(&'static Encoding, usize)>, encoding: &'static Encoding) {
    if let Some((_, count)) = counts
        .iter_mut()
        .find(|(existing, _)| *existing == encoding)
    {
        *count += 1;
    } else {
        counts.push((encoding, 1));
    }
}

fn charset_id_to_encoding(value: &[u8]) -> Option<&'static Encoding> {
    match value {
        b"128" => Some(SHIFT_JIS),
        b"129" => Some(EUC_KR),
        b"134" => Some(GB18030),
        b"136" => Some(BIG5),
        _ => None,
    }
}

fn strip_prefix_bytes_ci<'a>(line: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    let actual = line.get(..prefix.len())?;
    actual
        .eq_ignore_ascii_case(prefix)
        .then(|| &line[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_utf16_bytes(text: &str, big_endian: bool, with_bom: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        if with_bom {
            bytes.extend_from_slice(if big_endian { b"\xFE\xFF" } else { b"\xFF\xFE" });
        }
        for unit in text.encode_utf16() {
            let pair = if big_endian {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            };
            bytes.extend_from_slice(&pair);
        }
        bytes
    }

    #[test]
    fn decodes_utf8_with_and_without_bom() -> Result<()> {
        let mut bom_bytes = b"\xEF\xBB\xBF".to_vec();
        bom_bytes.extend_from_slice("你好ASS".as_bytes());
        assert_eq!(decode_subtitle_bytes(&bom_bytes)?, "你好ASS");
        assert_eq!(decode_subtitle_bytes("你好ASS".as_bytes())?, "你好ASS");
        Ok(())
    }

    #[test]
    fn utf8_with_stray_nul_byte_is_not_misidentified_as_bomless_utf16() -> Result<()> {
        let sample = "[Script Info]\nTitle: 正常UTF-8字幕\0\n[Events]\nFormat: Style, Text\nDialogue: Default,你好世界\n";
        assert_eq!(sample.len() % 2, 0);
        assert_eq!(decode_subtitle_bytes(sample.as_bytes())?, sample);
        Ok(())
    }

    #[test]
    fn rejects_invalid_utf8_after_bom() {
        let bad = b"\xEF\xBB\xBF\xFF\xFE";
        assert!(decode_subtitle_bytes(bad).is_err());
    }

    #[test]
    fn decodes_utf16_le_and_be_with_and_without_bom() -> Result<()> {
        let sample = "[Script Info]\nTitle: 字幕\n";
        assert_eq!(
            decode_subtitle_bytes(&to_utf16_bytes(sample, false, true))?,
            sample
        );
        assert_eq!(
            decode_subtitle_bytes(&to_utf16_bytes(sample, true, true))?,
            sample
        );
        assert_eq!(
            decode_subtitle_bytes(&to_utf16_bytes(sample, false, false))?,
            sample
        );
        assert_eq!(
            decode_subtitle_bytes(&to_utf16_bytes(sample, true, false))?,
            sample
        );
        Ok(())
    }

    #[test]
    fn decodes_bomless_utf16_with_cjk_heavy_dialogue_zero_low_bytes_and_trailing_nul() -> Result<()>
    {
        let long_cjk = "一　最　开　言　가　대　저　这是一段非常长的中文字幕对白内容用于测试高比例汉字与全角空格排版场景"
            .repeat(12);
        let sample = format!(
            "[Script Info]\nTitle: 一　最　开\n[Events]\nFormat: Style, Text\nDialogue: Default,{long_cjk}\n"
        );

        let mut le_bytes = to_utf16_bytes(&sample, false, false);
        le_bytes.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(decode_subtitle_bytes(&le_bytes)?, sample);

        let mut be_bytes = to_utf16_bytes(&sample, true, false);
        be_bytes.extend_from_slice(&[0, 0]);
        assert_eq!(decode_subtitle_bytes(&be_bytes)?, sample);
        Ok(())
    }

    #[test]
    fn decodes_gb18030_without_bom() -> Result<()> {
        let sample = "[V4+ Styles]\nFormat: Name, Fontname\nStyle: Default,微软雅黑\n";
        let (encoded, _, had_errors) = GB18030.encode(sample);
        assert!(!had_errors);
        assert_eq!(decode_subtitle_bytes(&encoded)?, sample);
        Ok(())
    }

    #[test]
    fn decodes_big5_using_ass_encoding_hint() -> Result<()> {
        let sample = concat!(
            "[V4+ Styles]\n",
            "Format: Name, Fontname, Encoding\n",
            "Style: Default,微軟正黑體,136\n",
        );
        let (encoded, _, had_errors) = BIG5.encode(sample);
        assert!(!had_errors);
        assert_eq!(decode_subtitle_bytes(&encoded)?, sample);
        Ok(())
    }

    #[test]
    fn decodes_shift_jis_using_ass_encoding_hint() -> Result<()> {
        let sample = concat!(
            "[V4+ Styles]\n",
            "Format: Name, Fontname, Encoding\n",
            "Style: Default,ＭＳ Ｐゴシック,128\n",
        );
        let (encoded, _, had_errors) = SHIFT_JIS.encode(sample);
        assert!(!had_errors);
        assert_eq!(decode_subtitle_bytes(&encoded)?, sample);
        Ok(())
    }

    #[test]
    fn decodes_unhinted_big5_shift_jis_euc_kr_and_win1252() -> Result<()> {
        let big5_sample = concat!(
            "[Script Info]\n",
            "Title: 繁體中文字幕測試\n",
            "[V4+ Styles]\n",
            "Format: Name, Fontname, Encoding\n",
            "Style: Default,微軟正黑體,1\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,「歡迎觀看這部動畫，請確認字體顯示正常！」\n",
        );
        let (big5_bytes, _, big5_err) = BIG5.encode(big5_sample);
        assert!(!big5_err);
        assert_eq!(decode_subtitle_bytes(&big5_bytes)?, big5_sample);

        let sjis_sample = concat!(
            "[Script Info]\n",
            "Title: 日本語字幕テスト\n",
            "[V4+ Styles]\n",
            "Format: Name, Fontname, Encoding\n",
            "Style: Default,ＭＳ Ｐゴシック,1\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,おはようございます、今日もいい天気ですね。\n",
        );
        let (sjis_bytes, _, sjis_err) = SHIFT_JIS.encode(sjis_sample);
        assert!(!sjis_err);
        assert_eq!(decode_subtitle_bytes(&sjis_bytes)?, sjis_sample);

        let euckr_sample = concat!(
            "[Script Info]\n",
            "Title: 한국어 자막 테스트\n",
            "[V4+ Styles]\n",
            "Format: Name, Fontname, Encoding\n",
            "Style: Default,맑은 고딕,1\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,안녕하세요, 자막 폰트 확인을 시작합니다.\n",
        );
        let (euckr_bytes, _, euckr_err) = EUC_KR.encode(euckr_sample);
        assert!(!euckr_err);
        assert_eq!(decode_subtitle_bytes(&euckr_bytes)?, euckr_sample);

        let win1252_sample = concat!(
            "[Script Info]\n",
            "Title: Western Legacy Test\n",
            "[V4+ Styles]\n",
            "Format: Name, Fontname, Encoding\n",
            "Style: Default,Arial,1\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,Señorita Müller visited Café Straße — naïve résumé!\n",
        );
        let (win1252_bytes, _, win1252_err) = WINDOWS_1252.encode(win1252_sample);
        assert!(!win1252_err);
        assert_eq!(decode_subtitle_bytes(&win1252_bytes)?, win1252_sample);

        Ok(())
    }
}
