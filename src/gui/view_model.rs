use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use crate::service::{
    CheckWarning, CheckWarningKind, FailedFont, LoadSummary, ResolveReport, normalize_font_name,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResultFilter {
    #[default]
    All,
    Loaded,
    Missing,
    Warnings,
    Failed,
    SystemSkipped,
    Unused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Loaded,
    Missing,
    Warning,
    Failed,
    SystemSkipped,
    #[cfg(feature = "collation")]
    UnusedFile,
    Unused,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultRow {
    pub kind: RowKind,
    pub status: String,
    pub item: String,
    pub detail: String,
    pub location: String,
}

#[derive(Debug, Clone, Default)]
pub struct SubtitleLoadView {
    pub subtitle_count: usize,
    pub required_alias_count: usize,
    pub declared_but_unused_alias_count: usize,
    pub skipped_system_alias_count: usize,
    pub loaded_local_font_count: usize,
    pub failed_local_font_count: usize,
    pub missing_alias_count: usize,
    pub local_groups: Vec<LocalFontGroup>,
    pub failed_local_fonts: Vec<FailedLocalFont>,
    pub failed_subtitle_files: Vec<String>,
    pub check_warnings: Vec<CheckWarning>,
    pub declared_but_unused_aliases: Vec<String>,
    pub system_aliases: Vec<String>,
    pub missing_aliases: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct LocalFontGroup {
    pub font_path: PathBuf,
    pub loaded: bool,
    pub aliases: Vec<String>,
    pub requested_names: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct FailedLocalFont {
    pub font_path: PathBuf,
    pub error: String,
}

impl SubtitleLoadView {
    pub fn from_resolve_report(
        subtitle_count: usize,
        required_alias_count: usize,
        declared_but_unused_aliases: Vec<String>,
        system_aliases: Vec<String>,
        report: ResolveReport,
        load_summary: &LoadSummary,
    ) -> Self {
        let loaded_paths = path_set(load_summary.loaded.iter().map(|font| &font.path));
        let mut groups = BTreeMap::<PathBuf, LocalFontGroup>::new();

        for resolved in report.matched {
            for font_match in resolved.matches {
                let font_path = font_match.canonical_path.clone();
                let group = groups
                    .entry(font_path.clone())
                    .or_insert_with(|| LocalFontGroup {
                        loaded: loaded_paths.contains(&font_path),
                        font_path: font_path.clone(),
                        aliases: Vec::new(),
                        requested_names: Vec::new(),
                    });

                push_unique_alias(&mut group.aliases, font_match.matched_name);
                push_unique_alias(&mut group.requested_names, font_match.requested_name);
            }
        }

        let mut local_groups = groups.into_values().collect::<Vec<_>>();
        local_groups.retain(|group| group.loaded);

        let loaded_local_font_count = local_groups.iter().filter(|group| group.loaded).count();
        let failed_local_fonts = load_summary
            .failed
            .iter()
            .map(|failure| FailedLocalFont {
                font_path: failure.path.clone(),
                error: failure.error.clone(),
            })
            .collect::<Vec<_>>();
        let failed_local_font_count = failed_local_fonts.len();
        let missing_aliases = report.missing;
        let missing_alias_count = missing_aliases.len();
        let declared_but_unused_alias_count = declared_but_unused_aliases.len();
        let skipped_system_alias_count = system_aliases.len();

        Self {
            subtitle_count,
            required_alias_count,
            declared_but_unused_alias_count,
            skipped_system_alias_count,
            loaded_local_font_count,
            failed_local_font_count,
            missing_alias_count,
            local_groups,
            failed_local_fonts,
            failed_subtitle_files: Vec::new(),
            check_warnings: Vec::new(),
            declared_but_unused_aliases,
            system_aliases,
            missing_aliases,
        }
    }

    pub fn from_direct_font_load(
        loaded_groups: Vec<(PathBuf, Vec<String>)>,
        failed_fonts: Vec<FailedFont>,
    ) -> Self {
        let local_groups = loaded_groups
            .into_iter()
            .map(|(font_path, aliases)| LocalFontGroup {
                font_path,
                loaded: true,
                aliases,
                requested_names: Vec::new(),
            })
            .collect::<Vec<_>>();
        let failed_local_fonts = failed_fonts
            .into_iter()
            .map(|failure| FailedLocalFont {
                font_path: failure.path,
                error: failure.error,
            })
            .collect::<Vec<_>>();

        Self {
            loaded_local_font_count: local_groups.len(),
            failed_local_font_count: failed_local_fonts.len(),
            local_groups,
            failed_local_fonts,
            ..Self::default()
        }
    }

    pub fn warning_count(&self) -> usize {
        self.check_warnings.len()
    }

    pub fn render_text(&self) -> String {
        let mut output = String::new();

        push_line(
            &mut output,
            format!("Loaded local fonts: {}", self.loaded_local_font_count),
        );
        if self.failed_local_font_count > 0 {
            push_line(
                &mut output,
                format!("Failed local fonts: {}", self.failed_local_font_count),
            );
        }
        if !self.failed_subtitle_files.is_empty() {
            push_line(
                &mut output,
                format!(
                    "Failed subtitle files: {}",
                    self.failed_subtitle_files.len()
                ),
            );
        }
        if !self.check_warnings.is_empty() {
            push_line(
                &mut output,
                format!("Warnings: {}", self.check_warnings.len()),
            );
        }
        push_line(
            &mut output,
            format!("Skipped system fonts: {}", self.skipped_system_alias_count),
        );
        push_line(
            &mut output,
            format!("Missing fonts: {}", self.missing_alias_count),
        );
        push_line(
            &mut output,
            format!("Subtitle files: {}", self.subtitle_count),
        );
        push_line(
            &mut output,
            format!("Required fonts: {}", self.required_alias_count),
        );
        push_line(
            &mut output,
            format!(
                "Declared but unused: {}",
                self.declared_but_unused_alias_count
            ),
        );
        output.push('\n');

        push_line(&mut output, "[LOCAL LOADED]".to_owned());
        for group in &self.local_groups {
            push_line(
                &mut output,
                format!("- {}", font_file_label(&group.font_path)),
            );

            for alias in &group.aliases {
                push_line(&mut output, format!("  {alias}"));
            }
        }
        output.push('\n');

        if !self.failed_local_fonts.is_empty() {
            push_line(&mut output, "[LOCAL LOAD FAILED]".to_owned());
            for failure in &self.failed_local_fonts {
                push_line(
                    &mut output,
                    format!("- {}", font_file_label(&failure.font_path)),
                );

                for line in failure.error.lines() {
                    push_line(&mut output, format!("  {line}"));
                }
            }
            output.push('\n');
        }

        if !self.failed_subtitle_files.is_empty() {
            push_line(&mut output, "[SUBTITLE FILES FAILED]".to_owned());
            for failure in &self.failed_subtitle_files {
                push_line(&mut output, format!("- {failure}"));
            }
            output.push('\n');
        }

        if !self.check_warnings.is_empty() {
            push_line(&mut output, "[WARNINGS]".to_owned());
            for warn in &self.check_warnings {
                if warn.location == "—" || warn.location.is_empty() {
                    push_line(
                        &mut output,
                        format!("- [{}] {}: {}", warn.status, warn.item, warn.detail),
                    );
                } else {
                    push_line(
                        &mut output,
                        format!(
                            "- [{}] {}: {} ({})",
                            warn.status, warn.item, warn.detail, warn.location
                        ),
                    );
                }
            }
            output.push('\n');
        }

        push_line(&mut output, "[SYSTEM SKIPPED]".to_owned());
        for alias in &self.system_aliases {
            push_line(&mut output, format!("- {alias}"));
        }
        output.push('\n');

        push_line(&mut output, "[MISSING]".to_owned());
        for alias in &self.missing_aliases {
            push_line(&mut output, format!("- {alias}"));
        }
        output.push('\n');

        push_line(&mut output, "[DECLARED BUT UNUSED]".to_owned());
        for alias in &self.declared_but_unused_aliases {
            push_line(&mut output, format!("- {alias}"));
        }

        output
    }

    pub fn failed_total_count(&self) -> usize {
        self.failed_local_font_count + self.failed_subtitle_files.len()
    }

    pub fn total_row_count(&self) -> usize {
        self.loaded_local_font_count
            + self.missing_alias_count
            + self.warning_count()
            + self.failed_total_count()
            + self.skipped_system_alias_count
            + self.declared_but_unused_alias_count
    }

    pub fn count_for_filter(&self, filter: ResultFilter) -> usize {
        match filter {
            ResultFilter::All => self.total_row_count(),
            ResultFilter::Loaded => self.loaded_local_font_count,
            ResultFilter::Missing => self.missing_alias_count,
            ResultFilter::Warnings => self.warning_count(),
            ResultFilter::Failed => self.failed_total_count(),
            ResultFilter::SystemSkipped => self.skipped_system_alias_count,
            ResultFilter::Unused => self.declared_but_unused_alias_count,
        }
    }

    pub fn rows(&self, filter: ResultFilter) -> Vec<ResultRow> {
        let mut rows = Vec::new();
        let grouped = (filter == ResultFilter::All).then(|| self.group_warnings_by_parent());

        if matches!(filter, ResultFilter::All | ResultFilter::Failed) {
            for failure in &self.failed_local_fonts {
                rows.push(ResultRow {
                    kind: RowKind::Failed,
                    status: "Load Failed".to_owned(),
                    item: font_file_label(&failure.font_path),
                    detail: collapse_single_line(&failure.error),
                    location: display_path(&failure.font_path),
                });
            }

            for failure in &self.failed_subtitle_files {
                let (item, detail, location) = match failure.split_once(": ") {
                    Some((path_part, err_part)) => (
                        font_file_label(Path::new(path_part)),
                        collapse_single_line(err_part),
                        path_part.to_owned(),
                    ),
                    None => (
                        "Subtitle File".to_owned(),
                        collapse_single_line(failure),
                        "—".to_owned(),
                    ),
                };
                rows.push(ResultRow {
                    kind: RowKind::Failed,
                    status: "Subtitle Error".to_owned(),
                    item,
                    detail,
                    location,
                });
            }
        }

        if matches!(filter, ResultFilter::All | ResultFilter::Missing) {
            for (idx, alias) in self.missing_aliases.iter().enumerate() {
                rows.push(ResultRow {
                    kind: RowKind::Missing,
                    status: "Missing".to_owned(),
                    item: alias.clone(),
                    detail: "Not found in indexed font library".to_owned(),
                    location: "—".to_owned(),
                });
                if let Some(groups) = &grouped {
                    for warn in &groups.missing[idx] {
                        rows.push(child_warning_row(warn));
                    }
                }
            }
        }

        if filter == ResultFilter::Warnings {
            for warn in &self.check_warnings {
                rows.push(standalone_warning_row(warn));
            }
        } else if let Some(groups) = &grouped {
            for warn in &groups.standalone {
                rows.push(standalone_warning_row(warn));
            }
        }

        if matches!(filter, ResultFilter::All | ResultFilter::Loaded) {
            for (idx, group) in self.local_groups.iter().enumerate() {
                rows.push(ResultRow {
                    kind: RowKind::Loaded,
                    status: "Loaded".to_owned(),
                    item: group.aliases.join(", "),
                    detail: font_file_label(&group.font_path),
                    location: display_path(&group.font_path),
                });
                if let Some(groups) = &grouped {
                    for warn in &groups.loaded[idx] {
                        rows.push(child_warning_row(warn));
                    }
                }
            }
        }

        if matches!(filter, ResultFilter::All | ResultFilter::SystemSkipped) {
            for (idx, alias) in self.system_aliases.iter().enumerate() {
                rows.push(ResultRow {
                    kind: RowKind::SystemSkipped,
                    status: "System".to_owned(),
                    item: alias.clone(),
                    detail: "Already installed in Windows".to_owned(),
                    location: "Windows Fonts".to_owned(),
                });
                if let Some(groups) = &grouped {
                    for warn in &groups.system[idx] {
                        rows.push(child_warning_row(warn));
                    }
                }
            }
        }

        if matches!(filter, ResultFilter::All | ResultFilter::Unused) {
            for alias in &self.declared_but_unused_aliases {
                rows.push(ResultRow {
                    kind: RowKind::Unused,
                    status: "Unused".to_owned(),
                    item: alias.clone(),
                    detail: "Declared in style, never used in dialogue".to_owned(),
                    location: "—".to_owned(),
                });
            }
        }

        rows
    }

    fn group_warnings_by_parent(&self) -> GroupedWarnings<'_> {
        let mut grouped = GroupedWarnings {
            loaded: vec![Vec::new(); self.local_groups.len()],
            system: vec![Vec::new(); self.system_aliases.len()],
            missing: vec![Vec::new(); self.missing_aliases.len()],
            standalone: Vec::new(),
        };

        let loaded_keys: Vec<BTreeSet<String>> = self
            .local_groups
            .iter()
            .map(|group| {
                group
                    .aliases
                    .iter()
                    .chain(group.requested_names.iter())
                    .map(|name| normalize_font_name(name))
                    .filter(|name| !name.is_empty())
                    .collect()
            })
            .collect();
        let system_keys: Vec<String> = self
            .system_aliases
            .iter()
            .map(|name| normalize_font_name(name))
            .collect();
        let missing_keys: Vec<String> = self
            .missing_aliases
            .iter()
            .map(|name| normalize_font_name(name))
            .collect();

        for warn in &self.check_warnings {
            if !is_font_scoped_warning(warn.kind) {
                grouped.standalone.push(warn);
                continue;
            }

            let item_norm = normalize_font_name(&warn.item);
            if !item_norm.is_empty()
                && let Some(idx) = loaded_keys
                    .iter()
                    .position(|keys| keys.contains(&item_norm))
            {
                grouped.loaded[idx].push(warn);
            } else if !item_norm.is_empty()
                && let Some(idx) = system_keys.iter().position(|key| key == &item_norm)
            {
                grouped.system[idx].push(warn);
            } else if !item_norm.is_empty()
                && let Some(idx) = missing_keys.iter().position(|key| key == &item_norm)
            {
                grouped.missing[idx].push(warn);
            } else {
                grouped.standalone.push(warn);
            }
        }

        grouped
    }
}

struct GroupedWarnings<'a> {
    loaded: Vec<Vec<&'a CheckWarning>>,
    system: Vec<Vec<&'a CheckWarning>>,
    missing: Vec<Vec<&'a CheckWarning>>,
    standalone: Vec<&'a CheckWarning>,
}

fn is_font_scoped_warning(kind: CheckWarningKind) -> bool {
    matches!(
        kind,
        CheckWarningKind::MissingGlyphs
            | CheckWarningKind::NoCharacterInfo
            | CheckWarningKind::DuplicateFont
            | CheckWarningKind::FontSuffix
            | CheckWarningKind::FontCompatibility
    )
}

fn standalone_warning_row(warn: &CheckWarning) -> ResultRow {
    ResultRow {
        kind: RowKind::Warning,
        status: warn.status.clone(),
        item: warn.item.clone(),
        detail: collapse_single_line(&warn.detail),
        location: warn.location.clone(),
    }
}

fn child_warning_row(warn: &CheckWarning) -> ResultRow {
    ResultRow {
        kind: RowKind::Warning,
        status: format!("  └ {}", warn.status),
        item: String::new(),
        detail: collapse_single_line(&warn.detail),
        location: warn.location.clone(),
    }
}

pub fn overview_rows(
    font_root: &Path,
    index_summary: &str,
    notice: Option<(RowKind, &str)>,
) -> Vec<ResultRow> {
    let mut rows = Vec::new();

    if let Some((kind, message)) = notice {
        let status = match kind {
            RowKind::Failed => "Error",
            RowKind::Warning => "Warning",
            _ => "Notice",
        };
        rows.push(ResultRow {
            kind,
            status: status.to_owned(),
            item: "Session".to_owned(),
            detail: collapse_single_line(message),
            location: "—".to_owned(),
        });
    }

    rows.push(ResultRow {
        kind: RowKind::Info,
        status: "Library".to_owned(),
        item: "Font Directory".to_owned(),
        detail: collapse_single_line(index_summary),
        location: display_path(font_root),
    });
    rows.push(ResultRow {
        kind: RowKind::Info,
        status: "Tip".to_owned(),
        item: "Drag & Drop Subtitles or Fonts".to_owned(),
        detail: "Drop .ass/.ssa/archives to resolve, or drop .ttf/.otf/.ttc/.otc or *[Fonts] archive to load directly".to_owned(),
        location: "Auto-detects input type".to_owned(),
    });
    rows.push(ResultRow {
        kind: RowKind::Info,
        status: "Tip".to_owned(),
        item: "Quick Copy".to_owned(),
        detail: "Double-click any row to copy its font/item name to the clipboard".to_owned(),
        location: "Double-click shortcut".to_owned(),
    });

    rows
}

pub(super) fn display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    }
}

