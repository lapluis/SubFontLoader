use std::{collections::BTreeSet, path::Path};

use crate::service::{
    CheckWarning, CheckWarningKind, CollationOutcome, CollationUnusedFontFile,
    CollationUsedFontFile, FailedFont, normalize_font_name,
};

use super::super::view_model::{ResultRow, RowKind, collapse_single_line};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CollationFilter {
    #[default]
    All,
    Used,
    UnusedFiles,
    Missing,
    Warnings,
    Failed,
    UnusedStyles,
}

#[derive(Debug, Clone, Default)]
pub struct CollationView {
    pub subtitle_count: usize,
    pub scanned_font_count: usize,
    pub required_alias_count: usize,
    pub used_font_files: Vec<CollationUsedFontFile>,
    pub unused_font_files: Vec<CollationUnusedFontFile>,
    pub missing_aliases: Vec<String>,
    pub declared_but_unused_aliases: Vec<String>,
    pub failed_fonts: Vec<FailedFont>,
    pub failed_subtitle_files: Vec<String>,
    pub check_warnings: Vec<CheckWarning>,
}

impl CollationView {
    pub fn from_outcome(outcome: CollationOutcome) -> Self {
        let failed_subtitle_files = outcome
            .failed_subtitle_files
            .iter()
            .map(|failure| format!("{}: {}", failure.path.display(), failure.error))
            .collect();

        Self {
            subtitle_count: outcome.subtitle_count,
            scanned_font_count: outcome.scanned_font_count,
            required_alias_count: outcome.required_alias_count,
            used_font_files: outcome.used_font_files,
            unused_font_files: outcome.unused_font_files,
            missing_aliases: outcome.missing_aliases,
            declared_but_unused_aliases: outcome.declared_but_unused_aliases,
            failed_fonts: outcome.failed_fonts,
            failed_subtitle_files,
            check_warnings: outcome.check_warnings,
        }
    }

    pub fn failed_total_count(&self) -> usize {
        self.failed_fonts.len() + self.failed_subtitle_files.len()
    }

    pub fn total_row_count(&self) -> usize {
        self.used_font_files.len()
            + self.unused_font_files.len()
            + self.missing_aliases.len()
            + self.check_warnings.len()
            + self.failed_total_count()
            + self.declared_but_unused_aliases.len()
    }

    pub fn count_for_filter(&self, filter: CollationFilter) -> usize {
        match filter {
            CollationFilter::All => self.total_row_count(),
            CollationFilter::Used => self.used_font_files.len(),
            CollationFilter::UnusedFiles => self.unused_font_files.len(),
            CollationFilter::Missing => self.missing_aliases.len(),
            CollationFilter::Warnings => self.check_warnings.len(),
            CollationFilter::Failed => self.failed_total_count(),
            CollationFilter::UnusedStyles => self.declared_but_unused_aliases.len(),
        }
    }

