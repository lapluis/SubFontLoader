use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};

use anyhow::{Context, Result};
use redb::{MultimapTableDefinition, TableDefinition};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use ttf_parser::name_id;

use crate::{font::FontFileAnalysis, model::normalize_font_name};

use super::store::{path_to_db_text, unix_timestamp_now};

/// Current redb index schema version.
pub const SCHEMA_VERSION: u32 = 8;
/// Key of the metadata record stored in [`META_TABLE`].
pub(super) const META_KEY: &str = "state";
pub(super) const REVERSE_NAME_IDS: &[u16] = &[
    name_id::FAMILY,
    name_id::FULL_NAME,
    name_id::POST_SCRIPT_NAME,
    name_id::TYPOGRAPHIC_FAMILY,
    name_id::WWS_FAMILY,
];

/// Redb table holding the [`MetaRecord`] under [`META_KEY`].
pub(super) const META_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("meta");
/// Redb table mapping relative font paths to [`FontFileIndexRecord`] values.
pub(super) const FORWARD_INDEX_TABLE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("forward_index");
/// Redb multimap table mapping normalized names to relative font paths.
pub(super) const REVERSE_INDEX_TABLE: MultimapTableDefinition<&str, &str> =
    MultimapTableDefinition::new("reverse_index");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaRecord {
    pub schema_version: u32,

    /// Canonicalized absolute root path.
    pub root_path: String,

    /// Unix timestamp.
    pub scanned_at: i64,

    pub total_font_files: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FontExtension {
    Ttf,
    Otf,
    Ttc,
    Otc,
    Other,
}

impl FontExtension {
    pub fn from_ext(ext: &str) -> Self {
        if ext.eq_ignore_ascii_case("ttf") {
            Self::Ttf
        } else if ext.eq_ignore_ascii_case("otf") {
            Self::Otf
        } else if ext.eq_ignore_ascii_case("ttc") {
            Self::Ttc
        } else if ext.eq_ignore_ascii_case("otc") {
            Self::Otc
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontFaceIndexRecord {
    pub face_index: u32,
    pub primary_family_norm: String,
    pub weight_class: u16,
    pub width_class: u16,
    pub is_bold: bool,
    pub is_italic: bool,
    pub num_glyphs: u16,
    pub font_revision: u32,
    pub has_cjk_name: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FontFileIndexRecord {
    pub file_size: u64,

    /// Unix timestamp in nanoseconds.
    pub modified_at: i64,

    pub extension: FontExtension,

    pub faces: Vec<FontFaceIndexRecord>,

    pub names: Vec<FontNameRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontNameRecord {
    pub face_index: u32,
    pub name_id: u16,
    pub name: String,
    pub name_norm: String,
}

#[derive(Debug)]
pub(super) struct CorruptIndexRecordError(String);

impl std::fmt::Display for CorruptIndexRecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "corrupt redb font index record: {}", self.0)
    }
}

impl std::error::Error for CorruptIndexRecordError {}

pub(super) fn is_corrupt_index_error(error: &anyhow::Error) -> bool {
    error.downcast_ref::<CorruptIndexRecordError>().is_some()
}

pub(super) fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    bincode::serde::encode_to_vec(value, bincode::config::standard())
        .context("failed to serialize redb font index record")
}

pub(super) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let (value, consumed) = bincode::serde::decode_from_slice(bytes, bincode::config::standard())
        .map_err(|err| CorruptIndexRecordError(err.to_string()))?;
    if consumed != bytes.len() {
        return Err(CorruptIndexRecordError(format!(
            "trailing bytes after record ({consumed} != {})",
            bytes.len()
        ))
        .into());
    }
    Ok(value)
}

pub(super) fn index_record_matches_file(
    record: &FontFileIndexRecord,
    file_size: u64,
    modified_at: i64,
    extension: FontExtension,
) -> bool {
    record.file_size == file_size
        && record.modified_at == modified_at
        && record.extension == extension
}

pub(super) fn collect_face_records(analysis: &FontFileAnalysis) -> Vec<FontFaceIndexRecord> {
    analysis
        .faces
        .iter()
        .map(|face| {
            let primary_family_norm = face
                .family_name
                .as_deref()
                .or(face.full_name.as_deref())
                .or(face.postscript_name.as_deref())
                .map(normalize_font_name)
                .unwrap_or_default();

            FontFaceIndexRecord {
                face_index: face.face_index,
                primary_family_norm,
                weight_class: face.weight_class.unwrap_or(400),
                width_class: face.width_class,
                is_bold: face.is_bold,
                is_italic: face.is_italic,
                num_glyphs: face.num_glyphs,
                font_revision: face.font_revision,
                has_cjk_name: face.has_cjk_name,
            }
        })
        .collect()
}

pub(super) fn collect_name_records(analysis: &FontFileAnalysis) -> Vec<FontNameRecord> {
    // Deduplicate across platform/encoding/language IDs by (face_index, name_id, name_norm),
    // preferring Windows (3) > Unicode (0) > Macintosh (1).
    let mut best_by_key: HashMap<(u32, u16, String), (u8, FontNameRecord)> = HashMap::new();

    for face in &analysis.faces {
        for name in &face.name_records {
            if !REVERSE_NAME_IDS.contains(&name.name_id)
                || !is_indexed_platform_id(name.platform_id)
            {
                continue;
            }

            let name_norm = normalize_font_name(&name.value);
            if name_norm.is_empty() {
                continue;
            }

            let priority = platform_priority(name.platform_id);
            let key = (face.face_index, name.name_id, name_norm.clone());
            let record = FontNameRecord {
                face_index: face.face_index,
                name_id: name.name_id,
                name: name.value.clone(),
                name_norm,
            };

            match best_by_key.get_mut(&key) {
                Some((existing_prio, existing_rec)) => {
                    if priority < *existing_prio {
                        *existing_prio = priority;
                        *existing_rec = record;
                    }
                }
                None => {
                    best_by_key.insert(key, (priority, record));
                }
            }
        }
    }

    let mut names: Vec<FontNameRecord> = best_by_key.into_values().map(|(_, rec)| rec).collect();
    names.sort_by(|left, right| {
        left.face_index
            .cmp(&right.face_index)
            .then_with(|| left.name_id.cmp(&right.name_id))
            .then_with(|| left.name_norm.cmp(&right.name_norm))
            .then_with(|| left.name.cmp(&right.name))
    });
    names
}

pub(super) fn reverse_index_keys(record: &FontFileIndexRecord) -> BTreeSet<String> {
    record
        .names
        .iter()
        .filter(|name| REVERSE_NAME_IDS.contains(&name.name_id))
        .map(|name| name.name_norm.clone())
        .collect()
}

pub(super) fn build_reverse_index_records(
    forward_records: &BTreeMap<String, FontFileIndexRecord>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut reverse_records = BTreeMap::<String, BTreeSet<String>>::new();

    for (relative_path, record) in forward_records {
        for name_norm in reverse_index_keys(record) {
            reverse_records
                .entry(name_norm)
                .or_default()
                .insert(relative_path.clone());
        }
    }

    reverse_records
}

pub(super) fn build_meta_record(
    root_path: &Path,
    scanned_at: i64,
    total_font_files: u64,
) -> MetaRecord {
    MetaRecord {
        schema_version: SCHEMA_VERSION,
        root_path: path_to_db_text(root_path),
        scanned_at,
        total_font_files,
    }
}

pub(super) fn build_empty_meta_record(root_path: &Path) -> MetaRecord {
    build_meta_record(root_path, unix_timestamp_now(), 0)
}

fn is_indexed_platform_id(platform_id: u16) -> bool {
    matches!(platform_id, 0 | 1 | 3)
}

fn platform_priority(platform_id: u16) -> u8 {
    match platform_id {
        3 => 0, // Windows
        0 => 1, // Unicode
        1 => 2, // Macintosh
        _ => 3,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::font::{FontFaceAnalysis, FontFileAnalysis, FontName};

    use super::*;

    pub(super) fn sample_record(names: Vec<FontNameRecord>) -> FontFileIndexRecord {
        FontFileIndexRecord {
            file_size: 1,
            modified_at: 1,
            extension: FontExtension::Ttf,
            faces: Vec::new(),
            names,
        }
    }

    pub(super) fn sample_name(value: &str, name_id: u16, face_index: u32) -> FontNameRecord {
        FontNameRecord {
            face_index,
            name_id,
            name: value.to_owned(),
            name_norm: value.to_lowercase(),
        }
    }

    #[test]
    fn reverse_index_maps_name_to_sorted_deduplicated_paths() {
        let mut records = BTreeMap::new();
        records.insert(
            "Family-Regular.ttf".to_owned(),
            sample_record(vec![sample_name("Family", 1, 0)]),
        );
        records.insert(
            "Family-Bold.ttf".to_owned(),
            sample_record(vec![
                sample_name("Family", 1, 0),
                sample_name("Family Regular", 4, 0),
            ]),
        );
        records.insert(
            "Family-Italic.ttf".to_owned(),
            sample_record(vec![sample_name("Family", 1, 0)]),
        );

        let reverse = build_reverse_index_records(&records);
        let paths = reverse.get("family").expect("family name exists");

        assert_eq!(
            paths.iter().cloned().collect::<Vec<_>>(),
            vec![
                "Family-Bold.ttf".to_owned(),
                "Family-Italic.ttf".to_owned(),
                "Family-Regular.ttf".to_owned(),
            ]
        );
    }

    #[test]
    fn reverse_index_ignores_subfamily_names() {
        let mut records = BTreeMap::new();
        records.insert(
            "Family-Regular.ttf".to_owned(),
            sample_record(vec![sample_name("Regular", 2, 0)]),
        );
        let reverse = build_reverse_index_records(&records);

        assert!(!reverse.contains_key("regular"));
    }

    #[test]
    fn reverse_index_includes_typographic_and_wws_family_names() {
        let mut records = BTreeMap::new();
        records.insert(
            "Family-Regular.ttf".to_owned(),
            sample_record(vec![
                sample_name("Preferred Family", 16, 0),
                sample_name("WWS Family", 21, 0),
            ]),
        );
        let reverse = build_reverse_index_records(&records);

        assert!(reverse.contains_key("preferred family"));
        assert!(reverse.contains_key("wws family"));
    }

    #[test]
    fn reverse_index_ignores_typographic_and_wws_subfamily_names() {
        let mut records = BTreeMap::new();
        records.insert(
            "Family-Regular.ttf".to_owned(),
            sample_record(vec![
                sample_name("Preferred Regular", 17, 0),
                sample_name("WWS Regular", 22, 0),
            ]),
        );
        let reverse = build_reverse_index_records(&records);

        assert!(!reverse.contains_key("preferred regular"));
        assert!(!reverse.contains_key("wws regular"));
    }

    #[test]
    fn collect_name_records_deduplicates_platforms_preferring_windows_and_skips_subfamilies() {
        let analysis = FontFileAnalysis {
            path: std::path::PathBuf::from("test.ttf"),
            faces: vec![FontFaceAnalysis {
                face_index: 0,
                family_name: Some("Test Sans".to_owned()),
                subfamily_name: Some("Regular".to_owned()),
                full_name: Some("Test Sans".to_owned()),
                postscript_name: None,
                weight_class: Some(400),
                width_class: 5,
                is_bold: false,
                is_italic: false,
                num_glyphs: 100,
                font_revision: 65536,
                has_cjk_name: false,
                aliases: Vec::new(),
                name_records: vec![
                    FontName {
                        name_id: name_id::FAMILY,
                        platform_id: 1, // Mac
                        encoding_id: 0,
                        language_id: 0,
                        value: "test sans".to_owned(),
                    },
                    FontName {
                        name_id: name_id::FAMILY,
                        platform_id: 3, // Windows (should win)
                        encoding_id: 1,
                        language_id: 0x0409,
                        value: "Test Sans".to_owned(),
                    },
                    FontName {
                        name_id: name_id::SUBFAMILY,
                        platform_id: 3,
                        encoding_id: 1,
                        language_id: 0x0409,
                        value: "Regular".to_owned(),
                    },
                ],
            }],
        };

        let collected = collect_name_records(&analysis);
        assert_eq!(collected.len(), 1);
        assert_eq!(collected[0].name, "Test Sans");
        assert_eq!(collected[0].name_id, name_id::FAMILY);
    }

    #[test]
    fn decode_rejects_trailing_bytes_as_corrupt_index_record() {
        let meta = MetaRecord {
            schema_version: SCHEMA_VERSION,
            root_path: "D:\\Fonts".to_owned(),
            scanned_at: 100,
            total_font_files: 5,
        };
        let mut encoded = encode(&meta).unwrap();
        assert!(decode::<MetaRecord>(&encoded).is_ok());

        encoded.push(0xFF);
        let err = decode::<MetaRecord>(&encoded).unwrap_err();
        assert!(is_corrupt_index_error(&err));
    }
}
