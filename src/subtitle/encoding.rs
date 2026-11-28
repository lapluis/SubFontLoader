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

    if let Some(text) = try_decode_bomless_utf16(bytes) {
        return Ok(text);
    }

    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(text.to_owned());
    }

    if let Some(hinted) = detect_ass_charset_encoding(bytes) {
        let (text, had_errors) = hinted.decode_without_bom_handling(bytes);
        if !had_errors {
            return Ok(text.into_owned());
        }
    }

    for encoding in [GB18030, BIG5, SHIFT_JIS, EUC_KR, WINDOWS_1252] {
        let (text, had_errors) = encoding.decode_without_bom_handling(bytes);
        if !had_errors {
            return Ok(text.into_owned());
        }
    }

    let (text, _, _) = GB18030.decode(bytes);
    Ok(text.into_owned())
}

fn try_decode_bomless_utf16(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 2 || !bytes.len().is_multiple_of(2) || !bytes.contains(&0) {
        return None;
    }

    let mut even_zeros = 0usize;
    let mut odd_zeros = 0usize;
    for (idx, &byte) in bytes.iter().enumerate() {
        if byte == 0 {
            if idx % 2 == 0 {
                even_zeros += 1;
            } else {
                odd_zeros += 1;
            }
        }
    }

    let encoding = if odd_zeros > even_zeros {
        UTF_16LE
    } else if even_zeros > odd_zeros {
        UTF_16BE
    } else {
        return None;
    };

    let (text, had_errors) = encoding.decode_without_bom_handling(bytes);
    (!had_errors).then(|| text.into_owned())
}

fn detect_ass_charset_encoding(bytes: &[u8]) -> Option<&'static Encoding> {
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
            return Some(encoding);
        }
    }

    detect_inline_fe_charset(bytes)
}

fn detect_inline_fe_charset(bytes: &[u8]) -> Option<&'static Encoding> {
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
            return Some(encoding);
        }
    }

    None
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
}