    pub fn render_text(&self) -> String {
        let mut output = String::new();

        push_line(
            &mut output,
            format!("Subtitle files: {}", self.subtitle_count),
        );
        push_line(
            &mut output,
            format!("Scanned font files: {}", self.scanned_font_count),
        );
        push_line(
            &mut output,
            format!("Required fonts: {}", self.required_alias_count),
        );
        push_line(
            &mut output,
            format!("Used font files: {}", self.used_font_files.len()),
        );
        push_line(
            &mut output,
            format!("Unused font files: {}", self.unused_font_files.len()),
        );
        push_line(
            &mut output,
            format!("Missing fonts: {}", self.missing_aliases.len()),
        );
        if !self.failed_fonts.is_empty() {
            push_line(
                &mut output,
                format!("Failed font files: {}", self.failed_fonts.len()),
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
            format!(
                "Declared but unused styles: {}",
                self.declared_but_unused_aliases.len()
            ),
        );
        output.push('\n');

        push_line(&mut output, "[USED FONT FILES]".to_owned());
        for group in &self.used_font_files {
            push_line(&mut output, format!("- {}", group.display_path));
            for alias in &group.aliases {
                push_line(&mut output, format!("  {alias}"));
            }
        }
        output.push('\n');

        push_line(&mut output, "[UNUSED FONT FILES]".to_owned());
        for unused in &self.unused_font_files {
            push_line(&mut output, format!("- {}", unused.display_path));
            if !unused.aliases.is_empty() {
                push_line(&mut output, format!("  {}", unused.aliases.join(", ")));
            }
        }
        output.push('\n');

        push_line(&mut output, "[MISSING]".to_owned());
        for alias in &self.missing_aliases {
            push_line(&mut output, format!("- {alias}"));
        }
        output.push('\n');

        if !self.failed_fonts.is_empty() {
            push_line(&mut output, "[FAILED FONT FILES]".to_owned());
            for failure in &self.failed_fonts {
                push_line(&mut output, format!("- {}", failure.path.display()));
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

        push_line(&mut output, "[DECLARED BUT UNUSED]".to_owned());
        for alias in &self.declared_but_unused_aliases {
            push_line(&mut output, format!("- {alias}"));
        }

        output
    }

    pub fn rows(&self, filter: CollationFilter) -> Vec<ResultRow> {
        let mut rows = Vec::new();
        let grouped = (filter == CollationFilter::All).then(|| self.group_warnings_by_parent());

        if matches!(filter, CollationFilter::All | CollationFilter::Failed) {
            for failure in &self.failed_fonts {
                rows.push(ResultRow {
                    kind: RowKind::Failed,
                    status: "Font Error".to_owned(),
                    item: font_file_label(&failure.path),
                    detail: collapse_single_line(&failure.error),
                    location: failure.path.display().to_string(),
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

        if matches!(filter, CollationFilter::All | CollationFilter::Missing) {
            for (idx, alias) in self.missing_aliases.iter().enumerate() {
                rows.push(ResultRow {
                    kind: RowKind::Missing,
                    status: "Missing".to_owned(),
                    item: alias.clone(),
                    detail: "Not found in dropped font files".to_owned(),
                    location: "—".to_owned(),
                });
                if let Some(groups) = &grouped {
                    for warn in &groups.missing[idx] {
                        rows.push(child_warning_row(warn));
                    }
                }
            }
        }

        if filter == CollationFilter::Warnings {
            for warn in &self.check_warnings {
                rows.push(standalone_warning_row(warn));
            }
        } else if let Some(groups) = &grouped {
            for warn in &groups.standalone {
                rows.push(standalone_warning_row(warn));
            }
        }

        if matches!(filter, CollationFilter::All | CollationFilter::Used) {
            for (idx, group) in self.used_font_files.iter().enumerate() {
                rows.push(ResultRow {
                    kind: RowKind::Loaded,
                    status: "Used".to_owned(),
                    item: group.aliases.join(", "),
                    detail: font_file_label(Path::new(&group.display_path)),
                    location: group.display_path.clone(),
                });
                if let Some(groups) = &grouped {
                    for warn in &groups.used[idx] {
                        rows.push(child_warning_row(warn));
                    }
                }
            }
        }

        if matches!(filter, CollationFilter::All | CollationFilter::UnusedFiles) {
            for unused in &self.unused_font_files {
                rows.push(ResultRow {
                    kind: RowKind::UnusedFile,
                    status: "Unused File".to_owned(),
                    item: unused.aliases.join(", "),
                    detail: font_file_label(Path::new(&unused.display_path)),
                    location: unused.display_path.clone(),
                });
            }
        }

        if matches!(filter, CollationFilter::All | CollationFilter::UnusedStyles) {
            for alias in &self.declared_but_unused_aliases {
                rows.push(ResultRow {
                    kind: RowKind::Unused,
                    status: "Unused Style".to_owned(),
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
            used: vec![Vec::new(); self.used_font_files.len()],
            missing: vec![Vec::new(); self.missing_aliases.len()],
            standalone: Vec::new(),
        };

        let used_keys: Vec<BTreeSet<String>> = self
            .used_font_files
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
                && let Some(idx) = used_keys.iter().position(|keys| keys.contains(&item_norm))
            {
                grouped.used[idx].push(warn);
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
    used: Vec<Vec<&'a CheckWarning>>,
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

pub fn overview_rows(notice: Option<(RowKind, &str)>) -> Vec<ResultRow> {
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
            item: "Collation".to_owned(),
            detail: collapse_single_line(message),
            location: "—".to_owned(),
        });
    }

    rows.push(ResultRow {
        kind: RowKind::Info,
        status: "Tip".to_owned(),
        item: "Drag & Drop Subtitles + Fonts".to_owned(),
        detail:
            "Drop .ass/.ssa, .ttf/.otf/.ttc/.otc, folders, or archives together to check font usage"
                .to_owned(),
        location: "No font library or GDI loading".to_owned(),
    });
    rows.push(ResultRow {
        kind: RowKind::Info,
        status: "Tip".to_owned(),
        item: "Usage Report".to_owned(),
        detail: "Lists Used font files, Unused font files, Missing fonts, and subtitle diagnostics"
            .to_owned(),
        location: "Double-click any row to copy".to_owned(),
    });

    rows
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
    use std::path::PathBuf;

    use crate::service::{CollationUnusedFontFile, CollationUsedFontFile};

    use super::{CollationFilter, CollationView, RowKind};

    #[test]
    fn collation_view_renders_used_and_unused_font_files() {
        let view = CollationView {
            subtitle_count: 2,
            scanned_font_count: 2,
            required_alias_count: 2,
            used_font_files: vec![CollationUsedFontFile {
                path: PathBuf::from("Used.ttf"),
                display_path: "Fonts/Used.ttf".to_owned(),
                aliases: vec!["Alpha Sans".to_owned()],
                requested_names: vec!["Alpha Sans".to_owned()],
            }],
            unused_font_files: vec![CollationUnusedFontFile {
                path: PathBuf::from("Extra.ttf"),
                display_path: "Fonts/Extra.ttf".to_owned(),
                aliases: vec!["Beta Serif".to_owned()],
            }],
            missing_aliases: vec!["Missing Font".to_owned()],
            declared_but_unused_aliases: vec!["Unused Style Font".to_owned()],
            ..Default::default()
        };

        let text = view.render_text();
        assert!(text.contains("Used font files: 1\n"));
        assert!(text.contains("Unused font files: 1\n"));
        assert!(text.contains("[USED FONT FILES]\n- Fonts/Used.ttf\n  Alpha Sans\n"));
        assert!(text.contains("[UNUSED FONT FILES]\n- Fonts/Extra.ttf\n  Beta Serif\n"));
        assert!(text.contains("[MISSING]\n- Missing Font\n"));

        let unused_rows = view.rows(CollationFilter::UnusedFiles);
        assert_eq!(unused_rows.len(), 1);
        assert_eq!(unused_rows[0].kind, RowKind::UnusedFile);
        assert_eq!(unused_rows[0].status, "Unused File");
        assert_eq!(unused_rows[0].item, "Beta Serif");
        assert_eq!(unused_rows[0].location, "Fonts/Extra.ttf");
    }
}