pub(super) fn collapse_single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn path_set<'a>(paths: impl Iterator<Item = &'a PathBuf>) -> BTreeSet<PathBuf> {
    paths.cloned().collect()
}

fn push_unique_alias(aliases: &mut Vec<String>, alias: String) {
    if !aliases.iter().any(|existing| existing == &alias) {
        aliases.push(alias);
    }
}

fn font_file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn push_line(output: &mut String, line: String) {
    output.push_str(&line);
    output.push('\n');
}

#[cfg(test)]
mod tests {
    use super::SubtitleLoadView;
    use crate::service::{
        CheckWarning, CheckWarningKind, FailedFont, FontMatch, LoadSummary, LoadedFont,
        ResolveReport, ResolvedFont,
    };
    use std::path::{Path, PathBuf};

    #[test]
    fn render_text_uses_compact_sections_and_deduplicated_aliases() {
        let loaded_path = PathBuf::from("Fonts").join("Alpha.ttf");
        let failed_path = PathBuf::from("Fonts").join("Beta.ttf");
        let report = ResolveReport {
            matched: vec![
                ResolvedFont {
                    requested_name: "Alpha Family".to_owned(),
                    matches: vec![
                        font_match(&loaded_path, "Alpha Family", "family_name"),
                        font_match(&loaded_path, "Alpha Family", "full_name"),
                        font_match(&loaded_path, "AlphaPS", "postscript_name"),
                    ],
                },
                ResolvedFont {
                    requested_name: "Beta Family".to_owned(),
                    matches: vec![font_match(&failed_path, "Beta Family", "family_name")],
                },
            ],
            missing: vec!["Missing Serif".to_owned()],
            unique_font_paths: vec![loaded_path.clone(), failed_path.clone()],
            ..Default::default()
        };
        let load_summary = LoadSummary {
            loaded: vec![LoadedFont { path: loaded_path }],
            failed: Vec::new(),
            ..Default::default()
        };

        let view = SubtitleLoadView::from_resolve_report(
            13,
            4,
            vec!["Unused Display".to_owned()],
            vec!["System Sans".to_owned()],
            report,
            &load_summary,
        );

        assert_eq!(
            view.render_text(),
            concat!(
                "Loaded local fonts: 1\n",
                "Skipped system fonts: 1\n",
                "Missing fonts: 1\n",
                "Subtitle files: 13\n",
                "Required fonts: 4\n",
                "Declared but unused: 1\n",
                "\n",
                "[LOCAL LOADED]\n",
                "- Alpha.ttf\n",
                "  Alpha Family\n",
                "  AlphaPS\n",
                "\n",
                "[SYSTEM SKIPPED]\n",
                "- System Sans\n",
                "\n",
                "[MISSING]\n",
                "- Missing Serif\n",
                "\n",
                "[DECLARED BUT UNUSED]\n",
                "- Unused Display\n",
            )
        );
    }

