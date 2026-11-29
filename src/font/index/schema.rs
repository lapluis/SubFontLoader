use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::Path,
};

use anyhow::{Context, Result};
use redb::TableDefinition;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use ttf_parser::name_id;

use crate::font::{FontFileAnalysis, INDEX_NAME_IDS};

use super::{
    query::normalize_font_name,
    store::{path_to_db_text, unix_timestamp_now},
};

/// Current redb index schema version.
pub const SCHEMA_VERSION: u32 = 6;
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
/// Redb table mapping normalized names to newline-separated relative paths.
pub(super) const REVERSE_INDEX_TABLE: TableDefinition<&str, &str> =
    TableDefinition::new("reverse_index");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaRecord {
    pub schema_version: u32,

    /// Canonicalized absolute root path.
    pub root_path: String,

    /// Unix timestamp.
    pub scanned_at: i64,

    pub total_font_files: u64,
    pub ttf_count: u64,
    pub otf_count: u64,
    pub ttc_count: u64,
    pub otc_count: u64,

    pub total_names: u64,
    pub family_name_count: u64,
    pub subfamily_name_count: u64,
    pub full_name_count: u64,
    pub postscript_name_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontFaceIndexRecord {
    pub face_index: u32,
    pub primary_family_norm: String,
    pub weight_class: u16,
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

    /// Lowercase extension without dot, for example "ttf", "otf", "ttc", or "otc".
    pub extension: String,

    #[serde(default)]
    pub faces: Vec<FontFaceIndexRecord>,

    pub names: Vec<FontNameRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FontNameRecord {
    pub face_index: u32,

    pub name_id: u16,
    pub platform_id: u16,
    pub encoding_id: u16,
    pub language_id: u16,

    pub name: String,
    pub name_norm: String,

    pub weight_class: Option<u16>,
    pub is_italic: bool,
}

pub(crate) fn is_family_name_id(name_id: u16) -> bool {
    matches!(
        name_id,
        name_id::FAMILY | name_id::TYPOGRAPHIC_FAMILY | name_id::WWS_FAMILY
    )
}

pub(super) fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    bincode::serde::encode_to_vec(value, bincode::config::standard())
        .context("failed to serialize redb font index record")
}

pub(super) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let (value, _) = bincode::serde::decode_from_slice(bytes, bincode::config::standard())
        .context("failed to deserialize redb font index record")?;
    Ok(value)
}

pub(super) fn encode_reverse_paths(paths: &BTreeSet<String>) -> String {
    paths.iter().cloned().collect::<Vec<_>>().join("\n")
}

pub(super) fn decode_reverse_paths(value: &str) -> Vec<String> {
    value
        .lines()
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

pub(super) fn index_record_matches_file(
    record: &FontFileIndexRecord,
    file_size: u64,
    modified_at: i64,
    extension: &str,
) -> bool {
    record.file_size == file_size
        && record.modified_at == modified_at
        && record.extension.eq_ignore_ascii_case(extension)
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
    let mut seen = HashSet::new();
    let mut names = Vec::new();

    for face in &analysis.faces {
        for name in &face.name_records {
            if !INDEX_NAME_IDS.contains(&name.name_id) || !is_indexed_platform_id(name.platform_id)
            {
                continue;
            }

            let name_norm = normalize_font_name(&name.value);
            if name_norm.is_empty() {
                continue;
            }

            let key = (
                face.face_index,
                name.name_id,
                name.platform_id,
                name.encoding_id,
                name.language_id,
                name_norm.clone(),
            );
            if !seen.insert(key) {
                continue;
            }

            names.push(FontNameRecord {
                face_index: face.face_index,
                name_id: name.name_id,
                platform_id: name.platform_id,
                encoding_id: name.encoding_id,
                language_id: name.language_id,
                name: name.value.clone(),
                name_norm,
                weight_class: face.weight_class,
                is_italic: face.is_italic,
            });
        }
    }

    names.sort_by(|left, right| {
        left.face_index
            .cmp(&right.face_index)
            .then_with(|| left.name_id.cmp(&right.name_id))
            .then_with(|| left.name_norm.cmp(&right.name_norm))
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.platform_id.cmp(&right.platform_id))
            .then_with(|| left.encoding_id.cmp(&right.encoding_id))
            .then_with(|| left.language_id.cmp(&right.language_id))
    });
    names
}

