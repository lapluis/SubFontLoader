use std::{collections::HashSet, path::PathBuf};

use anyhow::{Context, Result};
use redb::ReadableDatabase;
use unicode_normalization::UnicodeNormalization;

use super::{
    schema::{
        FORWARD_INDEX_TABLE, FontFileIndexRecord, FontNameRecord, REVERSE_INDEX_TABLE, decode,
        decode_reverse_paths, name_kind,
    },
    store::{FontIndex, path_to_db_text, read_current_meta_record, relative_path_to_path_buf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontMatch {
    pub requested_name: String,
    pub matched_name: String,
    pub name_kind: String,
    pub font_path: PathBuf,
    pub relative_path: String,
    pub name_id: u16,
    pub platform_id: u16,
    pub encoding_id: u16,
    pub language_id: u16,

    pub canonical_path: PathBuf,
    pub face_index: u32,
    pub weight_class: Option<u16>,
    pub is_italic: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolveReport {
    pub matched: Vec<ResolvedFont>,
    pub missing: Vec<String>,
    pub unique_font_paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFont {
    pub requested_name: String,
    pub matches: Vec<FontMatch>,
}

impl FontIndex {
    pub fn query_name(&self, font_name: &str) -> Result<Vec<FontMatch>> {
        self.query_name_with_style(font_name, None, None)
    }

    pub fn query_name_with_style(
        &self,
        font_name: &str,
        weight_class: Option<u16>,
        is_italic: Option<bool>,
    ) -> Result<Vec<FontMatch>> {
        let name_norm = normalize_font_name(font_name);
        if name_norm.is_empty() {
            return Ok(Vec::new());
        }

        let read_txn = self
            .db
            .begin_read()
            .context("failed to start redb font index read transaction")?;

        let meta = read_current_meta_record(&read_txn)?;

        let reverse_table = read_txn
            .open_table(REVERSE_INDEX_TABLE)
            .context("failed to open redb font index reverse table")?;
        let Some(relative_paths) = reverse_table
            .get(name_norm.as_str())
            .context("failed to read redb font index reverse table")?
            .map(|value| decode_reverse_paths(value.value()))
        else {
            return Ok(Vec::new());
        };
        drop(reverse_table);

        let forward_table = read_txn
            .open_table(FORWARD_INDEX_TABLE)
            .context("failed to open redb font index forward table")?;
        let mut matches = Vec::new();
        let mut seen_matches = HashSet::new();

        for relative_path in relative_paths {
            let record = forward_table
                .get(relative_path.as_str())
                .context("failed to read redb font index forward table")?
                .map(|value| decode::<FontFileIndexRecord>(value.value()))
                .transpose()?
                .with_context(|| {
                    format!("reverse index points to missing font record {relative_path}")
                })?;

            for name in record
                .names
                .iter()
                .filter(|name| name.name_norm == name_norm)
            {
                if !style_matches(name, weight_class, is_italic) {
                    continue;
                }

                let match_key = (
                    relative_path.clone(),
                    name.face_index,
                    name.name_id,
                    name.platform_id,
                    name.encoding_id,
                    name.language_id,
                    name.name_norm.clone(),
                );
                if !seen_matches.insert(match_key) {
                    continue;
                }

                let font_path =
                    PathBuf::from(&meta.root_path).join(relative_path_to_path_buf(&relative_path));

                matches.push(FontMatch {
                    requested_name: font_name.to_owned(),
                    matched_name: name.name.clone(),
                    name_kind: name_kind(name.name_id).to_owned(),
                    font_path: font_path.clone(),
                    relative_path: relative_path.clone(),
                    name_id: name.name_id,
                    platform_id: name.platform_id,
                    encoding_id: name.encoding_id,
                    language_id: name.language_id,
                    canonical_path: font_path,
                    face_index: name.face_index,
                    weight_class: name.weight_class,
                    is_italic: name.is_italic,
                });
            }
        }

        sort_font_matches(&mut matches);
        Ok(matches)
    }

    pub fn resolve_required_fonts<I, S>(&self, required_names: I) -> Result<ResolveReport>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut report = ResolveReport::default();

        for required_name in required_names {
            let requested_name = required_name.as_ref().to_owned();
            let matches = self.query_name(&requested_name)?;

            if matches.is_empty() {
                report.missing.push(requested_name);
            } else {
                report.matched.push(ResolvedFont {
                    requested_name,
                    matches,
                });
            }
        }

        let mut seen_paths = HashSet::new();
        for resolved in &report.matched {
            for font_match in &resolved.matches {
                let key = path_to_db_text(&font_match.canonical_path);
                if seen_paths.insert(key) {
                    report
                        .unique_font_paths
                        .push(font_match.canonical_path.clone());
                }
            }
        }
        report.unique_font_paths.sort();

        Ok(report)
    }
}

pub fn normalize_font_name(name: &str) -> String {
    let normalized = name.trim().nfkc().collect::<String>();
    let mut collapsed = String::new();
    let mut last_was_space = false;

    for ch in normalized.chars() {
        if ch.is_whitespace() {
            if !last_was_space && !collapsed.is_empty() {
                collapsed.push(' ');
                last_was_space = true;
            }
        } else {
            collapsed.push(ch);
            last_was_space = false;
        }
    }

    let lowered = collapsed.trim().to_lowercase();
    lowered
        .strip_prefix('@')
        .unwrap_or(&lowered)
        .trim_start()
        .trim()
        .to_owned()
}

fn style_matches(
    name: &FontNameRecord,
    weight_class: Option<u16>,
    is_italic: Option<bool>,
) -> bool {
    if is_italic.is_some_and(|requested_italic| name.is_italic != requested_italic) {
        return false;
    }

    if weight_class.is_some_and(|requested_weight| name.weight_class != Some(requested_weight)) {
        return false;
    }

    true
}

fn sort_font_matches(matches: &mut [FontMatch]) {
    matches.sort_by(|left, right| {
        left.relative_path
            .cmp(&right.relative_path)
            .then_with(|| left.face_index.cmp(&right.face_index))
            .then_with(|| left.weight_class.cmp(&right.weight_class))
            .then_with(|| left.is_italic.cmp(&right.is_italic))
            .then_with(|| left.name_id.cmp(&right.name_id))
            .then_with(|| left.matched_name.cmp(&right.matched_name))
            .then_with(|| left.platform_id.cmp(&right.platform_id))
            .then_with(|| left.encoding_id.cmp(&right.encoding_id))
            .then_with(|| left.language_id.cmp(&right.language_id))
    });
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, fs};

    use crate::font::index::{
        canonicalize_font_root,
        schema::{FontFileIndexRecord, FontNameRecord, build_meta_record},
        store::FontIndex,
    };

    #[test]
    fn query_finds_font_paths_with_surrounding_spaces() -> anyhow::Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;
        let root_path = canonicalize_font_root(&font_root)?;

        let mut records = BTreeMap::new();
        records.insert(
            " Spaced Font.ttf".to_owned(),
            FontFileIndexRecord {
                file_size: 1,
                modified_at: 1,
                extension: "ttf".to_owned(),
                names: vec![FontNameRecord {
                    face_index: 0,
                    name_id: 1,
                    platform_id: 3,
                    encoding_id: 1,
                    language_id: 0x0409,
                    name: "Spaced Family".to_owned(),
                    name_norm: "spaced family".to_owned(),
                    weight_class: Some(400),
                    is_italic: false,
                }],
            },
        );
        let meta = build_meta_record(&root_path, 0, records.iter());
        let index = FontIndex::open(&db_path)?;
        index.write_rebuilt_index(&meta, &records)?;

        let matches = index.query_name("Spaced Family")?;

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].relative_path, " Spaced Font.ttf");
        assert_eq!(matches[0].font_path, root_path.join(" Spaced Font.ttf"));
        Ok(())
    }
}