    #[test]
    fn render_text_includes_failed_load_section_when_needed() {
        let loaded_path = PathBuf::from("Fonts").join("Alpha.ttf");
        let failed_path = PathBuf::from("Fonts").join("Beta.ttf");
        let report = ResolveReport {
            matched: vec![
                ResolvedFont {
                    requested_name: "Alpha Family".to_owned(),
                    matches: vec![font_match(&loaded_path, "Alpha Family", "family_name")],
                },
                ResolvedFont {
                    requested_name: "Beta Family".to_owned(),
                    matches: vec![font_match(&failed_path, "Beta Family", "family_name")],
                },
            ],
            missing: Vec::new(),
            unique_font_paths: vec![loaded_path.clone(), failed_path.clone()],
            ..Default::default()
        };
        let load_summary = LoadSummary {
            loaded: vec![LoadedFont { path: loaded_path }],
            failed: vec![FailedFont {
                path: failed_path,
                error: "failed to add font resource".to_owned(),
            }],
            ..Default::default()
        };

        let rendered = SubtitleLoadView::from_resolve_report(
            1,
            2,
            Vec::new(),
            Vec::new(),
            report,
            &load_summary,
        )
        .render_text();

        assert!(rendered.contains("Failed local fonts: 1\n"));
        assert!(rendered.contains("[LOCAL LOAD FAILED]\n"));
        assert!(rendered.contains("- Beta.ttf\n"));
        assert!(rendered.contains("  failed to add font resource\n"));
    }

