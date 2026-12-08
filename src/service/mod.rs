mod collation;
mod diagnostics;
mod session;

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, bail};

use crate::{
    font::{self, format_font_revision, style_match::StyleMatchQuality},
    font_loader::is_font_load_cancelled,
    index::{
        FontIndex, IndexCancelledError, cached_system_font_library_with, canonicalize_font_root,
        inspect_existing_index, invalidate_system_font_library as clear_system_font_cache,
        is_recoverable_index_error,
    },
    model::FontSpecRequest,
    scanner,
    subtitle::{self, SubtitleAnalyzeOptions, SubtitleFileError},
};

use diagnostics::{
    GlyphCheckTarget, collect_subtitle_diagnostics, file_label, verify_glyph_coverage_with_cancel,
};

pub use crate::{
    font_loader::{FailedFont, LoadSummary, LoadedFont, UnloadSummary},
    index::{
        FontIndexInspection, FontMatch, IndexProgress, ResolveReport, ResolvedFont, ScanSummary,
        invalidate_system_font_library, is_index_cancelled,
    },
    model::{normalize_font_name, strip_windows_verbatim_prefix},
    scanner::DroppedInputKind,
    subtitle::SubtitleFileError as ServiceSubtitleFileError,
};
pub use collation::{
    CollationOptions, CollationOutcome, CollationUnusedFontFile, CollationUsedFontFile,
    collate_subtitles_and_fonts, collate_subtitles_and_fonts_with_progress,
    collate_subtitles_and_fonts_with_progress_and_cancel,
};
pub use session::ManagedFontSession;

pub fn is_operation_cancelled(error: &anyhow::Error) -> bool {
    is_index_cancelled(error) || is_font_load_cancelled(error)
}

pub(super) fn check_cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(IndexCancelledError.into());
    }
    Ok(())
}

pub(super) fn file_modified_nanos(path: &Path) -> i64 {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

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
    MissingSection,
    ExtraSection,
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
    pub check_warnings: Vec<CheckWarning>,
}

#[derive(Debug)]
pub struct FontRootSwitchOutcome {
    pub summary: ScanSummary,
    pub unloaded_count: usize,
    pub unload_error: Option<String>,
}

pub fn classify_dropped_inputs(inputs: &[PathBuf]) -> DroppedInputKind {
    scanner::classify_dropped_inputs(inputs)
}

pub fn paths_equal(left: &Path, right: &Path) -> bool {
    scanner::paths_equal(left, right)
}

pub fn inspect_index_status(font_root: &Path, db_path: &Path) -> Result<FontIndexInspection> {
    inspect_existing_index(db_path, font_root)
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
    clear_system_font_cache();
    let mut index = FontIndex::open(db_path)?;
    let font_root = canonicalize_font_root(font_root)?;
    let discovery = scanner::discover_fonts_detailed(&font_root, true);

    let active_root = match index.active_font_root() {
        Ok(root) => root,
        Err(error) if is_recoverable_index_error(&error) => None,
        Err(error) => return Err(error),
    };

    match active_root {
        Some(active_root) if scanner::paths_equal(&active_root, &font_root) => index
            .update_bound_root_with_cancel(
                &font_root,
                &discovery.paths,
                &discovery.inaccessible_dirs,
                &discovery.warnings,
                on_progress,
                cancel,
            ),
        _ => index.rebuild_root_with_cancel(
            &font_root,
            &discovery.paths,
            &discovery.warnings,
            on_progress,
            cancel,
        ),
    }
}

pub fn switch_font_root_with_cancel<F>(
    session: &mut ManagedFontSession,
    font_root: &Path,
    db_path: &Path,
    on_progress: F,
    cancel: &AtomicBool,
) -> Result<FontRootSwitchOutcome>
where
    F: FnMut(IndexProgress),
{
    clear_system_font_cache();
    let unload_summary = session.unload_all();
    let unloaded_count = unload_summary.unloaded.len();
    let unload_error = format_unload_issues(&unload_summary);

    let font_root = canonicalize_font_root(font_root)?;
    let (font_paths, scan_warnings) = scanner::discover_fonts_lossy(&font_root, true);
    let mut index = FontIndex::open(db_path)?;
    let summary = index.rebuild_root_with_cancel(
        &font_root,
        &font_paths,
        &scan_warnings,
        on_progress,
        cancel,
    )?;

    Ok(FontRootSwitchOutcome {
        summary,
        unloaded_count,
        unload_error,
    })
}

