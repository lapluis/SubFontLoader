use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use encoding_rs::{BIG5, EUC_KR, Encoding, GB18030, SHIFT_JIS, UTF_16BE};
use ttf_parser::{Face, PlatformId, Tag, name::Name, name_id};

const ALIAS_NAME_IDS: &[u16] = &[
    name_id::FAMILY,
    name_id::TYPOGRAPHIC_FAMILY,
    name_id::WWS_FAMILY,
    name_id::FULL_NAME,
    name_id::POST_SCRIPT_NAME,
];
pub(crate) const INDEX_NAME_IDS: &[u16] = &[
    name_id::FAMILY,
    name_id::SUBFAMILY,
    name_id::FULL_NAME,
    name_id::POST_SCRIPT_NAME,
    name_id::TYPOGRAPHIC_FAMILY,
    name_id::TYPOGRAPHIC_SUBFAMILY,
    name_id::WWS_FAMILY,
    name_id::WWS_SUBFAMILY,
];

pub fn is_family_name_id(name_id: u16) -> bool {
    matches!(
        name_id,
        name_id::FAMILY | name_id::TYPOGRAPHIC_FAMILY | name_id::WWS_FAMILY
    )
}

pub fn is_gdi_family_name_id(name_id: u16) -> bool {
    name_id == name_id::FAMILY
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontAlias {
    pub name_id: u16,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontName {
    pub name_id: u16,
    pub platform_id: u16,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontFaceAnalysis {
    pub face_index: u32,
    pub family_name: Option<String>,
    pub full_name: Option<String>,
    pub postscript_name: Option<String>,
    pub weight_class: u16,
    pub width_class: u16,
    pub is_bold: bool,
    pub is_italic: bool,
    pub num_glyphs: u16,
    pub font_revision: u32,
    pub has_cjk_name: bool,
    pub name_records: Vec<FontName>,
    pub aliases: Vec<FontAlias>,
}

impl FontFaceAnalysis {
    pub fn primary_family_name(&self) -> Option<&str> {
        self.family_name
            .as_deref()
            .or(self.full_name.as_deref())
            .or(self.postscript_name.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontFileAnalysis {
    pub path: PathBuf,
    pub faces: Vec<FontFaceAnalysis>,
}

impl FontFileAnalysis {
    pub fn summary_aliases(&self, fallback_path: &Path) -> Vec<String> {
        let mut aliases = Vec::new();
        for face in &self.faces {
            if let Some(family) = &face.family_name {
                push_unique(&mut aliases, family);
            } else if let Some(full) = &face.full_name {
                push_unique(&mut aliases, full);
            } else {
                for alias in &face.aliases {
                    push_unique(&mut aliases, &alias.value);
                }
            }
        }
        if aliases.is_empty()
            && let Some(file_name) = fallback_path.file_name()
        {
            aliases.push(file_name.to_string_lossy().into_owned());
        }
        aliases
    }
}

pub fn analyze_font_file(path: &Path) -> Result<FontFileAnalysis> {
    let data =
        fs::read(path).with_context(|| format!("failed to read font file {}", path.display()))?;

    analyze_font_data(path.to_path_buf(), &data)
}

pub fn analyze_font_data(path: PathBuf, data: &[u8]) -> Result<FontFileAnalysis> {
    let face_count = ttf_parser::fonts_in_collection(data).unwrap_or(1);
    let mut faces = Vec::new();

    for face_index in 0..face_count {
        let face = Face::parse(data, face_index)
            .with_context(|| format!("failed to parse face #{face_index} in {}", path.display()))?;

        faces.push(analyze_face(face_index, &face));
    }

    Ok(FontFileAnalysis { path, faces })
}

pub fn format_font_revision(revision: u32) -> String {
    if revision == 0 {
        return "v0".to_owned();
    }
    let value = f64::from(revision) / 65536.0;
    let formatted = format!("{value:.3}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed.contains('.') {
        format!("v{trimmed}")
    } else {
        format!("v{trimmed}.0")
    }
}

fn decode_name_record(name: &Name<'_>) -> Option<String> {
    if name.platform_id == PlatformId::Windows {
        let decoded = match name.encoding_id {
            0 | 1 | 10 => decode_utf16be_name(name.name),
            2 => decode_legacy_windows_name(name.name, SHIFT_JIS),
            3 => decode_legacy_windows_name(name.name, GB18030),
            4 => decode_legacy_windows_name(name.name, BIG5),
            5 => decode_legacy_windows_name(name.name, EUC_KR),
            _ => None,
        };
        if let Some(value) = decoded
            && is_usable_name(&value)
        {
            return Some(fix_cjk_mojibake(name, value));
        }
        return None;
    }

    name.to_string()
        .filter(|value| is_usable_name(value))
        .map(|value| fix_cjk_mojibake(name, value))
}

fn fix_cjk_mojibake(name: &Name<'_>, value: String) -> String {
    if name.platform_id == PlatformId::Windows
        && name.language_id == 0x0804
        && value.starts_with("恅隋")
    {
        let (encoded, _, had_encode_err) = BIG5.encode(&value);
        if !had_encode_err {
            let (decoded, had_decode_err) = GB18030.decode_without_bom_handling(&encoded);
            if !had_decode_err && is_usable_name(&decoded) {
                return decoded.into_owned();
            }
        }
    }
    value
}

fn decode_utf16be_name(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) {
        return None;
    }

    let (value, had_errors) = UTF_16BE.decode_without_bom_handling(bytes);
    if had_errors {
        None
    } else {
        Some(value.into_owned())
    }
}

fn decode_legacy_windows_name(bytes: &[u8], encoding: &'static Encoding) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }

    let (value, had_errors) = encoding.decode_without_bom_handling(bytes);
    if had_errors {
        None
    } else {
        Some(value.into_owned())
    }
}

fn is_usable_name(value: &str) -> bool {
    let mut has_non_ws = false;
    for ch in value.chars().filter(|&ch| ch != '\0') {
        if ch == '\u{FFFD}' || (ch.is_control() && !ch.is_whitespace()) {
            return false;
        }
        if !ch.is_whitespace() {
            has_non_ws = true;
        }
    }
    has_non_ws
}

fn analyze_face(face_index: u32, face: &Face<'_>) -> FontFaceAnalysis {
    let mut seen = HashSet::new();
    let mut seen_name_records = HashSet::new();
    let mut aliases = Vec::new();
    let mut name_records = Vec::new();
    let mut family_name = None;
    let mut full_name = None;
    let mut postscript_name = None;
    let mut version_string = None;
    let mut has_cjk_name = false;

    let mut families_by_lang: BTreeMap<(u16, u16, u16), Vec<String>> = BTreeMap::new();
    let mut subfamilies_by_lang: BTreeMap<(u16, u16, u16), Vec<String>> = BTreeMap::new();
    let mut existing_full_lower = HashSet::new();

    for name in face.names() {
        let Some(value) = decode_name_record(&name).and_then(|value| normalize_alias(&value))
        else {
            continue;
        };

        if name.name_id == name_id::VERSION && version_string.is_none() {
            version_string = Some(value.clone());
        }

        match name.name_id {
            name_id::FAMILY | name_id::TYPOGRAPHIC_FAMILY | name_id::WWS_FAMILY => {
                prefer_name(&mut family_name, &name, &value);
                if is_cjk_language(&name) || contains_cjk_ideograph(&value) {
                    has_cjk_name = true;
                }
                if let Some(pid) = platform_id_value(name.platform_id) {
                    push_unique(
                        families_by_lang
                            .entry((pid, name.encoding_id, name.language_id))
                            .or_default(),
                        &value,
                    );
                }
            }
            name_id::SUBFAMILY | name_id::TYPOGRAPHIC_SUBFAMILY | name_id::WWS_SUBFAMILY => {
                if let Some(pid) = platform_id_value(name.platform_id) {
                    push_unique(
                        subfamilies_by_lang
                            .entry((pid, name.encoding_id, name.language_id))
                            .or_default(),
                        &value,
                    );
                }
            }
            name_id::FULL_NAME => {
                prefer_name(&mut full_name, &name, &value);
                existing_full_lower.insert(value.to_lowercase());
                if is_cjk_language(&name) || contains_cjk_ideograph(&value) {
                    has_cjk_name = true;
                }
            }
            name_id::POST_SCRIPT_NAME => {
                prefer_name(&mut postscript_name, &name, &value);
            }
            _ => {}
        }

        if INDEX_NAME_IDS.contains(&name.name_id)
            && let Some(platform_id) = platform_id_value(name.platform_id)
        {
            let name_key = (
                name.name_id,
                platform_id,
                name.encoding_id,
                name.language_id,
                value.to_lowercase(),
            );
            if seen_name_records.insert(name_key) {
                name_records.push(FontName {
                    name_id: name.name_id,
                    platform_id,
                    value: value.clone(),
                });
            }
        }

        if !ALIAS_NAME_IDS.contains(&name.name_id) {
            continue;
        }

        let alias_key = value.to_lowercase();
        if !seen.insert((name.name_id, alias_key)) {
            continue;
        }

        aliases.push(FontAlias {
            name_id: name.name_id,
            value,
        });
    }

    synthesize_full_name_aliases(
        &families_by_lang,
        &subfamilies_by_lang,
        &mut existing_full_lower,
        &mut seen_name_records,
        &mut seen,
        &mut name_records,
        &mut aliases,
    );

    let font_revision = extract_font_revision(face, version_string.as_deref());

    FontFaceAnalysis {
        face_index,
        family_name: family_name.map(|(_, value)| value),
        full_name: full_name.map(|(_, value)| value),
        postscript_name: postscript_name.map(|(_, value)| value),
        weight_class: face.weight().to_number(),
        width_class: face.width().to_number(),
        is_bold: face.is_bold(),
        is_italic: face.is_italic() || face.is_oblique(),
        num_glyphs: face.number_of_glyphs(),
        font_revision,
        has_cjk_name,
        name_records,
        aliases,
    }
}

fn synthesize_full_name_aliases(
    families_by_lang: &BTreeMap<(u16, u16, u16), Vec<String>>,
    subfamilies_by_lang: &BTreeMap<(u16, u16, u16), Vec<String>>,
    existing_full_lower: &mut HashSet<String>,
    seen_name_records: &mut HashSet<(u16, u16, u16, u16, String)>,
    seen_aliases: &mut HashSet<(u16, String)>,
    name_records: &mut Vec<FontName>,
    aliases: &mut Vec<FontAlias>,
) {
    // Synthesize "<Family> <Subfamily>" full-name aliases for non-regular subfamilies
    // (both same-locale and localized-family + en-US subfamily, matching GDI/WPF selection).
    let en_us_subfamilies = subfamilies_by_lang
        .get(&(3, 1, 0x0409))
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    for (&(pid, eid, lid), fams) in families_by_lang {
        let mut candidate_subs = subfamilies_by_lang
            .get(&(pid, eid, lid))
            .cloned()
            .unwrap_or_default();
        if pid == 3 && lid != 0x0409 {
            for en_sub in en_us_subfamilies {
                push_unique(&mut candidate_subs, en_sub);
            }
        }

        for fam in fams {
            for sub in &candidate_subs {
                if is_regular_subfamily(sub) {
                    continue;
                }
                let combined = format!("{fam} {sub}");
                let lower = combined.to_lowercase();
                if lower == fam.to_lowercase() || !existing_full_lower.insert(lower.clone()) {
                    continue;
                }

                let name_key = (name_id::FULL_NAME, pid, eid, lid, lower.clone());
                if seen_name_records.insert(name_key) {
                    name_records.push(FontName {
                        name_id: name_id::FULL_NAME,
                        platform_id: pid,
                        value: combined.clone(),
                    });
                }

                if seen_aliases.insert((name_id::FULL_NAME, lower)) {
                    aliases.push(FontAlias {
                        name_id: name_id::FULL_NAME,
                        value: combined,
                    });
                }
            }
        }
    }
}

fn extract_font_revision(face: &Face<'_>, version_str: Option<&str>) -> u32 {
    if let Some(head_bytes) = face.raw_face().table(Tag::from_bytes(b"head"))
        && head_bytes.len() >= 8
    {
        let raw = u32::from_be_bytes([head_bytes[4], head_bytes[5], head_bytes[6], head_bytes[7]]);
        if raw > 0 {
            return raw;
        }
    }

    if let Some(version_str) = version_str
        && let Some(parsed) = parse_version_string_to_fixed(version_str)
    {
        return parsed;
    }

    0
}

fn parse_version_string_to_fixed(text: &str) -> Option<u32> {
    let start = text.find(|ch: char| ch.is_ascii_digit())?;
    let slice = &text[start..];
    let mut end = 0usize;
    let mut seen_dot = false;
    for (idx, ch) in slice.char_indices() {
        if ch.is_ascii_digit() {
            end = idx + ch.len_utf8();
        } else if ch == '.' && !seen_dot {
            seen_dot = true;
            end = idx + 1;
        } else {
            break;
        }
    }
    let num_str = slice[..end].trim_end_matches('.');
    let val: f64 = num_str.parse().ok()?;
    if val > 0.0 && val < f64::from(u16::MAX) {
        Some((val * 65536.0).round() as u32)
    } else {
        None
    }
}

fn is_regular_subfamily(sub: &str) -> bool {
    matches!(
        sub.trim().to_lowercase().as_str(),
        "regular"
            | "normal"
            | "roman"
            | "standard"
            | "常规"
            | "标准"
            | "標準"
            | "常规体"
            | "標準體"
    )
}

fn is_cjk_language(name: &Name<'_>) -> bool {
    match name.platform_id {
        PlatformId::Windows => matches!(
            name.language_id,
            0x0804 | 0x0404 | 0x0C04 | 0x1404 | 0x1004 | 0x0411 | 0x0412
        ),
        PlatformId::Macintosh => matches!(name.encoding_id, 1 | 2 | 3 | 25),
        _ => false,
    }
}

fn contains_cjk_ideograph(value: &str) -> bool {
    value.chars().any(|ch| {
        matches!(
            ch as u32,
            0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF
        )
    })
}

fn push_unique(list: &mut Vec<String>, item: &str) {
    if !list
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(item))
    {
        list.push(item.to_owned());
    }
}

fn prefer_name(target: &mut Option<(u8, String)>, name: &Name<'_>, value: &str) {
    let priority = name_priority(name);
    if target
        .as_ref()
        .is_none_or(|(current_priority, _)| priority > *current_priority)
    {
        *target = Some((priority, value.to_owned()));
    }
}

fn name_priority(name: &Name<'_>) -> u8 {
    let platform_priority = match (name.platform_id, name.language_id) {
        (PlatformId::Windows, 0x0409) => 5,
        (PlatformId::Windows, _) => 4,
        (PlatformId::Unicode, _) => 3,
        (PlatformId::Macintosh, 0) => 2,
        (PlatformId::Macintosh, _) => 1,
        _ => 0,
    };
    let name_priority = match name.name_id {
        name_id::TYPOGRAPHIC_FAMILY | name_id::TYPOGRAPHIC_SUBFAMILY => 3,
        name_id::WWS_FAMILY | name_id::WWS_SUBFAMILY => 2,
        name_id::FAMILY | name_id::SUBFAMILY => 1,
        _ => 0,
    };

    platform_priority * 10 + name_priority
}

fn platform_id_value(platform_id: PlatformId) -> Option<u16> {
    match platform_id {
        PlatformId::Unicode => Some(0),
        PlatformId::Macintosh => Some(1),
        PlatformId::Windows => Some(3),
        _ => None,
    }
}

fn normalize_alias(value: &str) -> Option<String> {
    let cleaned: String = value.chars().filter(|&ch| ch != '\0').collect();
    let normalized = cleaned.trim();

    if normalized.is_empty() {
        None
    } else {
        Some(normalized.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use encoding_rs::{BIG5, EUC_KR, GB18030, SHIFT_JIS};
    use ttf_parser::PlatformId;

    use super::{
        INDEX_NAME_IDS, Name, decode_name_record, format_font_revision, is_gdi_family_name_id,
        is_regular_subfamily, name_id, normalize_alias, parse_version_string_to_fixed,
    };

    #[test]
    fn indexed_name_ids_include_typographic_and_wws_names() {
        assert!(INDEX_NAME_IDS.contains(&name_id::TYPOGRAPHIC_FAMILY));
        assert!(INDEX_NAME_IDS.contains(&name_id::TYPOGRAPHIC_SUBFAMILY));
        assert!(INDEX_NAME_IDS.contains(&name_id::WWS_FAMILY));
        assert!(INDEX_NAME_IDS.contains(&name_id::WWS_SUBFAMILY));
        assert!(is_gdi_family_name_id(name_id::FAMILY));
        assert!(!is_gdi_family_name_id(name_id::TYPOGRAPHIC_FAMILY));
    }

    #[test]
    fn parses_and_formats_font_revisions() {
        let rev = parse_version_string_to_fixed("Version 2.500; build 1").unwrap();
        assert_eq!(rev, 2 * 65536 + 32768);
        assert_eq!(format_font_revision(rev), "v2.5");
        assert_eq!(format_font_revision(65536), "v1.0");
    }

    #[test]
    fn identifies_regular_subfamily_labels() {
        assert!(is_regular_subfamily("Regular"));
        assert!(is_regular_subfamily("常规"));
        assert!(!is_regular_subfamily("Bold"));
        assert!(!is_regular_subfamily("粗体"));
    }

    #[test]
    fn decodes_windows_legacy_cjk_encodings_and_strips_embedded_nuls() {
        let cases = [
            (2u16, SHIFT_JIS, "ＭＳ ゴシック"),
            (3u16, GB18030, "方正兰亭黑_GBK"),
            (4u16, BIG5, "華康少女文字W5"),
            (5u16, EUC_KR, "굴림체"),
        ];

        for (encoding_id, enc, expected) in cases {
            let (bytes, _, had_err) = enc.encode(expected);
            assert!(!had_err);
            let rec = Name {
                platform_id: PlatformId::Windows,
                encoding_id,
                language_id: 0x0409,
                name_id: name_id::FAMILY,
                name: &bytes,
            };
            let decoded = decode_name_record(&rec)
                .and_then(|s| normalize_alias(&s))
                .expect("legacy CJK Windows name decodes");
            assert_eq!(decoded, expected);
        }

        // Embedded NULs inside UTF-16BE name records are cleaned instead of dropping the alias.
        let utf16_with_nul: Vec<u8> = "Foo\0Bar"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        let rec = Name {
            platform_id: PlatformId::Windows,
            encoding_id: 1,
            language_id: 0x0409,
            name_id: name_id::FAMILY,
            name: &utf16_with_nul,
        };
        let decoded = decode_name_record(&rec)
            .and_then(|s| normalize_alias(&s))
            .expect("UTF-16BE with embedded NUL decodes");
        assert_eq!(decoded, "FooBar");
    }
}
