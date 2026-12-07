use std::{
    collections::{BTreeMap, HashMap, HashSet},
    convert::Infallible,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, bail};

use crate::{
    font::{
        self, format_font_revision,
        glyphs::GlyphCoverageChecker,
        is_family_name_id, is_gdi_family_name_id,
        style_match::{
            SpecMatchCandidate, StyleCandidate, StyleMatchQuality, format_style_fallback_warning,
            resolve_spec_with_fallbacks, select_style_candidates,
        },
    },
    index::IndexCancelledError,
    model::{FontSpecRequest, normalize_font_name},
    scanner::{self, CollationFontInput},
    subtitle::{self, RealStyleLookup, SubtitleAnalyzeOptions, SubtitleFileError},
};

use super::{
    CheckWarning, CheckWarningKind, FailedFont,
    diagnostics::{
        collect_subtitle_diagnostics_with_lookup, verify_glyph_coverage_with_checker_and_cancel,
    },
    push_unique_alias,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollationOptions {
    pub check_missing_glyphs: bool,
    pub skip_zero_duration_lines: bool,
}

impl Default for CollationOptions {
    fn default() -> Self {
        Self {
            check_missing_glyphs: true,
            skip_zero_duration_lines: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollationUsedFontFile {
    pub path: PathBuf,
    pub display_path: String,
    pub aliases: Vec<String>,
    pub requested_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollationUnusedFontFile {
    pub path: PathBuf,
    pub display_path: String,
    pub aliases: Vec<String>,
}

#[derive(Debug)]
pub struct CollationOutcome {
    pub subtitle_count: usize,
    pub scanned_font_count: usize,
    pub required_alias_count: usize,
    pub used_font_files: Vec<CollationUsedFontFile>,
    pub unused_font_files: Vec<CollationUnusedFontFile>,
    pub missing_aliases: Vec<String>,
    pub declared_but_unused_aliases: Vec<String>,
    pub failed_fonts: Vec<FailedFont>,
    pub failed_subtitle_files: Vec<SubtitleFileError>,
    pub warnings: Vec<String>,
    pub check_warnings: Vec<CheckWarning>,
}

pub fn collate_subtitles_and_fonts(
    inputs: &[PathBuf],
    options: CollationOptions,
) -> Result<CollationOutcome> {
    collate_subtitles_and_fonts_with_progress(inputs, options, |_, _| {})
}

pub fn collate_subtitles_and_fonts_with_progress<F>(
    inputs: &[PathBuf],
    options: CollationOptions,
    on_progress: F,
) -> Result<CollationOutcome>
where
    F: FnMut(usize, usize),
{
    collate_subtitles_and_fonts_with_progress_and_cancel(
        inputs,
        options,
        on_progress,
        &AtomicBool::new(false),
    )
}

pub fn collate_subtitles_and_fonts_with_progress_and_cancel<F>(
    inputs: &[PathBuf],
    options: CollationOptions,
    mut on_progress: F,
    cancel: &AtomicBool,
) -> Result<CollationOutcome>
where
    F: FnMut(usize, usize),
{
    check_cancelled(cancel)?;
    let prepared =
        scanner::prepare_collation_inputs(inputs).context("failed to prepare collation inputs")?;
    check_cancelled(cancel)?;
    if prepared.subtitles.is_empty() {
        if prepared.warnings.is_empty() {
            bail!("no supported subtitle files (.ass, .ssa) were found");
        }
        bail!(
            "no supported subtitle files (.ass, .ssa) were found:\n{}",
            prepared.warnings.join("\n")
        );
    }

    let font_report = subtitle::analyze_subtitle_font_report_with_options(
        &prepared.subtitles,
        SubtitleAnalyzeOptions {
            skip_zero_duration: options.skip_zero_duration_lines,
        },
    )?;
    check_cancelled(cancel)?;

    let required_alias_count = font_report.required_fonts.len();
    let declared_but_unused_aliases = font_report
        .declared_but_unused_fonts
        .iter()
        .cloned()
        .collect::<Vec<_>>();

    let mut check_warnings = Vec::<CheckWarning>::new();
    for input_warn in &prepared.warnings {
        check_warnings.push(CheckWarning {
            kind: CheckWarningKind::InputOrIndex,
            status: "Input Warning".to_owned(),
            item: "Input".to_owned(),
            detail: input_warn.clone(),
            location: "—".to_owned(),
        });
    }

    if prepared.fonts.is_empty() {
        check_warnings.push(CheckWarning {
            kind: CheckWarningKind::InputOrIndex,
            status: "Input Warning".to_owned(),
            item: "Fonts".to_owned(),
            detail: "No font files (.ttf, .otf, .ttc, .otc) were provided".to_owned(),
            location: "—".to_owned(),
        });
    }

    let scanned_font_count = prepared.fonts.len();
    let mut glyph_checker = GlyphCoverageChecker::new();
    let (collection, failed_fonts) = InMemoryFontCollection::from_inputs(
        &prepared.fonts,
        options.check_missing_glyphs.then_some(&mut glyph_checker),
        &mut on_progress,
        cancel,
    )?;

    collect_subtitle_diagnostics_with_lookup(&font_report, &collection, &mut check_warnings);

    let mut used_file_indices = HashSet::<usize>::new();
    let mut used_by_file = BTreeMap::<usize, (Vec<String>, Vec<String>)>::new();
    let mut matched_names = HashSet::<String>::new();
    let mut missing_names = Vec::<String>::new();
    let mut missing_seen = HashSet::<String>::new();
    let mut seen_dup_keys = HashSet::<(String, String)>::new();
    let mut seen_style_warns = HashSet::<String>::new();
    let mut glyph_targets = Vec::<(FontSpecRequest, PathBuf, u32, String)>::new();

    for spec in &font_report.required_specs {
        match collection.match_spec(spec) {
            Some(res) => {
                matched_names.insert(spec.font_name.to_lowercase());
                let file_idx = res.winner.file_idx;
                used_file_indices.insert(file_idx);

                let (aliases, requested_names) = used_by_file.entry(file_idx).or_default();
                push_unique_alias(aliases, res.winner.matched_name.clone());
                push_unique_alias(requested_names, spec.font_name.clone());

                if let Some(dup_detail) = res.duplicate_detail {
                    let dup_key = (
                        spec.font_name.to_lowercase(),
                        res.winner.display_path.clone(),
                    );
                    if seen_dup_keys.insert(dup_key) {
                        check_warnings.push(CheckWarning {
                            kind: CheckWarningKind::DuplicateFont,
                            status: "Duplicate Font".to_owned(),
                            item: spec.font_name.clone(),
                            detail: dup_detail,
                            location: res.winner.display_path.clone(),
                        });
                    }
                }

                if let Some(style_warn) = res.style_warning
                    && seen_style_warns.insert(style_warn.clone())
                {
                    check_warnings.push(CheckWarning {
                        kind: CheckWarningKind::FontCompatibility,
                        status: "Style Fallback".to_owned(),
                        item: spec.font_name.clone(),
                        detail: style_warn,
                        location: res.winner.display_path.clone(),
                    });
                }

                glyph_targets.push((
                    spec.clone(),
                    res.winner.path.clone(),
                    res.winner.face_index,
                    spec.font_name.clone(),
                ));
            }
            None => {
                if missing_seen.insert(spec.font_name.to_lowercase()) {
                    missing_names.push(spec.font_name.clone());
                }
            }
        }
    }

    missing_names.retain(|name| !matched_names.contains(&name.to_lowercase()));

    if options.check_missing_glyphs {
        verify_glyph_coverage_with_checker_and_cancel(
            &font_report,
            &glyph_targets,
            &mut glyph_checker,
            cancel,
            &mut check_warnings,
        )?;
    }

    let mut used_font_files = Vec::new();
    let mut unused_font_files = Vec::new();

    for (file_idx, file_record) in collection.files.iter().enumerate() {
        if let Some((aliases, requested_names)) = used_by_file.remove(&file_idx) {
            used_font_files.push(CollationUsedFontFile {
                path: file_record.path.clone(),
                display_path: file_record.display_path.clone(),
                aliases,
                requested_names,
            });
        } else if !used_file_indices.contains(&file_idx) {
            unused_font_files.push(CollationUnusedFontFile {
                path: file_record.path.clone(),
                display_path: file_record.display_path.clone(),
                aliases: file_record.summary_aliases.clone(),
            });
        }
    }

    used_font_files.sort_by(|a, b| a.display_path.cmp(&b.display_path));
    unused_font_files.sort_by(|a, b| a.display_path.cmp(&b.display_path));

    Ok(CollationOutcome {
        subtitle_count: prepared.subtitles.len(),
        scanned_font_count,
        required_alias_count,
        used_font_files,
        unused_font_files,
        missing_aliases: missing_names,
        declared_but_unused_aliases,
        failed_fonts,
        failed_subtitle_files: font_report.failed_files,
        warnings: prepared.warnings,
        check_warnings,
    })
}

struct ParsedFontFile {
    path: PathBuf,
    display_path: String,
    summary_aliases: Vec<String>,
}

#[derive(Debug, Clone)]
struct IndexedFaceEntry {
    file_idx: usize,
    path: PathBuf,
    display_path: String,
    face_index: u32,
    matched_name: String,
    primary_family_norm: String,
    is_family_match: bool,
    is_gdi_family_match: bool,
    weight_class: u16,
    width_class: u16,
    is_bold: bool,
    is_italic: bool,
    num_glyphs: u16,
    font_revision: u32,
    modified_at: i64,
    has_cjk_name: bool,
}

struct InMemorySpecMatch {
    winner: IndexedFaceEntry,
    quality: StyleMatchQuality,
    duplicate_detail: Option<String>,
    style_warning: Option<String>,
}

impl SpecMatchCandidate for InMemorySpecMatch {
    fn quality(&self) -> StyleMatchQuality {
        self.quality
    }

    fn weight_class(&self) -> u16 {
        self.winner.weight_class
    }

    fn is_italic(&self) -> bool {
        self.winner.is_italic
    }

    fn matched_name(&self) -> &str {
        &self.winner.matched_name
    }

    fn set_quality_and_warning(&mut self, quality: StyleMatchQuality, warning: Option<String>) {
        self.quality = quality;
        self.style_warning = warning;
    }
}

#[derive(Default)]
struct InMemoryFontCollection {
    files: Vec<ParsedFontFile>,
    alias_entries: HashMap<String, Vec<IndexedFaceEntry>>,
    family_distinct_styles: HashMap<String, usize>,
    real_bold_families: HashSet<String>,
    real_italic_families: HashSet<String>,
    real_bold_italic_families: HashSet<String>,
}

impl InMemoryFontCollection {
    fn from_inputs<F>(
        inputs: &[CollationFontInput],
        mut glyph_checker: Option<&mut GlyphCoverageChecker>,
        on_progress: &mut F,
        cancel: &AtomicBool,
    ) -> Result<(Self, Vec<FailedFont>)>
    where
        F: FnMut(usize, usize),
    {
        let mut collection = Self::default();
        let mut failed_fonts = Vec::new();
        let mut family_styles: HashMap<String, HashSet<(u16, bool, u16)>> = HashMap::new();
        let total = inputs.len();
        on_progress(0, total);

        for (idx, input) in inputs.iter().enumerate() {
            check_cancelled(cancel)?;
            let modified_at = fs::metadata(&input.path)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
                .unwrap_or(0);

            let analyzed = fs::read(&input.path)
                .with_context(|| format!("failed to read font file {}", input.path.display()))
                .and_then(|bytes| {
                    let analysis = font::analyze_font_data(input.path.clone(), &bytes)?;
                    Ok((analysis, bytes))
                });

            match analyzed {
                Ok((analysis, bytes)) => {
                    if let Some(checker) = glyph_checker.as_deref_mut() {
                        checker.cache_font_bytes(input.path.clone(), bytes);
                    }
                    let mut summary_aliases = Vec::new();
                    for face in &analysis.faces {
                        if let Some(family) = &face.family_name {
                            push_unique_alias(&mut summary_aliases, family.clone());
                        } else if let Some(full) = &face.full_name {
                            push_unique_alias(&mut summary_aliases, full.clone());
                        } else {
                            for alias in &face.aliases {
                                push_unique_alias(&mut summary_aliases, alias.value.clone());
                            }
                        }
                    }
                    if summary_aliases.is_empty()
                        && let Some(file_name) = input.path.file_name()
                    {
                        summary_aliases.push(file_name.to_string_lossy().into_owned());
                    }

                    let file_idx = collection.files.len();
                    collection.files.push(ParsedFontFile {
                        path: input.path.clone(),
                        display_path: input.display_path.clone(),
                        summary_aliases,
                    });

                    for face in analysis.faces {
                        let primary_family_norm = face
                            .family_name
                            .as_deref()
                            .or(face.full_name.as_deref())
                            .or(face.postscript_name.as_deref())
                            .map(normalize_font_name)
                            .unwrap_or_default();
                        let weight_class = face.weight_class.unwrap_or(400);
                        let is_bold_face = face.is_bold || weight_class >= 600;

                        if !primary_family_norm.is_empty() {
                            family_styles
                                .entry(primary_family_norm.clone())
                                .or_default()
                                .insert((weight_class, face.is_italic, face.width_class));
                        }

                        let mut seen_face_aliases = HashSet::<(String, bool, bool)>::new();
                        for alias in face.aliases {
                            let norm = normalize_font_name(&alias.value);
                            if norm.is_empty() {
                                continue;
                            }
                            let is_fam = is_family_name_id(alias.name_id);
                            let is_gdi_fam = is_gdi_family_name_id(alias.name_id);
                            if is_fam {
                                if is_bold_face && face.is_italic {
                                    collection.real_bold_italic_families.insert(norm.clone());
                                } else if is_bold_face {
                                    collection.real_bold_families.insert(norm.clone());
                                } else if face.is_italic {
                                    collection.real_italic_families.insert(norm.clone());
                                }
                            }

                            if seen_face_aliases.insert((norm.clone(), is_fam, is_gdi_fam)) {
                                collection.alias_entries.entry(norm).or_default().push(
                                    IndexedFaceEntry {
                                        file_idx,
                                        path: input.path.clone(),
                                        display_path: input.display_path.clone(),
                                        face_index: face.face_index,
                                        matched_name: alias.value,
                                        primary_family_norm: primary_family_norm.clone(),
                                        is_family_match: is_fam,
                                        is_gdi_family_match: is_gdi_fam,
                                        weight_class,
                                        width_class: face.width_class,
                                        is_bold: face.is_bold,
                                        is_italic: face.is_italic,
                                        num_glyphs: face.num_glyphs,
                                        font_revision: face.font_revision,
                                        modified_at,
                                        has_cjk_name: face.has_cjk_name,
                                    },
                                );
                            }
                        }
                    }
                }
                Err(error) => {
                    failed_fonts.push(FailedFont {
                        path: PathBuf::from(&input.display_path),
                        error: format!("{error:#}"),
                    });
                }
            }

            on_progress(idx + 1, total);
        }

        for (fam, styles) in family_styles {
            collection.family_distinct_styles.insert(fam, styles.len());
        }

        Ok((collection, failed_fonts))
    }

    fn match_spec(&self, req: &FontSpecRequest) -> Option<InMemorySpecMatch> {
        let Ok(matched) = resolve_spec_with_fallbacks::<_, Infallible, _>(req, |lookup_name, r| {
            Ok(self.match_spec_exact_name(lookup_name, r))
        });
        matched
    }

    fn match_spec_exact_name(
        &self,
        lookup_name: &str,
        req: &FontSpecRequest,
    ) -> Option<InMemorySpecMatch> {
        let norm = normalize_font_name(lookup_name);
        if norm.is_empty() {
            return None;
        }

        let entries = self.alias_entries.get(&norm)?;
        if entries.is_empty() {
            return None;
        }

        let mut face_entries: Vec<IndexedFaceEntry> = Vec::new();
        let mut face_map: HashMap<(usize, u32), usize> = HashMap::new();
        for entry in entries {
            let key = (entry.file_idx, entry.face_index);
            if let Some(&idx) = face_map.get(&key) {
                face_entries[idx].is_family_match |= entry.is_family_match;
                face_entries[idx].is_gdi_family_match |= entry.is_gdi_family_match;
            } else {
                let idx = face_entries.len();
                face_map.insert(key, idx);
                face_entries.push(entry.clone());
            }
        }

        let total_family_faces = self.count_total_family_faces(&face_entries);
        let style_candidates = face_entries
            .iter()
            .enumerate()
            .map(|(idx, entry)| StyleCandidate {
                index: idx,
                is_family_match: entry.is_family_match,
                is_gdi_family_match: entry.is_gdi_family_match,
                weight_class: entry.weight_class,
                width_class: entry.width_class,
                is_bold: entry.is_bold,
                is_italic: entry.is_italic,
                num_glyphs: entry.num_glyphs,
                has_cjk_name: entry.has_cjk_name,
            })
            .collect::<Vec<_>>();

        let outcome = select_style_candidates(
            &style_candidates,
            total_family_faces,
            req.weight,
            req.is_italic,
        )?;

        let mut competing = outcome
            .selected_indices
            .iter()
            .map(|&idx| face_entries[idx].clone())
            .collect::<Vec<_>>();
        competing.sort_by(|left, right| {
            right
                .font_revision
                .cmp(&left.font_revision)
                .then_with(|| right.modified_at.cmp(&left.modified_at))
                .then_with(|| left.display_path.cmp(&right.display_path))
                .then_with(|| left.face_index.cmp(&right.face_index))
        });

        let winner = competing[0].clone();
        let duplicate_detail = build_duplicate_detail(&competing);

        let style_warning = format_style_fallback_warning(
            req,
            &outcome,
            &winner.matched_name,
            winner.weight_class,
            winner.is_italic,
        );

        Some(InMemorySpecMatch {
            winner,
            quality: outcome.quality,
            duplicate_detail,
            style_warning,
        })
    }

    fn count_total_family_faces(&self, entries: &[IndexedFaceEntry]) -> usize {
        let mut max_faces = 1usize;
        let mut distinct = HashSet::<(u16, bool, u16)>::new();
        for entry in entries {
            distinct.insert((entry.weight_class, entry.is_italic, entry.width_class));
            if let Some(&count) = self.family_distinct_styles.get(&entry.primary_family_norm) {
                max_faces = max_faces.max(count);
            }
        }
        max_faces.max(distinct.len()).max(1)
    }
}

impl RealStyleLookup for InMemoryFontCollection {
    fn has_real_style(&self, base_family: &str, need_bold: bool, need_italic: bool) -> bool {
        let norm = normalize_font_name(base_family);
        if norm.is_empty() {
            return false;
        }
        match (need_bold, need_italic) {
            (true, true) => self.real_bold_italic_families.contains(&norm),
            (true, false) => self.real_bold_families.contains(&norm),
            (false, true) => self.real_italic_families.contains(&norm),
            (false, false) => self.alias_entries.contains_key(&norm),
        }
    }
}

fn check_cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(IndexCancelledError.into());
    }
    Ok(())
}

fn build_duplicate_detail(sorted_competing: &[IndexedFaceEntry]) -> Option<String> {
    if sorted_competing.len() <= 1 {
        return None;
    }

    let winner = &sorted_competing[0];
    let mut seen_paths = HashSet::new();
    seen_paths.insert(winner.display_path.to_lowercase());

    let mut skipped = Vec::new();
    for item in &sorted_competing[1..] {
        if seen_paths.insert(item.display_path.to_lowercase()) {
            skipped.push(format!(
                "{} ({})",
                item.display_path,
                format_font_revision(item.font_revision)
            ));
        }
    }

    if skipped.is_empty() {
        return None;
    }

    Some(format!(
        "Selected {} ({}) by higher version / newer timestamp; skipped duplicate(s): {}",
        winner.display_path,
        format_font_revision(winner.font_revision),
        skipped.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Write};

    use super::*;

    fn two_distinct_system_ttfs() -> Option<((PathBuf, String), (PathBuf, String))> {
        let fonts_dir = PathBuf::from(std::env::var_os("WINDIR")?).join("Fonts");
        let mut found: Vec<(PathBuf, String)> = Vec::new();
        for entry in fs::read_dir(fonts_dir).ok()?.flatten() {
            let path = entry.path();
            if !path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("ttf"))
            {
                continue;
            }
            if let Ok(analysis) = font::analyze_font_file(&path)
                && let Some(face) = analysis.faces.first()
                && let Some(family) = &face.family_name
            {
                let norm = normalize_font_name(family);
                if !found
                    .iter()
                    .any(|(_, existing)| normalize_font_name(existing) == norm)
                {
                    found.push((path, family.clone()));
                    if found.len() == 2 {
                        return Some((found.remove(0), found.remove(0)));
                    }
                }
            }
        }
        None
    }

    #[test]
    fn collate_reports_used_unused_missing_and_warnings_without_index() -> Result<()> {
        let Some(((used_src, used_family), (unused_src, _unused_family))) =
            two_distinct_system_ttfs()
        else {
            return Ok(());
        };

        let temp_dir = tempfile::tempdir()?;
        let used_font = temp_dir.path().join("used_font.ttf");
        let unused_font = temp_dir.path().join("unused_font.ttf");
        fs::copy(&used_src, &used_font)?;
        fs::copy(&unused_src, &unused_font)?;

        let sub_path = temp_dir.path().join("ep01.ass");
        fs::write(
            &sub_path,
            format!(
                concat!(
                    "[V4+ Styles]\n",
                    "Format: Name, Fontname, Bold, Italic, Encoding\n",
                    "Style: Default,{used_family},0,0,1\n",
                    "Style: MissingStyle,NonExistentCollationFont,0,0,1\n",
                    "Style: UnusedStyle,DeclaredUnusedFont,0,0,1\n",
                    "[Events]\n",
                    "Format: Start, End, Style, Text\n",
                    "Dialogue: 0:00:01.00,0:00:03.00,Default,Hello \u{10FFFD}\n",
                    "Dialogue: 0:00:03.00,0:00:05.00,MissingStyle,World\n",
                ),
                used_family = used_family
            ),
        )?;

        let outcome = collate_subtitles_and_fonts(
            &[sub_path, used_font.clone(), unused_font.clone()],
            CollationOptions::default(),
        )?;

        assert_eq!(outcome.subtitle_count, 1);
        assert_eq!(outcome.scanned_font_count, 2);
        assert_eq!(outcome.used_font_files.len(), 1);
        assert!(outcome.used_font_files[0].path.ends_with("used_font.ttf"));
        assert_eq!(outcome.unused_font_files.len(), 1);
        assert!(
            outcome.unused_font_files[0]
                .path
                .ends_with("unused_font.ttf")
        );
        assert_eq!(
            outcome.missing_aliases,
            vec!["NonExistentCollationFont".to_owned()]
        );
        assert_eq!(
            outcome.declared_but_unused_aliases,
            vec!["DeclaredUnusedFont".to_owned()]
        );
        assert!(
            outcome
                .check_warnings
                .iter()
                .any(|w| w.kind == CheckWarningKind::MissingGlyphs)
        );
        Ok(())
    }

    #[test]
    fn collate_supports_mixed_archive_with_subtitles_and_fonts() -> Result<()> {
        let Some(((used_src, used_family), (unused_src, _))) = two_distinct_system_ttfs() else {
            return Ok(());
        };

        let temp_dir = tempfile::tempdir()?;
        let pack_zip = temp_dir.path().join("release.zip");
        {
            let file = fs::File::create(&pack_zip)?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("ep01.ass", options)?;
            writer.write_all(
                format!(
                    "[V4+ Styles]\nFormat: Name, Fontname\nStyle: Default,{used_family}\n[Events]\nFormat: Start, End, Style, Text\nDialogue: 0:00:01.00,0:00:02.00,Default,Hi\n"
                )
                .as_bytes(),
            )?;
            writer.start_file("Fonts/Used.ttf", options)?;
            writer.write_all(&fs::read(&used_src)?)?;
            writer.start_file("Fonts/Extra.ttf", options)?;
            writer.write_all(&fs::read(&unused_src)?)?;
            writer.finish()?;
        }

        let outcome = collate_subtitles_and_fonts(&[pack_zip], CollationOptions::default())?;
        assert_eq!(outcome.subtitle_count, 1);
        assert_eq!(outcome.used_font_files.len(), 1);
        assert_eq!(
            outcome.used_font_files[0].display_path,
            "release.zip/Fonts/Used.ttf"
        );
        assert_eq!(outcome.unused_font_files.len(), 1);
        assert_eq!(
            outcome.unused_font_files[0].display_path,
            "release.zip/Fonts/Extra.ttf"
        );
        assert!(outcome.missing_aliases.is_empty());
        Ok(())
    }

    #[test]
    fn collate_warns_on_sections_outside_core_ass_sections() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let sub_path = temp_dir.path().join("extra_sections.ass");
        fs::write(
            &sub_path,
            concat!(
                "[Script Info]\n",
                "Title: Extra Sections Test\n",
                "[Aegisub Project Garbage]\n",
                "Last Style Storage: Default\n",
                "[V4+ Styles]\n",
                "Format: Name, Fontname\n",
                "Style: Default,Arial\n",
                "[Events]\n",
                "Format: Start, End, Style, Text\n",
                "Dialogue: 0:00:01.00,0:00:02.00,Default,Hi\n",
                "[Aegisub Extradata]\n",
                "Data: 1,a,b\n",
            ),
        )?;

        let outcome = collate_subtitles_and_fonts(&[sub_path], CollationOptions::default())?;
        let extra_warnings: Vec<_> = outcome
            .check_warnings
            .iter()
            .filter(|w| w.kind == CheckWarningKind::ExtraSection)
            .collect();
        assert_eq!(extra_warnings.len(), 2);
        assert_eq!(extra_warnings[0].status, "Extra Section");
        assert_eq!(extra_warnings[0].item, "[Aegisub Project Garbage]");
        assert!(extra_warnings[0].location.ends_with("#3"));
        assert_eq!(extra_warnings[1].status, "Extra Section");
        assert_eq!(extra_warnings[1].item, "[Aegisub Extradata]");
        assert!(extra_warnings[1].location.ends_with("#11"));
        assert!(
            !outcome
                .check_warnings
                .iter()
                .any(|w| w.kind == CheckWarningKind::MissingSection)
        );
        Ok(())
    }

    #[test]
    fn collate_warns_when_core_ass_sections_are_missing() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let sub_path = temp_dir.path().join("missing_script_info.ass");
        fs::write(
            &sub_path,
            concat!(
                "Title: Missing Script Info\n",
                "[V4+ Styles]\n",
                "Format: Name, Fontname\n",
                "Style: Default,Arial\n",
                "[Events]\n",
                "Format: Start, End, Style, Text\n",
                "Dialogue: 0:00:01.00,0:00:02.00,Default,Hi\n",
            ),
        )?;

        let outcome = collate_subtitles_and_fonts(&[sub_path], CollationOptions::default())?;
        let missing_warnings: Vec<_> = outcome
            .check_warnings
            .iter()
            .filter(|w| w.kind == CheckWarningKind::MissingSection)
            .collect();
        assert_eq!(missing_warnings.len(), 1);
        assert_eq!(missing_warnings[0].status, "Missing Section");
        assert_eq!(missing_warnings[0].item, "[Script Info]");
        Ok(())
    }
}