fn format_unload_issues(summary: &UnloadSummary) -> Option<String> {
    let mut parts = Vec::new();
    for failed in &summary.failed {
        parts.push(format!("{}: {}", failed.path.display(), failed.error));
    }
    if let Some(warning) = &summary.broadcast_warning {
        parts.push(warning.clone());
    }
    (!parts.is_empty()).then(|| parts.join("; "))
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
    session: &mut ManagedFontSession,
) -> Result<SubtitleLoadOutcome> {
    resolve_and_load_subtitles_with_progress(
        inputs,
        font_root,
        db_path,
        options,
        session,
        |_, _| {},
    )
}

pub fn resolve_and_load_subtitles_with_progress<F>(
    inputs: &[PathBuf],
    font_root: &Path,
    db_path: &Path,
    options: SubtitleResolveOptions,
    session: &mut ManagedFontSession,
    on_progress: F,
) -> Result<SubtitleLoadOutcome>
where
    F: FnMut(usize, usize),
{
    resolve_and_load_subtitles_with_progress_and_cancel(
        inputs,
        font_root,
        db_path,
        options,
        session,
        on_progress,
        &AtomicBool::new(false),
    )
}

pub fn resolve_and_load_subtitles_with_progress_and_cancel<F>(
    inputs: &[PathBuf],
    font_root: &Path,
    db_path: &Path,
    options: SubtitleResolveOptions,
    session: &mut ManagedFontSession,
    on_progress: F,
    cancel: &AtomicBool,
) -> Result<SubtitleLoadOutcome>
where
    F: FnMut(usize, usize),
{
    check_cancelled(cancel)?;
    ensure_index_ready(font_root, db_path)?;

    let prepared =
        scanner::prepare_subtitle_inputs(inputs).context("failed to prepare subtitle inputs")?;
    check_cancelled(cancel)?;
    let subtitles = &prepared.paths;
    if subtitles.is_empty() {
        if prepared.warnings.is_empty() {
            bail!("no supported subtitle files (.ass, .ssa) were found");
        }
        bail!(
            "no supported subtitle files (.ass, .ssa) were found:\n{}",
            prepared.warnings.join("\n")
        );
    }

    let font_report = subtitle::analyze_subtitle_font_report_with_options(
        subtitles,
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

    let index = FontIndex::open(db_path)?;
    let query_session = index.query_session()?;
    let system_lib = options
        .avoid_system_fonts
        .then(|| cached_system_font_library_with(scanner::discover_system_font_paths));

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
        system_lib.as_deref(),
        &mut check_warnings,
    );

    let (resolve_report, system_aliases, glyph_targets) = resolve_required_specs(
        &font_report.required_specs,
        &query_session,
        system_lib.as_deref(),
        &mut check_warnings,
    )?;

    if options.check_missing_glyphs {
        verify_glyph_coverage_with_cancel(
            &font_report,
            &glyph_targets,
            cancel,
            &mut check_warnings,
        )?;
    }

    let load_summary = session
        .load_fonts_with_progress_and_cancel(
            resolve_report.unique_font_paths.clone(),
            on_progress,
            cancel,
        )
        .context("failed to load resolved local fonts")?;

    if let Some(broadcast_warn) = &load_summary.broadcast_warning {
        check_warnings.push(CheckWarning {
            kind: CheckWarningKind::InputOrIndex,
            status: "Broadcast Warning".to_owned(),
            item: "WM_FONTCHANGE".to_owned(),
            detail: broadcast_warn.clone(),
            location: "Windows GDI".to_owned(),
        });
    }

    Ok(SubtitleLoadOutcome {
        subtitle_count: subtitles.len(),
        required_alias_count,
        declared_but_unused_aliases,
        system_aliases,
        resolve_report,
        load_summary,
        failed_subtitle_files: font_report.failed_files,
        check_warnings,
    })
}