    #[test]
    fn render_text_lists_failed_subtitle_files_and_warnings() {
        let view = SubtitleLoadView {
            failed_subtitle_files: vec!["bad.ass: failed to read bad.ass".to_owned()],
            check_warnings: vec![CheckWarning {
                kind: CheckWarningKind::UndefinedStyle,
                status: "Undefined Style".to_owned(),
                item: "OP".to_owned(),
                detail: "Style 'OP' is not defined".to_owned(),
                location: "ep01.ass#12".to_owned(),
            }],
            ..Default::default()
        };

        let rendered = view.render_text();

        assert!(rendered.contains("Failed subtitle files: 1\n"));
        assert!(rendered.contains("Warnings: 1\n"));
        assert!(rendered.contains("[SUBTITLE FILES FAILED]\n- bad.ass: failed to read bad.ass\n"));
        assert!(rendered.contains(
            "[WARNINGS]\n- [Undefined Style] OP: Style 'OP' is not defined (ep01.ass#12)\n"
        ));
    }

    #[test]
    fn rows_order_problems_before_loaded_and_filter_accurately() {
        let loaded_path = PathBuf::from("Fonts").join("Alpha.ttf");
        let failed_path = PathBuf::from("Fonts").join("Beta.ttf");
        let report = ResolveReport {
            matched: vec![
                ResolvedFont {
                    requested_name: "Alpha Family".to_owned(),
                    matches: vec![font_match(&loaded_path, "Alpha Family", "family_name")],
                },
                ResolvedFont {
                    requested_name: "Beta Family".to_owned(),
                    matches: vec![font_match(&failed_path, "Beta Family", "family_name")],
                },
            ],
            missing: vec!["Missing Sans".to_owned()],
            unique_font_paths: vec![loaded_path.clone(), failed_path.clone()],
            ..Default::default()
        };
        let load_summary = LoadSummary {
            loaded: vec![LoadedFont { path: loaded_path }],
            failed: vec![FailedFont {
                path: failed_path,
                error: "line 1\nline 2".to_owned(),
            }],
            ..Default::default()
        };

        let mut view = SubtitleLoadView::from_resolve_report(
            2,
            4,
            vec!["Unused Font".to_owned()],
            vec!["System Font".to_owned()],
            report,
            &load_summary,
        );
        view.failed_subtitle_files
            .push("dir/bad.ass: invalid header".to_owned());
        view.check_warnings.push(CheckWarning {
            kind: CheckWarningKind::MissingGlyphs,
            status: "Missing Chars".to_owned(),
            item: "Alpha Family".to_owned(),
            detail: "Lack of 1 character(s): 「♪」".to_owned(),
            location: "Fonts/Alpha.ttf".to_owned(),
        });
        view.check_warnings.push(CheckWarning {
            kind: CheckWarningKind::UndefinedStyle,
            status: "Undefined Style".to_owned(),
            item: "GhostStyle".to_owned(),
            detail: "Style not declared".to_owned(),
            location: "ep01.ass (#10)".to_owned(),
        });

        let all_rows = view.rows(super::ResultFilter::All);
        assert_eq!(all_rows.len(), 8);
        assert_eq!(all_rows[0].status, "Load Failed");
        assert_eq!(all_rows[0].detail, "line 1 line 2");
        assert_eq!(all_rows[1].status, "Subtitle Error");
        assert_eq!(all_rows[1].item, "bad.ass");
        assert_eq!(all_rows[2].status, "Missing");
        assert_eq!(all_rows[3].status, "Undefined Style");
        assert_eq!(all_rows[3].item, "GhostStyle");
        assert_eq!(all_rows[4].status, "Loaded");
        assert_eq!(all_rows[4].item, "Alpha Family");
        assert_eq!(all_rows[5].status, "  └ Missing Chars");
        assert_eq!(all_rows[5].item, "");
        assert_eq!(all_rows[6].status, "System");
        assert_eq!(all_rows[7].status, "Unused");

        assert_eq!(view.count_for_filter(super::ResultFilter::All), 8);
        assert_eq!(view.count_for_filter(super::ResultFilter::Failed), 2);
        assert_eq!(view.count_for_filter(super::ResultFilter::Missing), 1);
        assert_eq!(view.count_for_filter(super::ResultFilter::Warnings), 2);
        assert_eq!(view.count_for_filter(super::ResultFilter::Loaded), 1);
        assert_eq!(view.count_for_filter(super::ResultFilter::SystemSkipped), 1);
        assert_eq!(view.count_for_filter(super::ResultFilter::Unused), 1);

        // Warnings filter tab keeps full Font / Item names flat.
        let warning_rows = view.rows(super::ResultFilter::Warnings);
        assert_eq!(warning_rows.len(), 2);
        assert_eq!(warning_rows[0].status, "Missing Chars");
        assert_eq!(warning_rows[0].item, "Alpha Family");
        assert_eq!(warning_rows[1].status, "Undefined Style");
        assert_eq!(warning_rows[1].item, "GhostStyle");
    }

