use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
};

use anyhow::{Context, Result};
use redb::ReadableDatabase;
use unicode_normalization::UnicodeNormalization;

use crate::font::{
    format_font_revision,
    style_match::{StyleCandidate, StyleMatchQuality, WeightRequest, select_style_candidates},
};

use super::{
    schema::{
        FORWARD_INDEX_TABLE, FontFaceIndexRecord, FontFileIndexRecord, REVERSE_INDEX_TABLE, decode,
        decode_reverse_paths, is_family_name_id, name_kind,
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
    pub is_bold: bool,
    pub is_italic: bool,
    pub num_glyphs: u16,
    pub font_revision: u32,
    pub modified_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FontSpecRequest {
    pub font_name: String,
    pub weight: WeightRequest,
    pub is_italic: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateFontConflict {
    pub requested_name: String,
    pub selected_path: PathBuf,
    pub selected_relative_path: String,
    pub selected_revision: u32,
    pub selected_modified_at: i64,
    pub skipped_files: Vec<(String, u32, i64)>,
}

impl DuplicateFontConflict {
    pub fn detail_message(&self) -> String {
        let skipped = self
            .skipped_files
            .iter()
            .map(|(rel, rev, _)| format!("{rel} ({})", format_font_revision(*rev)))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "Selected {} ({}) by higher version / newer timestamp; skipped duplicate(s): {}",
            self.selected_relative_path,
            format_font_revision(self.selected_revision),
            skipped
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecMatchResult {
    pub requested: FontSpecRequest,
    pub selected_match: FontMatch,
    pub quality: StyleMatchQuality,
    pub duplicate_conflict: Option<DuplicateFontConflict>,
    pub style_warning: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolveReport {
    pub matched: Vec<ResolvedFont>,
    pub missing: Vec<String>,
    pub unique_font_paths: Vec<PathBuf>,
    pub duplicate_conflicts: Vec<DuplicateFontConflict>,
    pub style_warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFont {
    pub requested_name: String,
    pub matches: Vec<FontMatch>,
}

#[derive(Debug, Clone)]
struct CandidateFaceEntry {
    font_match: FontMatch,
    primary_family_norm: String,
    is_family_match: bool,
    has_cjk_name: bool,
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
        let entries = self.lookup_candidate_entries(font_name)?;
        let mut matches = Vec::new();
        for entry in entries {
            if is_italic.is_some_and(|req| entry.font_match.is_italic != req) {
                continue;
            }
            if weight_class.is_some_and(|req| entry.font_match.weight_class != Some(req)) {
                continue;
            }
            matches.push(entry.font_match);
        }
        sort_font_matches(&mut matches);
        Ok(matches)
    }

    pub fn family_has_real_style(
        &self,
        base_family_name: &str,
        need_bold: bool,
        need_italic: bool,
    ) -> Result<bool> {
        let entries = self.lookup_candidate_entries(base_family_name)?;
        Ok(entries.iter().any(|entry| {
            let weight = entry.font_match.weight_class.unwrap_or(400);
            let is_bold_face = entry.font_match.is_bold || weight >= 600;
            match (need_bold, need_italic) {
                (true, true) => is_bold_face && entry.font_match.is_italic,
                (true, false) => is_bold_face && !entry.font_match.is_italic,
                (false, true) => entry.font_match.is_italic,
                (false, false) => !is_bold_face && !entry.font_match.is_italic,
            }
        }))
    }

    pub fn match_spec(&self, req: &FontSpecRequest) -> Result<Option<SpecMatchResult>> {
        let direct = self.match_spec_exact_name(&req.font_name, req)?;
        if direct
            .as_ref()
            .is_some_and(|res| res.quality == StyleMatchQuality::ExactFace)
        {
            return Ok(direct);
        }

        // ListAssFonts style-suffix redirect (e.g. "Family" + \b1 -> "Family Bold")
        if let Some(suffix) = style_redirect_suffix(req.weight, req.is_italic) {
            let suffixed = format!("{}{suffix}", req.font_name);
            let redirected_req = FontSpecRequest {
                font_name: req.font_name.clone(),
                weight: WeightRequest::Regular,
                is_italic: false,
            };
            if let Some(mut redirected) = self.match_spec_exact_name(&suffixed, &redirected_req)? {
                redirected.requested = req.clone();
                redirected.quality = StyleMatchQuality::ExactFace;
                redirected.style_warning = None;
                return Ok(Some(redirected));
            }
        }

        if direct.is_some() {
            return Ok(direct);
        }

        // Fallback for explicit " Regular" anti-pattern (e.g. "Noto Sans CJK SC Regular" -> "Noto Sans CJK SC")
        if let Some(stripped) = strip_explicit_regular_suffix(&req.font_name)
            && let Some(mut fallback) = self.match_spec_exact_name(stripped, req)?
        {
            fallback.requested = req.clone();
            return Ok(Some(fallback));
        }

        Ok(None)
    }

    pub fn resolve_font_specs(&self, requests: &[FontSpecRequest]) -> Result<ResolveReport> {
        let mut report = ResolveReport::default();
        let mut matched_by_name: BTreeMap<String, Vec<FontMatch>> = BTreeMap::new();
        let mut missing_seen = HashSet::<String>::new();
        let mut seen_conflicts = HashSet::<(String, String)>::new();
        let mut seen_style_warnings = HashSet::<String>::new();

        for req in requests {
            match self.match_spec(req)? {
                Some(result) => {
                    if let Some(conflict) = result.duplicate_conflict {
                        let key = (
                            req.font_name.to_lowercase(),
                            conflict.selected_relative_path.clone(),
                        );
                        if seen_conflicts.insert(key) {
                            report.duplicate_conflicts.push(conflict);
                        }
                    }
                    if let Some(warning) = result.style_warning
                        && seen_style_warnings.insert(warning.clone())
                    {
                        report.style_warnings.push(warning);
                    }
                    matched_by_name
                        .entry(req.font_name.clone())
                        .or_default()
                        .push(result.selected_match);
                }
                None => {
                    let lower = req.font_name.to_lowercase();
                    if missing_seen.insert(lower) {
                        report.missing.push(req.font_name.clone());
                    }
                }
            }
        }

        for (requested_name, mut matches) in matched_by_name {
            // If another spec of the same font_name already resolved, remove it from missing.
            report
                .missing
                .retain(|m| !m.eq_ignore_ascii_case(&requested_name));
            dedup_font_matches(&mut matches);
            report.matched.push(ResolvedFont {
                requested_name,
                matches,
            });
        }

        populate_unique_paths(&mut report);
        Ok(report)
    }

    pub fn resolve_required_fonts<I, S>(&self, required_names: I) -> Result<ResolveReport>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut report = ResolveReport::default();
        let mut seen_conflicts = HashSet::<(String, String)>::new();

        for required_name in required_names {
            let requested_name = required_name.as_ref().to_owned();
            let raw_matches = self.query_name(&requested_name)?;

            if raw_matches.is_empty() {
                report.missing.push(requested_name);
            } else {
                let (selected_matches, conflicts) =
                    arbitrate_duplicates_by_face(&requested_name, raw_matches);
                for conflict in conflicts {
                    let key = (
                        requested_name.to_lowercase(),
                        conflict.selected_relative_path.clone(),
                    );
                    if seen_conflicts.insert(key) {
                        report.duplicate_conflicts.push(conflict);
                    }
                }
                report.matched.push(ResolvedFont {
                    requested_name,
                    matches: selected_matches,
                });
            }
        }

        populate_unique_paths(&mut report);
        Ok(report)
    }

    fn match_spec_exact_name(
        &self,
        lookup_name: &str,
        req: &FontSpecRequest,
    ) -> Result<Option<SpecMatchResult>> {
        let entries = self.lookup_candidate_entries(lookup_name)?;
        if entries.is_empty() {
            return Ok(None);
        }

        // Collapse multiple name records within the same (relative_path, face_index) into one face entry,
        // preferring family-level match flag if any matching name record is a family name.
        let mut face_entries: Vec<CandidateFaceEntry> = Vec::new();
        let mut face_index_map: HashMap<(String, u32), usize> = HashMap::new();
        for entry in entries {
            let key = (
                entry.font_match.relative_path.clone(),
                entry.font_match.face_index,
            );
            if let Some(&idx) = face_index_map.get(&key) {
                if entry.is_family_match {
                    face_entries[idx].is_family_match = true;
                }
            } else {
                let idx = face_entries.len();
                face_index_map.insert(key, idx);
                face_entries.push(entry);
            }
        }

        let total_family_faces = self.count_total_family_faces(&face_entries)?;
        let style_candidates = face_entries
            .iter()
            .enumerate()
            .map(|(idx, entry)| StyleCandidate {
                index: idx,
                is_family_match: entry.is_family_match,
                weight_class: entry.font_match.weight_class.unwrap_or(400),
                is_bold: entry.font_match.is_bold,
                is_italic: entry.font_match.is_italic,
                num_glyphs: entry.font_match.num_glyphs,
                has_cjk_name: entry.has_cjk_name,
            })
            .collect::<Vec<_>>();

        let Some(outcome) = select_style_candidates(
            &style_candidates,
            total_family_faces,
            req.weight,
            req.is_italic,
        ) else {
            return Ok(None);
        };

        let mut competing = outcome
            .selected_indices
            .iter()
            .map(|&idx| face_entries[idx].font_match.clone())
            .collect::<Vec<_>>();

        sort_by_version_and_mtime(&mut competing);
        let mut winner = competing[0].clone();
        winner.requested_name = req.font_name.clone();

        let duplicate_conflict = build_duplicate_conflict(&req.font_name, &competing);

        let style_warning = if outcome.faux_bold_ineffective {
            Some(format!(
                "Font '{}' uses \\b1 on single heavy face '{}' (weight {}), which cannot synthesize faux bold",
                req.font_name,
                winner.matched_name,
                winner.weight_class.unwrap_or(400)
            ))
        } else if outcome.quality == StyleMatchQuality::ClosestFallback {
            Some(format!(
                "Font '{}' requested ({}, italic={}) had no exact style match; fell back to '{}' (weight {}, italic={})",
                req.font_name,
                req.weight.label(),
                req.is_italic,
                winner.matched_name,
                winner.weight_class.unwrap_or(400),
                winner.is_italic
            ))
        } else {
            None
        };

        Ok(Some(SpecMatchResult {
            requested: req.clone(),
            selected_match: winner,
            quality: outcome.quality,
            duplicate_conflict,
            style_warning,
        }))
    }

    fn count_total_family_faces(&self, entries: &[CandidateFaceEntry]) -> Result<usize> {
        let mut distinct = HashSet::<(u16, bool)>::new();
        let mut family_norms = HashSet::<String>::new();
        for entry in entries {
            distinct.insert((
                entry.font_match.weight_class.unwrap_or(400),
                entry.font_match.is_italic,
            ));
            if !entry.primary_family_norm.is_empty() {
                family_norms.insert(entry.primary_family_norm.clone());
            }
        }

        for fam_norm in family_norms {
            if let Ok(fam_entries) = self.lookup_candidate_entries_by_norm(&fam_norm, &fam_norm) {
                for fe in fam_entries {
                    distinct.insert((
                        fe.font_match.weight_class.unwrap_or(400),
                        fe.font_match.is_italic,
                    ));
                }
            }
        }

        Ok(distinct.len().max(1))
    }

    fn lookup_candidate_entries(&self, font_name: &str) -> Result<Vec<CandidateFaceEntry>> {
        let name_norm = normalize_font_name(font_name);
        if name_norm.is_empty() {
            return Ok(Vec::new());
        }
        self.lookup_candidate_entries_by_norm(font_name, &name_norm)
    }

    fn lookup_candidate_entries_by_norm(
        &self,
        requested_name: &str,
        name_norm: &str,
    ) -> Result<Vec<CandidateFaceEntry>> {
        let read_txn = self
            .db
            .begin_read()
            .context("failed to start redb font index read transaction")?;
        let meta = read_current_meta_record(&read_txn)?;

        let reverse_table = read_txn
            .open_table(REVERSE_INDEX_TABLE)
            .context("failed to open redb font index reverse table")?;
        let Some(relative_paths) = reverse_table
            .get(name_norm)
            .context("failed to read redb font index reverse table")?
            .map(|value| decode_reverse_paths(value.value()))
        else {
            return Ok(Vec::new());
        };
        drop(reverse_table);

        let forward_table = read_txn
            .open_table(FORWARD_INDEX_TABLE)
            .context("failed to open redb font index forward table")?;
        let mut entries = Vec::new();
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

            let face_map: HashMap<u32, &FontFaceIndexRecord> =
                record.faces.iter().map(|f| (f.face_index, f)).collect();

            for name in record
                .names
                .iter()
                .filter(|name| name.name_norm == name_norm)
            {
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

                let face_meta = face_map.get(&name.face_index).copied();
                let weight_class = name
                    .weight_class
                    .or_else(|| face_meta.map(|f| f.weight_class));
                let is_bold = face_meta
                    .map(|f| f.is_bold)
                    .unwrap_or_else(|| weight_class.unwrap_or(400) >= 700);
                let num_glyphs = face_meta.map(|f| f.num_glyphs).unwrap_or(0);
                let font_revision = face_meta.map(|f| f.font_revision).unwrap_or(0);
                let has_cjk_name = face_meta.map(|f| f.has_cjk_name).unwrap_or(false);
                let primary_family_norm = face_meta
                    .map(|f| f.primary_family_norm.clone())
                    .unwrap_or_else(|| name.name_norm.clone());

                let font_path =
                    PathBuf::from(&meta.root_path).join(relative_path_to_path_buf(&relative_path));

                entries.push(CandidateFaceEntry {
                    font_match: FontMatch {
                        requested_name: requested_name.to_owned(),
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
                        weight_class,
                        is_bold,
                        is_italic: name.is_italic,
                        num_glyphs,
                        font_revision,
                        modified_at: record.modified_at,
                    },
                    primary_family_norm,
                    is_family_match: is_family_name_id(name.name_id),
                    has_cjk_name,
                });
            }
        }

        Ok(entries)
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

fn style_redirect_suffix(weight_req: WeightRequest, italic_req: bool) -> Option<&'static str> {
    let bold = weight_req.is_bold_flag();
    match (bold, italic_req) {
        (true, true) => Some(" Bold Italic"),
        (true, false) => Some(" Bold"),
        (false, true) => Some(" Italic"),
        (false, false) => None,
    }
}

fn strip_explicit_regular_suffix(name: &str) -> Option<&str> {
    let trimmed = name.trim();
    let prefix_len = trimmed.len().checked_sub(" Regular".len())?;
    let suffix = trimmed.get(prefix_len..)?;
    suffix
        .eq_ignore_ascii_case(" Regular")
        .then(|| trimmed[..prefix_len].trim_end())
        .filter(|base| !base.is_empty())
}

fn sort_by_version_and_mtime(matches: &mut [FontMatch]) {
    matches.sort_by(|left, right| {
        right
            .font_revision
            .cmp(&left.font_revision)
            .then_with(|| right.modified_at.cmp(&left.modified_at))
            .then_with(|| left.relative_path.cmp(&right.relative_path))
            .then_with(|| left.face_index.cmp(&right.face_index))
    });
}

fn build_duplicate_conflict(
    requested_name: &str,
    sorted_competing: &[FontMatch],
) -> Option<DuplicateFontConflict> {
    if sorted_competing.len() <= 1 {
        return None;
    }

    let winner = &sorted_competing[0];
    let mut seen_rel = HashSet::new();
    seen_rel.insert(winner.relative_path.to_lowercase());

    let mut skipped_files = Vec::new();
    for item in &sorted_competing[1..] {
        if seen_rel.insert(item.relative_path.to_lowercase()) {
            skipped_files.push((
                item.relative_path.clone(),
                item.font_revision,
                item.modified_at,
            ));
        }
    }

    if skipped_files.is_empty() {
        return None;
    }

    Some(DuplicateFontConflict {
        requested_name: requested_name.to_owned(),
        selected_path: winner.canonical_path.clone(),
        selected_relative_path: winner.relative_path.clone(),
        selected_revision: winner.font_revision,
        selected_modified_at: winner.modified_at,
        skipped_files,
    })
}

fn arbitrate_duplicates_by_face(
    requested_name: &str,
    raw_matches: Vec<FontMatch>,
) -> (Vec<FontMatch>, Vec<DuplicateFontConflict>) {
    let mut groups: BTreeMap<(Option<u16>, bool), Vec<FontMatch>> = BTreeMap::new();
    for m in raw_matches {
        groups
            .entry((m.weight_class, m.is_italic))
            .or_default()
            .push(m);
    }

    let mut selected = Vec::new();
    let mut conflicts = Vec::new();

    for (_face_key, mut group) in groups {
        sort_by_version_and_mtime(&mut group);
        let winner_rel = group[0].relative_path.clone();
        if let Some(conflict) = build_duplicate_conflict(requested_name, &group) {
            conflicts.push(conflict);
        }
        for m in group {
            if m.relative_path == winner_rel {
                selected.push(m);
            }
        }
    }

    sort_font_matches(&mut selected);
    (selected, conflicts)
}

fn dedup_font_matches(matches: &mut Vec<FontMatch>) {
    sort_font_matches(matches);
    matches.dedup_by(|a, b| {
        a.relative_path == b.relative_path
            && a.face_index == b.face_index
            && a.matched_name == b.matched_name
    });
}

fn populate_unique_paths(report: &mut ResolveReport) {
    let mut seen_paths = HashSet::new();
    for resolved in &report.matched {
        for font_match in &resolved.matches {
            let key = path_to_db_text(&font_match.canonical_path).to_lowercase();
            if seen_paths.insert(key) {
                report
                    .unique_font_paths
                    .push(font_match.canonical_path.clone());
            }
        }
    }
    report.unique_font_paths.sort();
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

    use crate::font::{
        index::{
            FontSpecRequest, canonicalize_font_root,
            schema::{FontFaceIndexRecord, FontFileIndexRecord, FontNameRecord, build_meta_record},
            store::FontIndex,
        },
        style_match::WeightRequest,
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
                faces: Vec::new(),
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

    #[test]
    fn resolve_font_specs_warns_on_duplicates_and_picks_higher_version_then_newer_mtime()
    -> anyhow::Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;
        let root_path = canonicalize_font_root(&font_root)?;

        let mut records = BTreeMap::new();
        records.insert(
            "old_v1.ttf".to_owned(),
            FontFileIndexRecord {
                file_size: 10,
                modified_at: 500,
                extension: "ttf".to_owned(),
                faces: vec![FontFaceIndexRecord {
                    face_index: 0,
                    primary_family_norm: "dup sans".to_owned(),
                    weight_class: 400,
                    is_bold: false,
                    is_italic: false,
                    num_glyphs: 500,
                    font_revision: 65536, // v1.0
                    has_cjk_name: false,
                }],
                names: vec![FontNameRecord {
                    face_index: 0,
                    name_id: 1,
                    platform_id: 3,
                    encoding_id: 1,
                    language_id: 0x0409,
                    name: "Dup Sans".to_owned(),
                    name_norm: "dup sans".to_owned(),
                    weight_class: Some(400),
                    is_italic: false,
                }],
            },
        );
        records.insert(
            "new_v2.ttf".to_owned(),
            FontFileIndexRecord {
                file_size: 10,
                modified_at: 100, // older mtime, but higher font_revision!
                extension: "ttf".to_owned(),
                faces: vec![FontFaceIndexRecord {
                    face_index: 0,
                    primary_family_norm: "dup sans".to_owned(),
                    weight_class: 400,
                    is_bold: false,
                    is_italic: false,
                    num_glyphs: 500,
                    font_revision: 2 * 65536, // v2.0
                    has_cjk_name: false,
                }],
                names: vec![FontNameRecord {
                    face_index: 0,
                    name_id: 1,
                    platform_id: 3,
                    encoding_id: 1,
                    language_id: 0x0409,
                    name: "Dup Sans".to_owned(),
                    name_norm: "dup sans".to_owned(),
                    weight_class: Some(400),
                    is_italic: false,
                }],
            },
        );

        let meta = build_meta_record(&root_path, 0, records.iter());
        let index = FontIndex::open(&db_path)?;
        index.write_rebuilt_index(&meta, &records)?;

        let report = index.resolve_font_specs(&[FontSpecRequest {
            font_name: "Dup Sans".to_owned(),
            weight: WeightRequest::Regular,
            is_italic: false,
        }])?;

        assert_eq!(report.unique_font_paths, vec![root_path.join("new_v2.ttf")]);
        assert_eq!(report.duplicate_conflicts.len(), 1);
        assert_eq!(
            report.duplicate_conflicts[0].selected_relative_path,
            "new_v2.ttf"
        );
        assert_eq!(report.duplicate_conflicts[0].skipped_files.len(), 1);
        assert_eq!(
            report.duplicate_conflicts[0].skipped_files[0].0,
            "old_v1.ttf"
        );
        Ok(())
    }
}