pub(super) fn build_reverse_index_records(
    forward_records: &BTreeMap<String, FontFileIndexRecord>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut reverse_records = BTreeMap::<String, BTreeSet<String>>::new();

    for (relative_path, record) in forward_records {
        for name in &record.names {
            if REVERSE_NAME_IDS.contains(&name.name_id) {
                reverse_records
                    .entry(name.name_norm.clone())
                    .or_default()
                    .insert(relative_path.clone());
            }
        }
    }

    reverse_records
}

pub(super) fn build_meta_record<'a>(
    root_path: &Path,
    scanned_at: i64,
    forward_records: impl IntoIterator<Item = (&'a String, &'a FontFileIndexRecord)>,
) -> MetaRecord {
    let mut meta = build_empty_meta_record(root_path);
    meta.scanned_at = scanned_at;

    for (_, record) in forward_records {
        meta.total_font_files += 1;
        match record.extension.as_str() {
            "ttf" => meta.ttf_count += 1,
            "otf" => meta.otf_count += 1,
            "ttc" => meta.ttc_count += 1,
            "otc" => meta.otc_count += 1,
            _ => {}
        }

        for name in &record.names {
            meta.total_names += 1;
            match name.name_id {
                name_id::FAMILY | name_id::TYPOGRAPHIC_FAMILY | name_id::WWS_FAMILY => {
                    meta.family_name_count += 1
                }
                name_id::SUBFAMILY | name_id::TYPOGRAPHIC_SUBFAMILY | name_id::WWS_SUBFAMILY => {
                    meta.subfamily_name_count += 1
                }
                name_id::FULL_NAME => meta.full_name_count += 1,
                name_id::POST_SCRIPT_NAME => meta.postscript_name_count += 1,
                _ => {}
            }
        }
    }

    meta
}

pub(super) fn build_empty_meta_record(root_path: &Path) -> MetaRecord {
    MetaRecord {
        schema_version: SCHEMA_VERSION,
        root_path: path_to_db_text(root_path),
        scanned_at: unix_timestamp_now(),
        total_font_files: 0,
        ttf_count: 0,
        otf_count: 0,
        ttc_count: 0,
        otc_count: 0,
        total_names: 0,
        family_name_count: 0,
        subfamily_name_count: 0,
        full_name_count: 0,
        postscript_name_count: 0,
    }
}

pub(super) fn name_kind(name_id: u16) -> &'static str {
    match name_id {
        name_id::FAMILY => "family_name",
        name_id::SUBFAMILY => "subfamily_name",
        name_id::FULL_NAME => "full_name",
        name_id::POST_SCRIPT_NAME => "postscript_name",
        name_id::TYPOGRAPHIC_FAMILY => "typographic_family_name",
        name_id::TYPOGRAPHIC_SUBFAMILY => "typographic_subfamily_name",
        name_id::WWS_FAMILY => "wws_family_name",
        name_id::WWS_SUBFAMILY => "wws_subfamily_name",
        _ => "name",
    }
}

