use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::Result;

use crate::{
    font::glyphs::{FaceGlyphCheck, GlyphCoverageChecker},
    index::{IndexCancelledError, IndexQuerySession, SystemFontLibrary},
    model::{FontSpecRequest, normalize_font_name},
    subtitle::{
        self, RealStyleLookup, SubtitleWarning, SubtitleWarningKind, check_hardcoded_style_suffix,
    },
};

use super::{CheckWarning, CheckWarningKind};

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

pub(super) fn collect_subtitle_diagnostics(
    report: &subtitle::SubtitleFontReport,
    query: &IndexQuerySession,
    system_lib: Option<&SystemFontLibrary>,
    out: &mut Vec<CheckWarning>,
) {
    let lookup = CombinedStyleLookup { query, system_lib };
    collect_subtitle_diagnostics_with_lookup(report, &lookup, out);
}

pub(super) fn collect_subtitle_diagnostics_with_lookup(
    report: &subtitle::SubtitleFontReport,
    lookup: &dyn RealStyleLookup,
    out: &mut Vec<CheckWarning>,
) {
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

        // Dynamic hardcoded style-suffix check against available font collection
        for ctx in &usage.used_contexts {
            if let Some((suffix, base, tag_hint)) =
                check_hardcoded_style_suffix(&ctx.font_name, Some(lookup))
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
        SubtitleWarningKind::MissingSection => CheckWarningKind::MissingSection,
        SubtitleWarningKind::ExtraSection => CheckWarningKind::ExtraSection,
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

pub(super) struct GlyphCheckTarget {
    pub spec: FontSpecRequest,
    pub font_path: PathBuf,
    pub face_index: u32,
    pub display_name: String,
}

struct MissingGlyphAggregate {
    font_path: PathBuf,
    chars: BTreeSet<char>,
    file_lines: BTreeMap<PathBuf, BTreeSet<usize>>,
}

pub(super) fn verify_glyph_coverage_with_cancel(
    report: &subtitle::SubtitleFontReport,
    targets: &[GlyphCheckTarget],
    cancel: &AtomicBool,
    out: &mut Vec<CheckWarning>,
) -> Result<()> {
    let mut checker = GlyphCoverageChecker::new();
    verify_glyph_coverage_with_checker_and_cancel(report, targets, &mut checker, cancel, out)
}

pub(super) fn verify_glyph_coverage_with_checker_and_cancel(
    report: &subtitle::SubtitleFontReport,
    targets: &[GlyphCheckTarget],
    checker: &mut GlyphCoverageChecker,
    cancel: &AtomicBool,
    out: &mut Vec<CheckWarning>,
) -> Result<()> {
    let mut missing_by_font: BTreeMap<String, MissingGlyphAggregate> = BTreeMap::new();
    let mut no_cmap_fonts = BTreeSet::<String>::new();
    let mut read_failed_fonts = HashSet::<(String, PathBuf)>::new();

    for target in targets {
        if cancel.load(Ordering::Relaxed) {
            return Err(IndexCancelledError.into());
        }
        let Some(char_locs) = report.spec_char_locations.get(&target.spec) else {
            continue;
        };
        if char_locs.is_empty() {
            continue;
        }

        match checker.check_chars(&target.font_path, target.face_index, char_locs.keys()) {
            FaceGlyphCheck::Supported { missing } if !missing.is_empty() => {
                let entry = missing_by_font
                    .entry(target.display_name.clone())
                    .or_insert_with(|| MissingGlyphAggregate {
                        font_path: target.font_path.clone(),
                        chars: BTreeSet::new(),
                        file_lines: BTreeMap::new(),
                    });
                for ch in missing {
                    entry.chars.insert(ch);
                    if let Some(per_file) = char_locs.get(&ch) {
                        for (sub_path, lines) in per_file {
                            entry
                                .file_lines
                                .entry(sub_path.clone())
                                .or_default()
                                .extend(lines.iter().copied());
                        }
                    }
                }
            }
            FaceGlyphCheck::Supported { .. } => {}
            FaceGlyphCheck::NoCharacterInfo => {
                if no_cmap_fonts.insert(target.display_name.to_lowercase()) {
                    out.push(CheckWarning {
                        kind: CheckWarningKind::NoCharacterInfo,
                        status: "No Char Map".to_owned(),
                        item: target.display_name.clone(),
                        detail: "Font face contains no usable Unicode character map (cmap)"
                            .to_owned(),
                        location: target.font_path.display().to_string(),
                    });
                }
            }
            FaceGlyphCheck::ReadFailed(error) => {
                if read_failed_fonts
                    .insert((target.display_name.to_lowercase(), target.font_path.clone()))
                {
                    out.push(CheckWarning {
                        kind: CheckWarningKind::InputOrIndex,
                        status: "Font Read Error".to_owned(),
                        item: target.display_name.clone(),
                        detail: format!("Failed to read font for glyph check: {error}"),
                        location: target.font_path.display().to_string(),
                    });
                }
            }
        }
    }

    for (font_name, aggregate) in missing_by_font {
        out.push(format_missing_glyph_warning(font_name, aggregate));
    }
    Ok(())
}

fn format_missing_glyph_warning(
    font_name: String,
    aggregate: MissingGlyphAggregate,
) -> CheckWarning {
    let chars_str: String = aggregate.chars.iter().collect();
    let char_count = aggregate.chars.len();

    let loc_summary = aggregate
        .file_lines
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
    let more_files = if aggregate.file_lines.len() > 3 {
        format!(" (+{} file(s))", aggregate.file_lines.len() - 3)
    } else {
        String::new()
    };

    CheckWarning {
        kind: CheckWarningKind::MissingGlyphs,
        status: "Missing Chars".to_owned(),
        item: font_name,
        detail: format!(
            "Lack of {char_count} character(s): 「{chars_str}」 — {loc_summary}{more_files}"
        ),
        location: aggregate.font_path.display().to_string(),
    }
}

fn format_sub_location(path: &Path, line: Option<usize>) -> String {
    match line {
        Some(l) => format!("{}#{l}", path.display()),
        None => path.display().to_string(),
    }
}

pub(super) fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}