fn resolve_required_specs(
    required_specs: &BTreeSet<FontSpecRequest>,
    query_session: &crate::index::IndexQuerySession,
    system_lib: Option<&crate::index::SystemFontLibrary>,
    check_warnings: &mut Vec<CheckWarning>,
) -> Result<(ResolveReport, Vec<String>, Vec<GlyphCheckTarget>)> {
    let mut system_aliases_set = BTreeSet::<String>::new();
    let mut locally_loaded_names = HashSet::<String>::new();
    let mut matched_by_name: BTreeMap<String, Vec<FontMatch>> = BTreeMap::new();
    let mut missing_names = Vec::<String>::new();
    let mut missing_seen = HashSet::<String>::new();
    let mut duplicate_conflicts = Vec::new();
    let mut seen_dup_keys = HashSet::<(String, String)>::new();
    let mut seen_style_warns = HashSet::<String>::new();
    let mut glyph_targets = Vec::<GlyphCheckTarget>::new();

    for spec in required_specs {
        let sys_match =
            system_lib.and_then(|lib| lib.match_spec(&spec.font_name, spec.weight, spec.is_italic));

        // Avoid querying redb when a system font already provides an exact style match.
        let local_res = if sys_match
            .as_ref()
            .is_some_and(|m| m.quality == StyleMatchQuality::ExactFace)
        {
            None
        } else {
            query_session.match_spec(spec)?
        };

        if let Some(sys_match) = sys_match {
            let prefer_local = sys_match.quality < StyleMatchQuality::ExactFace
                && local_res
                    .as_ref()
                    .is_some_and(|local| local.quality > sys_match.quality);

            if !prefer_local {
                record_system_match_warnings(
                    spec,
                    &sys_match,
                    &mut seen_style_warns,
                    check_warnings,
                );
                insert_ci_vec_or_set(&mut system_aliases_set, &spec.font_name);
                glyph_targets.push(GlyphCheckTarget {
                    spec: spec.clone(),
                    font_path: sys_match.face.path,
                    face_index: sys_match.face.face_index,
                    display_name: spec.font_name.clone(),
                });
                continue;
            }
        }

        let lower_name = spec.font_name.to_lowercase();
        match local_res {
            Some(res) => {
                locally_loaded_names.insert(lower_name.clone());
                if let Some(conflict) = res.duplicate_conflict {
                    let dup_key = (lower_name, conflict.selected_relative_path.clone());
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

                glyph_targets.push(GlyphCheckTarget {
                    spec: spec.clone(),
                    font_path: res.selected_match.canonical_path.clone(),
                    face_index: res.selected_match.face_index,
                    display_name: spec.font_name.clone(),
                });
                matched_by_name
                    .entry(spec.font_name.clone())
                    .or_default()
                    .push(res.selected_match);
            }
            None => {
                if missing_seen.insert(lower_name) {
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

    let resolve_report = build_resolve_report(matched_by_name, missing_names, duplicate_conflicts);
    Ok((resolve_report, system_aliases, glyph_targets))
}

fn record_system_match_warnings(
    spec: &FontSpecRequest,
    sys_match: &crate::index::SystemStyleMatch,
    seen_style_warns: &mut HashSet<String>,
    check_warnings: &mut Vec<CheckWarning>,
) {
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
    } else if let Some(style_warn) = &sys_match.style_warning
        && seen_style_warns.insert(style_warn.clone())
    {
        check_warnings.push(CheckWarning {
            kind: CheckWarningKind::FontCompatibility,
            status: "Style Fallback".to_owned(),
            item: spec.font_name.clone(),
            detail: style_warn.clone(),
            location: "Windows Fonts".to_owned(),
        });
    }
}

fn build_resolve_report(
    matched_by_name: BTreeMap<String, Vec<FontMatch>>,
    missing: Vec<String>,
    duplicate_conflicts: Vec<crate::index::DuplicateFontConflict>,
) -> ResolveReport {
    let mut resolve_report = ResolveReport {
        matched: Vec::new(),
        missing,
        unique_font_paths: Vec::new(),
        duplicate_conflicts,
    };

    let mut seen_unique_paths = HashSet::new();
    for (requested_name, mut matches) in matched_by_name {
        matches.sort_by(|a, b| {
            a.relative_path
                .cmp(&b.relative_path)
                .then_with(|| a.face_index.cmp(&b.face_index))
                .then_with(|| a.matched_name.cmp(&b.matched_name))
        });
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
    resolve_report
}

pub fn load_direct_font_files(
    paths: &[PathBuf],
    session: &mut ManagedFontSession,
) -> Result<DirectFontLoadOutcome> {
    load_direct_font_files_with_progress(paths, session, |_, _| {})
}

pub fn load_direct_font_files_with_progress<F>(
    paths: &[PathBuf],
    session: &mut ManagedFontSession,
    on_progress: F,
) -> Result<DirectFontLoadOutcome>
where
    F: FnMut(usize, usize),
{
    load_direct_font_files_with_progress_and_cancel(
        paths,
        session,
        on_progress,
        &AtomicBool::new(false),
    )
}

pub fn load_direct_font_files_with_progress_and_cancel<F>(
    paths: &[PathBuf],
    session: &mut ManagedFontSession,
    on_progress: F,
    cancel: &AtomicBool,
) -> Result<DirectFontLoadOutcome>
where
    F: FnMut(usize, usize),
{
    check_cancelled(cancel)?;
    if paths.is_empty() {
        bail!("no font files were provided");
    }

    let (candidates, mut failed_fonts) = collect_direct_font_candidates(paths, cancel)?;
    if candidates.is_empty() {
        let details = failed_fonts
            .iter()
            .map(|failure| format!("{}: {}", failure.path.display(), failure.error))
            .collect::<Vec<_>>()
            .join("\n");
        bail!("no valid font files to load:\n{details}");
    }

    let mut check_warnings = Vec::new();
    let (valid_paths, mut aliases_by_path) =
        arbitrate_direct_font_candidates(candidates, &mut check_warnings);

    let load_summary = session
        .load_fonts_with_progress_and_cancel(valid_paths, on_progress, cancel)
        .context("failed to load font files")?;

    if let Some(broadcast_warn) = &load_summary.broadcast_warning {
        check_warnings.push(CheckWarning {
            kind: CheckWarningKind::InputOrIndex,
            status: "Broadcast Warning".to_owned(),
            item: "WM_FONTCHANGE".to_owned(),
            detail: broadcast_warn.clone(),
            location: "Windows GDI".to_owned(),
        });
    }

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

#[derive(Clone)]
struct DirectFontCandidate {
    path: PathBuf,
    aliases: Vec<String>,
    primary_face_keys: Vec<(String, u16, bool, u16)>,
    max_revision: u32,
    modified_nanos: i64,
}

fn collect_direct_font_candidates(
    paths: &[PathBuf],
    cancel: &AtomicBool,
) -> Result<(Vec<DirectFontCandidate>, Vec<FailedFont>)> {
    let mut candidates = Vec::new();
    let mut failed_fonts = Vec::new();

    for path in paths {
        check_cancelled(cancel)?;
        if !path.is_file() || !scanner::is_supported_font(path) {
            failed_fonts.push(FailedFont {
                path: path.clone(),
                error: "unsupported font file; expected .ttf, .otf, .ttc, or .otc".to_owned(),
            });
            continue;
        }

        let modified_nanos = file_modified_nanos(path);
        match font::analyze_font_file(path) {
            Ok(analysis) => {
                let aliases = analysis.summary_aliases(path);
                let mut primary_face_keys = Vec::new();
                let mut max_revision = 0u32;

                for face in &analysis.faces {
                    max_revision = max_revision.max(face.font_revision);
                    if let Some(primary) = face.family_name.as_deref().or(face.full_name.as_deref())
                    {
                        primary_face_keys.push((
                            normalize_font_name(primary),
                            face.weight_class,
                            face.is_italic,
                            face.width_class,
                        ));
                    }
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

    Ok((candidates, failed_fonts))
}

fn arbitrate_direct_font_candidates(
    mut candidates: Vec<DirectFontCandidate>,
    check_warnings: &mut Vec<CheckWarning>,
) -> (Vec<PathBuf>, BTreeMap<PathBuf, Vec<String>>) {
    // Arbitrate duplicate single-face / identical-face-set font files by higher version -> newer mtime
    candidates.sort_by(|a, b| {
        b.max_revision
            .cmp(&a.max_revision)
            .then_with(|| b.modified_nanos.cmp(&a.modified_nanos))
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut claimed_faces: BTreeMap<(String, u16, bool, u16), (PathBuf, u32)> = BTreeMap::new();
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

    (valid_paths, aliases_by_path)
}

pub fn load_direct_font_archive(
    archive_path: &Path,
    session: &mut ManagedFontSession,
) -> Result<DirectFontLoadOutcome> {
    load_direct_font_archive_with_progress(archive_path, session, |_, _| {})
}

pub fn load_direct_font_archive_with_progress<F>(
    archive_path: &Path,
    session: &mut ManagedFontSession,
    on_progress: F,
) -> Result<DirectFontLoadOutcome>
where
    F: FnMut(usize, usize),
{
    load_direct_font_archive_with_progress_and_cancel(
        archive_path,
        session,
        on_progress,
        &AtomicBool::new(false),
    )
}

pub fn load_direct_font_archive_with_progress_and_cancel<F>(
    archive_path: &Path,
    session: &mut ManagedFontSession,
    on_progress: F,
    cancel: &AtomicBool,
) -> Result<DirectFontLoadOutcome>
where
    F: FnMut(usize, usize),
{
    check_cancelled(cancel)?;
    let before_count = session.loaded_count();
    let prepared = scanner::prepare_direct_font_archive(archive_path)?;
    let outcome = load_direct_font_files_with_progress_and_cancel(
        &prepared.paths,
        session,
        on_progress,
        cancel,
    )?;

    if session.loaded_count() > before_count {
        session.attach_extractions(prepared.extractions);
    }

    Ok(outcome)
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
            let (font_paths, warnings) = scanner::discover_fonts_lossy(&font_root, true);
            index.rebuild_root_with_progress(&font_root, &font_paths, &warnings, |_| {})?;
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

        let mut session = ManagedFontSession::new();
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

        let unload = session.unload_all();
        assert!(unload.failed.is_empty());
        Ok(())
    }

    #[test]
    fn switch_font_root_unloads_existing_session_and_rebuilds_index() -> Result<()> {
        let Some((src_font, family_name)) = first_system_ttf() else {
            return Ok(());
        };

        let temp_dir = tempfile::tempdir()?;
        let root_a = temp_dir.path().join("fonts_a");
        let root_b = temp_dir.path().join("fonts_b");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&root_a)?;
        fs::create_dir(&root_b)?;

        let font_a = root_a.join("a.ttf");
        let font_b = root_b.join("b.ttf");
        fs::copy(&src_font, &font_a)?;
        fs::copy(&src_font, &font_b)?;

        update_or_rebuild_index(&root_a, &db_path, |_| {})?;

        let mut session = ManagedFontSession::new();
        let load = session.load_fonts(vec![font_a])?;
        assert_eq!(load.loaded.len(), 1);
        assert_eq!(session.loaded_count(), 1);

        let outcome = switch_font_root_with_cancel(
            &mut session,
            &root_b,
            &db_path,
            |_| {},
            &AtomicBool::new(false),
        )?;

        assert_eq!(outcome.unloaded_count, 1);
        assert!(outcome.unload_error.is_none());
        assert_eq!(session.loaded_count(), 0);
        assert_eq!(outcome.summary.indexed_files, 1);

        let index = FontIndex::open(&db_path)?;
        let matches = index.query_name(&family_name)?;
        assert!(!matches.is_empty());
        assert!(matches.iter().all(|m| m.relative_path == "b.ttf"));
        Ok(())
    }
}