fn is_indexed_platform_id(platform_id: u16) -> bool {
    matches!(platform_id, 0 | 1 | 3)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    pub(super) fn sample_record(names: Vec<FontNameRecord>) -> FontFileIndexRecord {
        FontFileIndexRecord {
            file_size: 1,
            modified_at: 1,
            extension: "ttf".to_owned(),
            faces: Vec::new(),
            names,
        }
    }

    pub(super) fn sample_name(
        value: &str,
        name_id: u16,
        weight_class: u16,
        is_italic: bool,
        face_index: u32,
    ) -> FontNameRecord {
        FontNameRecord {
            face_index,
            name_id,
            platform_id: 3,
            encoding_id: 1,
            language_id: 0x0409,
            name: value.to_owned(),
            name_norm: value.to_lowercase(),
            weight_class: Some(weight_class),
            is_italic,
        }
    }

    #[test]
    fn reverse_index_maps_name_to_sorted_deduplicated_paths() {
        let mut records = BTreeMap::new();
        records.insert(
            "Family-Regular.ttf".to_owned(),
            sample_record(vec![sample_name("Family", 1, 400, false, 0)]),
        );
        records.insert(
            "Family-Bold.ttf".to_owned(),
            sample_record(vec![
                sample_name("Family", 1, 700, false, 0),
                sample_name("Family Regular", 4, 400, false, 0),
            ]),
        );
        records.insert(
            "Family-Italic.ttf".to_owned(),
            sample_record(vec![sample_name("Family", 1, 400, true, 0)]),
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
            sample_record(vec![sample_name("Regular", 2, 400, false, 0)]),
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
                sample_name("Preferred Family", 16, 400, false, 0),
                sample_name("WWS Family", 21, 400, false, 0),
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
                sample_name("Preferred Regular", 17, 400, false, 0),
                sample_name("WWS Regular", 22, 400, false, 0),
            ]),
        );
        let reverse = build_reverse_index_records(&records);

        assert!(!reverse.contains_key("preferred regular"));
        assert!(!reverse.contains_key("wws regular"));
    }

    #[test]
    fn typographic_and_wws_name_ids_have_specific_labels() {
        assert_eq!(name_kind(16), "typographic_family_name");
        assert_eq!(name_kind(17), "typographic_subfamily_name");
        assert_eq!(name_kind(21), "wws_family_name");
        assert_eq!(name_kind(22), "wws_subfamily_name");
    }

    #[test]
    fn reverse_paths_round_trip() {
        let mut records = BTreeMap::new();
        records.insert(
            "Family-Regular.ttf".to_owned(),
            sample_record(vec![
                sample_name("Family", 1, 400, false, 7),
                sample_name("Family", 1, 400, false, 8),
            ]),
        );

        let reverse = build_reverse_index_records(&records);
        let paths = reverse.get("family").expect("family name exists");
        let encoded = encode_reverse_paths(paths);
        let decoded = decode_reverse_paths(&encoded);

        assert_eq!(decoded, vec!["Family-Regular.ttf".to_owned()]);
    }

    #[test]
    fn meta_record_counts_otc_typographic_and_wws_names() {
        let mut records = BTreeMap::new();
        records.insert(
            "Family.otc".to_owned(),
            FontFileIndexRecord {
                file_size: 1,
                modified_at: 1,
                extension: "otc".to_owned(),
                faces: Vec::new(),
                names: vec![
                    sample_name("Legacy Family", 1, 400, false, 0),
                    sample_name("Preferred Family", 16, 400, false, 0),
                    sample_name("WWS Family", 21, 400, false, 0),
                    sample_name("Legacy Regular", 2, 400, false, 0),
                    sample_name("Preferred Regular", 17, 400, false, 0),
                    sample_name("WWS Regular", 22, 400, false, 0),
                    sample_name("Family Full", 4, 400, false, 0),
                    sample_name("FamilyPS", 6, 400, false, 0),
                ],
            },
        );

        let meta = build_meta_record(std::path::Path::new("."), 0, records.iter());

        assert_eq!(meta.otc_count, 1);
        assert_eq!(meta.total_names, 8);
        assert_eq!(meta.family_name_count, 3);
        assert_eq!(meta.subfamily_name_count, 3);
        assert_eq!(meta.full_name_count, 1);
        assert_eq!(meta.postscript_name_count, 1);
    }
}
