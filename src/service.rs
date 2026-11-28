use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::{
    discover,
    font::{
        index::{
            FontIndex, FontIndexInspection, IndexProgress, ResolveReport, ScanSummary,
            canonicalize_font_root, inspect_existing_index, normalize_font_name,
        },
        system as system_fonts,
    },
    font_loader::{FontSession, LoadSummary},
    subtitle::{self, SubtitleFileError},
};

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
    let font_root = canonicalize_font_root(font_root)?;

    if let FontIndexInspection::OutdatedSchema { schema_version } =
        inspect_index_status(&font_root, db_path)?
    {
        return Ok(FontIndexInspection::OutdatedSchema { schema_version });
    }

    let mut index = FontIndex::open(db_path)?;
    index
        .update_bound_root_with_progress(&font_root, on_progress)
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
    let mut index = FontIndex::open(db_path)?;
    let font_root = canonicalize_font_root(font_root)?;

    match index.active_font_root()? {
        Some(active_root) if discover::paths_equal(&active_root, &font_root) => {
            index.update_bound_root_with_progress(&font_root, on_progress)
        }
        _ => index.rebuild_root_with_progress(&font_root, on_progress),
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

pub fn resolve_and_load_subtitles(
    inputs: &[PathBuf],
    font_root: &Path,
    db_path: &Path,
    avoid_system_fonts: bool,
    session: &mut FontSession,
) -> Result<SubtitleLoadOutcome> {
    ensure_index_ready(font_root, db_path)?;

    let prepared =
        discover::prepare_subtitle_inputs(inputs).context("failed to prepare subtitle inputs")?;
    let subtitles = &prepared.paths;
    if subtitles.is_empty() {
        bail!("no supported subtitle files (.ass, .ssa) were found");
    }

    let font_report = subtitle::analyze_subtitle_font_report(subtitles)?;
    let required_alias_count = font_report.required_fonts.len();
    let declared_but_unused_aliases = font_report
        .declared_but_unused_fonts
        .iter()
        .cloned()
        .collect();
    let mut system_aliases = Vec::new();
    let mut local_aliases = Vec::new();

    if avoid_system_fonts {
        let system_font_aliases = system_fonts::cached_system_font_aliases();
        for alias in &font_report.required_fonts {
            if system_font_aliases.contains(&normalize_font_name(alias)) {
                system_aliases.push(alias.clone());
            } else {
                local_aliases.push(alias.clone());
            }
        }
    } else {
        local_aliases.extend(font_report.required_fonts.iter().cloned());
    }

    let index = FontIndex::open(db_path)?;
    let resolve_report = index.resolve_required_fonts(&local_aliases)?;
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
    })
}