    #[test]
    fn overview_rows_include_notice_and_tips() {
        let rows = super::overview_rows(
            Path::new("D:\\Fonts"),
            "Index ready: 10 file(s)",
            Some((super::RowKind::Info, "Unloaded 3 font(s)")),
        );

        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].status, "Notice");
        assert_eq!(rows[0].detail, "Unloaded 3 font(s)");
        assert_eq!(rows[1].status, "Library");
        assert_eq!(rows[1].location, "D:\\Fonts");
    }

    #[test]
    fn display_path_strips_windows_verbatim_prefixes() {
        assert_eq!(
            super::display_path(Path::new(r"\\?\E:\Cache\FontLibTest")),
            r"E:\Cache\FontLibTest"
        );
        assert_eq!(
            super::display_path(Path::new(r"\\?\UNC\172.16.5.5\gamma\Temp\FontLibTest")),
            r"\\172.16.5.5\gamma\Temp\FontLibTest"
        );
        assert_eq!(
            super::display_path(Path::new(r"E:\Cache\FontLibTest")),
            r"E:\Cache\FontLibTest"
        );
    }

    fn font_match(path: &Path, matched_name: &str, _name_kind: &str) -> FontMatch {
        FontMatch {
            requested_name: matched_name.to_owned(),
            matched_name: matched_name.to_owned(),
            font_path: path.to_path_buf(),
            relative_path: path.display().to_string(),
            name_id: 0,
            canonical_path: path.to_path_buf(),
            face_index: 0,
            weight_class: None,
            width_class: 5,
            is_bold: false,
            is_italic: false,
            num_glyphs: 0,
            font_revision: 0,
            modified_at: 0,
        }
    }
}
