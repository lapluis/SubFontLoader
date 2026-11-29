use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, bail};

use crate::{
    discover,
    font::{
        self, format_font_revision,
        glyphs::{FaceGlyphCheck, GlyphCoverageChecker},
        index::{
            FontIndex, FontIndexInspection, FontMatch, FontSpecRequest, IndexProgress,
            IndexQuerySession, ResolveReport, ResolvedFont, ScanSummary, canonicalize_font_root,
            inspect_existing_index, normalize_font_name,
        },
        style_match::StyleMatchQuality,
        system::{self as system_fonts, SystemFontLibrary},
    },
    font_loader::{FailedFont, FontSession, LoadSummary},
    subtitle::{
        self, RealStyleLookup, SubtitleAnalyzeOptions, SubtitleFileError, SubtitleWarning,
        SubtitleWarningKind, check_hardcoded_style_suffix,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CheckWarningKind {
    MissingGlyphs,
    NoCharacterInfo,
    DuplicateFont,
    UndefinedStyle,
    FontSuffix,
    FontCompatibility,
    AssSyntax,
    TagResidue,
    SubsetOrEmbedded,
    InputOrIndex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckWarning {
    pub kind: CheckWarningKind,
    pub status: String,
    pub item: String,
    pub detail: String,
    pub location: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubtitleResolveOptions {
    pub avoid_system_fonts: bool,
    pub check_missing_glyphs: bool,
    pub skip_zero_duration_lines: bool,
}

impl Default for SubtitleResolveOptions {
    fn default() -> Self {
        Self {
            avoid_system_fonts: true,
            check_missing_glyphs: true,
            skip_zero_duration_lines: true,
        }
    }
}

#[derive(Debug)]
pub struct DirectFontLoadOutcome {
    pub loaded_groups: Vec<(PathBuf, Vec<String>)>,
    pub failed_fonts: Vec<FailedFont>,
    pub check_warnings: Vec<CheckWarning>,
}

#[derive(Debug)]
pub struct SubtitleLoadOutcome {
    pub subtitle_count: usize,
    pub required_alias_count: usize,
    pub declared_but_unused_aliases: Vec<String>,
    pub system_aliases: Vec<String>,
    pub resolve_report: ResolveReport,
    pub load_summary: LoadSummary,
    pub failed_subtitle_files: Vec<SubtitleFileError>,
    pub warnings: Vec<String>,
    pub check_warnings: Vec<CheckWarning>,
}

struct CombinedStyleLookup<'a> {
    query: &'a IndexQuerySession,
    system_lib: Option<&'a SystemFontLibrary>,
}

impl RealStyleLookup for CombinedStyleLookup<'_> {
    fn has_real_style(&self, base_family: &str, need_bold: bool, need_italic: bool) -> bool {
        if let Some(sys) = self.system_lib {
            let norm = normalize_font_name(base_family);
            let sys_has = match (need_bold, need_italic) {
                (true, true) => sys.has_real_bold_italic_face(&norm),
                (true, false) => sys.has_real_bold_face(&norm),
                (false, true) => sys.has_real_italic_face(&norm),
                (false, false) => sys.contains_alias(&norm),
            };
            if sys_has {
                return true;
            }
        }
        self.query
            .family_has_real_style(base_family, need_bold, need_italic)
            .unwrap_or(false)
    }
}

pub fn inspect_index_status(font_root: &Path, db_path: &Path) -> Result<FontIndexInspection> {
    inspect_existing_index(db_path, font_root)
}

pub fn ensure_index_on_startup<F>(
    font_root: &Path,
    db_path: &Path,
    on_progress: F,
) -> Result<FontIndexInspection>
where
    F: FnMut(IndexProgress),
{
    ensure_index_on_startup_with_cancel(font_root, db_path, on_progress, &AtomicBool::new(false))
}

pub fn ensure_index_on_startup_with_cancel<F>(
    font_root: &Path,
    db_path: &Path,
    on_progress: F,
    cancel: &AtomicBool,
) -> Result<FontIndexInspection>
where
    F: FnMut(IndexProgress),
{
    let font_root = canonicalize_font_root(font_root)?;

    if let FontIndexInspection::OutdatedSchema { schema_version } =
        inspect_index_status(&font_root, db_path)?
    {
        return Ok(FontIndexInspection::OutdatedSchema { schema_version });
    }

    let mut index = FontIndex::open(db_path)?;
    index
        .update_bound_root_with_cancel(&font_root, on_progress, cancel)
        .map(FontIndexInspection::Ready)
}

pub fn update_or_rebuild_index<F>(
    font_root: &Path,
    db_path: &Path,
    on_progress: F,
) -> Result<ScanSummary>
where
    F: FnMut(IndexProgress),
{
    update_or_rebuild_index_with_cancel(font_root, db_path, on_progress, &AtomicBool::new(false))
}

pub fn update_or_rebuild_index_with_cancel<F>(
    font_root: &Path,
    db_path: &Path,
    on_progress: F,
    cancel: &AtomicBool,
) -> Result<ScanSummary>
where
    F: FnMut(IndexProgress),
{
    let mut index = FontIndex::open(db_path)?;
    let font_root = canonicalize_font_root(font_root)?;

    match index.active_font_root()? {
        Some(active_root) if discover::paths_equal(&active_root, &font_root) => {
            index.update_bound_root_with_cancel(&font_root, on_progress, cancel)
        }
        _ => index.rebuild_root_with_cancel(&font_root, on_progress, cancel),
    }
}

pub fn ensure_index_ready(font_root: &Path, db_path: &Path) -> Result<()> {
    match inspect_index_status(font_root, db_path)? {
        FontIndexInspection::Ready(_) => Ok(()),
        FontIndexInspection::RootMismatch {
            indexed_root,
            configured_root,
        } => bail!(
            "font index is bound to {}; build the index for {} before loading subtitles",
            indexed_root.display(),
            configured_root.display()
        ),
        FontIndexInspection::MissingMetadata => {
            bail!("font index is missing; build the index before loading subtitles")
        }
        FontIndexInspection::OutdatedSchema { schema_version } => bail!(
            "font index schema version {schema_version} is outdated; rebuild the index before loading subtitles"
        ),
    }
}

pub fn resolve_and_load_subtitles_with_options(
    inputs: &[PathBuf],
    font_root: &Path,
    db_path: &Path,
    options: SubtitleResolveOptions,
    session: &mut FontSession,
) -> Result<SubtitleLoadOutcome> {
    ensure_index_ready(font_root, db_path)?;

    let prepared =
        discover::prepare_subtitle_inputs(inputs).context("failed to prepare subtitle inputs")?;
    let subtitles = &prepared.paths;
    if subtitles.is_empty() {
        bail!("no supported subtitle files (.ass, .ssa) were found");
    }

    let font_report = subtitle::analyze_subtitle_font_report_with_options(
        subtitles,
        SubtitleAnalyzeOptions {
            skip_zero_duration: options.skip_zero_duration_lines,
        },
    )?;

    let required_alias_count = font_report.required_fonts.len();
    let declared_but_unused_aliases = font_report
        .declared_but_unused_fonts
        .iter()
        .cloned()
        .collect::<Vec<_>>();

    let index = FontIndex::open(db_path)?;
    let query_session = index.query_session()?;
    let system_lib = options
        .avoid_system_fonts
        .then(system_fonts::cached_system_font_library);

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

    collect_subtitle_diagnostics(
        &font_report,
        &query_session,
        system_lib,
        &mut check_warnings,
    );

    let mut system_aliases_set = BTreeSet::<String>::new();
    let mut locally_loaded_names = HashSet::<String>::new();
    let mut matched_by_name: BTreeMap<String, Vec<FontMatch>> = BTreeMap::new();
    let mut missing_names = Vec::<String>::new();
    let mut missing_seen = HashSet::<String>::new();
    let mut duplicate_conflicts = Vec::new();
    let mut seen_dup_keys = HashSet::<(String, String)>::new();
    let mut seen_style_warns = HashSet::<String>::new();
    let mut glyph_targets = Vec::<(FontSpecRequest, PathBuf, u32, String)>::new();

    for spec in &font_report.required_specs {
        let local_res = query_session.match_spec(spec)?;

        if let Some(sys_lib) = system_lib
            && let Some(sys_match) =
                sys_lib.match_spec(&spec.font_name, spec.weight, spec.is_italic)
        {
            // Only let a local face override a system font if system lacked the exact style
            // (e.g. Windows only has Regular, while local library has a real Bold/Italic face).
            let prefer_local = sys_match.quality < StyleMatchQuality::ExactFace
                && local_res
                    .as_ref()
                    .is_some_and(|local| local.quality > sys_match.quality);

            if !prefer_local {
                if sys_match.faux_bold_ineffective {
                    let msg = format!(
                        "Font '{}' uses \\b1 on heavy system face '{}' (weight {}), which cannot synthesize faux bold",
                        spec.font_name, sys_match.face.display_name, sys_match.face.weight_class
                    );
                    if seen_style_warns.insert(msg.clone()) {
                        check_warnings.push(CheckWarning {
                            kind: CheckWarningKind::FontCompatibility,
                            status: "Font Compat".to_owned(),
                            item: spec.font_name.clone(),
                            detail: msg,
                            location: "Windows Fonts".to_owned(),
                        });
                    }
                }
                insert_ci_vec_or_set(&mut system_aliases_set, &spec.font_name);
                glyph_targets.push((
                    spec.clone(),
                    sys_match.face.path.clone(),
                    sys_match.face.face_index,
                    spec.font_name.clone(),
                ));
                continue;
            }
        }

        match local_res {
            Some(res) => {
                locally_loaded_names.insert(spec.font_name.to_lowercase());
                if let Some(conflict) = res.duplicate_conflict {
                    let dup_key = (
                        spec.font_name.to_lowercase(),
                        conflict.selected_relative_path.clone(),
                    );
                    if seen_dup_keys.insert(dup_key) {
                        check_warnings.push(CheckWarning {
                            kind: CheckWarningKind::DuplicateFont,
                            status: "Duplicate Font".to_owned(),
                            item: conflict.requested_name.clone(),
                            detail: conflict.detail_message(),
                            location: conflict.selected_path.display().to_string(),
                        });
                        duplicate_conflicts.push(conflict);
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
                        location: res.selected_match.canonical_path.display().to_string(),
                    });
                }

                glyph_targets.push((
                    spec.clone(),
                    res.selected_match.canonical_path.clone(),
                    res.selected_match.face_index,
                    spec.font_name.clone(),
                ));
                matched_by_name
                    .entry(spec.font_name.clone())
                    .or_default()
                    .push(res.selected_match);
            }
            None => {
                if missing_seen.insert(spec.font_name.to_lowercase()) {
                    missing_names.push(spec.font_name.clone());
                }
            }
        }
    }

    // Remove names from missing/system sets if another weight/italic of that family was loaded locally
    missing_names.retain(|name| {
        let lower = name.to_lowercase();
        !locally_loaded_names.contains(&lower)
            && !system_aliases_set
                .iter()
                .any(|s| s.eq_ignore_ascii_case(name))
    });
    let system_aliases = system_aliases_set
        .into_iter()
        .filter(|name| !locally_loaded_names.contains(&name.to_lowercase()))
        .collect::<Vec<_>>();

    let mut resolve_report = ResolveReport {
        matched: Vec::new(),
        missing: missing_names,
        unique_font_paths: Vec::new(),
        duplicate_conflicts,
        style_warnings: Vec::new(),
    };

    let mut seen_unique_paths = HashSet::new();
    for (requested_name, mut matches) in matched_by_name {
        matches.dedup_by(|a, b| {
            a.relative_path == b.relative_path
                && a.face_index == b.face_index
                && a.matched_name == b.matched_name
        });
        for m in &matches {
            let key = m.canonical_path.to_string_lossy().to_lowercase();
            if seen_unique_paths.insert(key) {
                resolve_report
                    .unique_font_paths
                    .push(m.canonical_path.clone());
            }
        }
        resolve_report.matched.push(ResolvedFont {
            requested_name,
            matches,
        });
    }
    resolve_report.unique_font_paths.sort();

    if options.check_missing_glyphs {
        verify_glyph_coverage(&font_report, &glyph_targets, &mut check_warnings);
    }

    let load_summary = session
        .load_fonts(resolve_report.unique_font_paths.clone())
        .context("failed to load resolved local fonts")?;

    Ok(SubtitleLoadOutcome {
        subtitle_count: subtitles.len(),
        required_alias_count,
        declared_but_unused_aliases,
        system_aliases,
        resolve_report,
        load_summary,
        failed_subtitle_files: font_report.failed_files,
        warnings: prepared.warnings,
        check_warnings,
    })
}

pub fn load_direct_font_files(
    paths: &[PathBuf],
    session: &mut FontSession,
) -> Result<DirectFontLoadOutcome> {
    if paths.is_empty() {
        bail!("no font files were provided");
    }

    #[derive(Clone)]
    struct DirectFontCandidate {
        path: PathBuf,
        aliases: Vec<String>,
        primary_face_keys: Vec<(String, u16, bool)>,
        max_revision: u32,
        modified_nanos: i64,
    }

    let mut candidates = Vec::<DirectFontCandidate>::new();
    let mut failed_fonts = Vec::new();
    let mut check_warnings = Vec::new();

    for path in paths {
        if !path.is_file() || !discover::is_supported_font(path) {
            failed_fonts.push(FailedFont {
                path: path.clone(),
                error: "unsupported font file; expected .ttf, .otf, .ttc, or .otc".to_owned(),
            });
            continue;
        }

        let modified_nanos = fs::metadata(path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
            .unwrap_or(0);

        match font::analyze_font_file(path) {
            Ok(analysis) => {
                let mut aliases = Vec::new();
                let mut primary_face_keys = Vec::new();
                let mut max_revision = 0u32;

                for face in &analysis.faces {
                    max_revision = max_revision.max(face.font_revision);
                    if let Some(family) = &face.family_name {
                        push_unique_alias(&mut aliases, family.clone());
                        primary_face_keys.push((
                            normalize_font_name(family),
                            face.weight_class.unwrap_or(400),
                            face.is_italic,
                        ));
                    } else if let Some(full) = &face.full_name {
                        push_unique_alias(&mut aliases, full.clone());
                        primary_face_keys.push((
                            normalize_font_name(full),
                            face.weight_class.unwrap_or(400),
                            face.is_italic,
                        ));
                    } else {
                        for alias in &face.aliases {
                            push_unique_alias(&mut aliases, alias.value.clone());
                        }
                    }
                }
                if aliases.is_empty()
                    && let Some(file_name) = path.file_name()
                {
                    aliases.push(file_name.to_string_lossy().into_owned());
                }

                candidates.push(DirectFontCandidate {
                    path: path.clone(),
                    aliases,
                    primary_face_keys,
                    max_revision,
                    modified_nanos,
                });
            }
            Err(error) => failed_fonts.push(FailedFont {
                path: path.clone(),
                error: format!("{error:#}"),
            }),
        }
    }

    if candidates.is_empty() {
        let details = failed_fonts
            .iter()
            .map(|failure| format!("{}: {}", failure.path.display(), failure.error))
            .collect::<Vec<_>>()
            .join("\n");
        bail!("no valid font files to load:\n{details}");
    }

    // Arbitrate duplicate single-face / identical-face-set font files by higher version -> newer mtime
    candidates.sort_by(|a, b| {
        b.max_revision
            .cmp(&a.max_revision)
            .then_with(|| b.modified_nanos.cmp(&a.modified_nanos))
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut claimed_faces: BTreeMap<(String, u16, bool), (PathBuf, u32)> = BTreeMap::new();
    let mut valid_paths = Vec::new();
    let mut aliases_by_path = BTreeMap::<PathBuf, Vec<String>>::new();

    for cand in candidates {
        if !cand.primary_face_keys.is_empty()
            && cand
                .primary_face_keys
                .iter()
                .all(|key| !key.0.is_empty() && claimed_faces.contains_key(key))
        {
            let (winner_path, winner_rev) = &claimed_faces[&cand.primary_face_keys[0]];
            let item_label = cand
                .aliases
                .first()
                .cloned()
                .unwrap_or_else(|| cand.path.display().to_string());
            check_warnings.push(CheckWarning {
                kind: CheckWarningKind::DuplicateFont,
                status: "Duplicate Font".to_owned(),
                item: item_label,
                detail: format!(
                    "Skipped duplicate {} ({}); kept {} ({})",
                    file_label(&cand.path),
                    format_font_revision(cand.max_revision),
                    file_label(winner_path),
                    format_font_revision(*winner_rev)
                ),
                location: cand.path.display().to_string(),
            });
            continue;
        }

        for key in &cand.primary_face_keys {
            if !key.0.is_empty() {
                claimed_faces
                    .entry(key.clone())
                    .or_insert_with(|| (cand.path.clone(), cand.max_revision));
            }
        }

        valid_paths.push(cand.path.clone());
        aliases_by_path.insert(cand.path, cand.aliases);
    }

    let load_summary = session
        .load_fonts(valid_paths)
        .context("failed to load font files")?;

    let loaded_groups = load_summary
        .loaded
        .into_iter()
        .map(|loaded| {
            let aliases = aliases_by_path.remove(&loaded.path).unwrap_or_default();
            (loaded.path, aliases)
        })
        .collect();
    failed_fonts.extend(load_summary.failed);

    Ok(DirectFontLoadOutcome {
        loaded_groups,
        failed_fonts,
        check_warnings,
    })
}

pub fn load_direct_font_archive(
    archive_path: &Path,
    session: &mut FontSession,
) -> Result<DirectFontLoadOutcome> {
    let prepared = discover::prepare_direct_font_archive(archive_path)?;
    let outcome = load_direct_font_files(&prepared.paths, session)?;

    if session.loaded_count() > 0 {
        session.attach_extractions(prepared.extractions);
    }

    Ok(outcome)
}

fn collect_subtitle_diagnostics(
    report: &subtitle::SubtitleFontReport,
    query: &IndexQuerySession,
    system_lib: Option<&SystemFontLibrary>,
    out: &mut Vec<CheckWarning>,
) {
    let lookup = CombinedStyleLookup { query, system_lib };
    let mut seen_global_compat = HashSet::<(String, String)>::new();

    for (sub_path, usage) in &report.files {
        for warn in &usage.warnings {
            match warn.kind {
                SubtitleWarningKind::FontSuffixAntiPattern
                | SubtitleWarningKind::FontCompatibility => {
                    let key = (warn.item.to_lowercase(), warn.message.clone());
                    if seen_global_compat.insert(key) {
                        out.push(subtitle_warning_to_check_warning(sub_path, warn));
                    }
                }
                _ => out.push(subtitle_warning_to_check_warning(sub_path, warn)),
            }
        }

        // Dynamic hardcoded style-suffix check against local FontIndex & SystemFontLibrary
        for ctx in &usage.used_contexts {
            if let Some((suffix, base, tag_hint)) =
                check_hardcoded_style_suffix(&ctx.font_name, Some(&lookup))
            {
                let message = format!(
                    "Hardcoded '{suffix}' suffix on family with real style face; prefer '{base}' with {tag_hint}"
                );
                let key = (ctx.font_name.to_lowercase(), message.clone());
                if seen_global_compat.insert(key) {
                    out.push(CheckWarning {
                        kind: CheckWarningKind::FontSuffix,
                        status: SubtitleWarningKind::FontSuffixAntiPattern
                            .label()
                            .to_owned(),
                        item: ctx.font_name.clone(),
                        detail: message,
                        location: format_sub_location(sub_path, Some(ctx.first_line)),
                    });
                }
            }
        }
    }
}

fn subtitle_warning_to_check_warning(path: &Path, warn: &SubtitleWarning) -> CheckWarning {
    let kind = match warn.kind {
        SubtitleWarningKind::UndefinedStyle => CheckWarningKind::UndefinedStyle,
        SubtitleWarningKind::AssSyntax => CheckWarningKind::AssSyntax,
        SubtitleWarningKind::TagResidue => CheckWarningKind::TagResidue,
        SubtitleWarningKind::SubsetComment | SubtitleWarningKind::EmbeddedSection => {
            CheckWarningKind::SubsetOrEmbedded
        }
        SubtitleWarningKind::FontSuffixAntiPattern => CheckWarningKind::FontSuffix,
        SubtitleWarningKind::FontCompatibility => CheckWarningKind::FontCompatibility,
    };

    CheckWarning {
        kind,
        status: warn.kind.label().to_owned(),
        item: warn.item.clone(),
        detail: warn.message.clone(),
        location: format_sub_location(path, warn.line),
    }
}

type CharFileLinesMap = BTreeMap<char, BTreeMap<PathBuf, BTreeSet<usize>>>;

fn verify_glyph_coverage(
    report: &subtitle::SubtitleFontReport,
    targets: &[(FontSpecRequest, PathBuf, u32, String)],
    out: &mut Vec<CheckWarning>,
) {
    let mut checker = GlyphCoverageChecker::new();
    // Aggregate missing characters per font name across its specs: font_name -> char -> sub_path -> lines
    let mut missing_by_font: BTreeMap<String, (PathBuf, CharFileLinesMap)> = BTreeMap::new();
    let mut no_cmap_fonts = BTreeSet::<String>::new();

    for (spec, font_path, face_index, display_name) in targets {
        let Some(char_locs) = report.spec_char_locations.get(spec) else {
            continue;
        };
        if char_locs.is_empty() {
            continue;
        }

        match checker.check_chars(font_path, *face_index, char_locs.keys()) {
            FaceGlyphCheck::Supported { missing } => {
                if missing.is_empty() {
                    continue;
                }
                let entry = missing_by_font
                    .entry(display_name.clone())
                    .or_insert_with(|| (font_path.clone(), BTreeMap::new()));
                for ch in missing {
                    if let Some(per_file) = char_locs.get(&ch) {
                        let target_file_map = entry.1.entry(ch).or_default();
                        for (sub_path, lines) in per_file {
                            target_file_map
                                .entry(sub_path.clone())
                                .or_default()
                                .extend(lines.iter().copied());
                        }
                    }
                }
            }
            FaceGlyphCheck::NoCharacterInfo => {
                if no_cmap_fonts.insert(display_name.to_lowercase()) {
                    out.push(CheckWarning {
                        kind: CheckWarningKind::NoCharacterInfo,
                        status: "No Char Map".to_owned(),
                        item: display_name.clone(),
                        detail: "Font face contains no usable Unicode character map (cmap)"
                            .to_owned(),
                        location: font_path.display().to_string(),
                    });
                }
            }
            FaceGlyphCheck::ReadFailed(_) => {}
        }
    }

    for (font_name, (font_path, char_map)) in missing_by_font {
        let chars_str: String = char_map.keys().collect();
        let char_count = char_map.len();

        let mut file_lines: BTreeMap<PathBuf, BTreeSet<usize>> = BTreeMap::new();
        for per_file in char_map.values() {
            for (sub_path, lines) in per_file {
                file_lines
                    .entry(sub_path.clone())
                    .or_default()
                    .extend(lines.iter().copied());
            }
        }

        let loc_summary = file_lines
            .iter()
            .take(3)
            .map(|(sub_path, lines)| {
                let l_str = lines
                    .iter()
                    .take(5)
                    .map(|l| format!("#{l}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let suffix = if lines.len() > 5 { ", ..." } else { "" };
                format!("{} ({l_str}{suffix})", file_label(sub_path))
            })
            .collect::<Vec<_>>()
            .join("; ");
        let more_files = if file_lines.len() > 3 {
            format!(" (+{} file(s))", file_lines.len() - 3)
        } else {
            String::new()
        };

        out.push(CheckWarning {
            kind: CheckWarningKind::MissingGlyphs,
            status: "Missing Chars".to_owned(),
            item: font_name,
            detail: format!(
                "Lack of {char_count} character(s): 「{chars_str}」 — {loc_summary}{more_files}"
            ),
            location: font_path.display().to_string(),
        });
    }
}

fn format_sub_location(path: &Path, line: Option<usize>) -> String {
    match line {
        Some(l) => format!("{}#{l}", path.display()),
        None => path.display().to_string(),
    }
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn insert_ci_vec_or_set(set: &mut BTreeSet<String>, value: &str) {
    if !set
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(value))
    {
        set.insert(value.to_owned());
    }
}

fn push_unique_alias(aliases: &mut Vec<String>, alias: String) {
    if !aliases.iter().any(|existing| existing == &alias) {
        aliases.push(alias);
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, thread, time::Duration};

    use super::*;

    fn first_system_ttf() -> Option<(PathBuf, String)> {
        let fonts_dir = PathBuf::from(std::env::var_os("WINDIR")?).join("Fonts");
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
                return Some((path, family.clone()));
            }
        }
        None
    }

    #[test]
    fn resolve_and_load_emits_duplicate_missing_glyph_and_compat_warnings() -> Result<()> {
        let Some((src_font, family_name)) = first_system_ttf() else {
            return Ok(());
        };

        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;

        // Copy two identical font files with different timestamps to trigger duplicate detection
        let copy_older = font_root.join("copy_a.ttf");
        let copy_newer = font_root.join("copy_b.ttf");
        fs::copy(&src_font, &copy_older)?;
        thread::sleep(Duration::from_millis(20));
        fs::write(&copy_newer, fs::read(&src_font)?)?;

        {
            let mut index = FontIndex::open(&db_path)?;
            index.rebuild_root(&font_root)?;
        }

        // Craft subtitle with subset comment, undefined style, CJK encoding warning, and PUA/unmapped char U+10FFFD
        let sub_path = temp_dir.path().join("test_ep01.ass");
        let ass_content = format!(
            concat!(
                "[Script Info]\n",
                "; Font Subset: ZZZZZZ99 - OriginalFont\n",
                "[V4+ Styles]\n",
                "Format: Name, Fontname, Bold, Italic, Encoding\n",
                "Style: Default,{family},0,0,1\n",
                "Style: UnusedStyle,SomeUnusedFont,0,0,1\n",
                "[Events]\n",
                "Format: Start, End, Style, Text\n",
                "Dialogue: 0:00:01.00,0:00:03.00,GhostStyle,Hello \u{10FFFD}\n",
                "Dialogue: 0:00:03.00,0:00:05.00,Default,{{\\fn方正准圆_GBK\\fe136}}Text\n",
            ),
            family = family_name
        );
        fs::write(&sub_path, ass_content)?;

        let mut session = FontSession::new();
        let outcome = resolve_and_load_subtitles_with_options(
            std::slice::from_ref(&sub_path),
            &font_root,
            &db_path,
            SubtitleResolveOptions {
                avoid_system_fonts: false,
                check_missing_glyphs: true,
                skip_zero_duration_lines: true,
            },
            &mut session,
        )?;

        // Only the newer duplicate file should be loaded
        assert_eq!(outcome.resolve_report.unique_font_paths.len(), 1);
        assert!(outcome.resolve_report.unique_font_paths[0].ends_with("copy_b.ttf"));
        assert_eq!(
            outcome.declared_but_unused_aliases,
            vec!["SomeUnusedFont".to_owned()]
        );

        assert!(
            outcome
                .check_warnings
                .iter()
                .any(|w| w.kind == CheckWarningKind::DuplicateFont)
        );
        assert!(
            outcome
                .check_warnings
                .iter()
                .any(|w| w.kind == CheckWarningKind::MissingGlyphs
                    && w.detail.contains('\u{10FFFD}'))
        );
        assert!(
            outcome
                .check_warnings
                .iter()
                .any(|w| w.kind == CheckWarningKind::UndefinedStyle && w.item == "GhostStyle")
        );
        assert!(
            outcome
                .check_warnings
                .iter()
                .any(|w| w.kind == CheckWarningKind::SubsetOrEmbedded)
        );
        assert!(
            outcome
                .check_warnings
                .iter()
                .any(|w| w.kind == CheckWarningKind::FontCompatibility)
        );

        session.unload_all()?;
        Ok(())
    }
}
