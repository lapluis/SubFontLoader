use std::path::{Path, PathBuf};

use crate::{
    font::index::{FontIndexInspection, IndexProgress, ScanSummary},
    session::FontSession,
};

use super::{
    commands,
    config::GuiConfig,
    view_model::{self, ResultFilter, ResultRow, RowKind, SubtitleLoadView, collapse_single_line},
};

#[derive(Debug)]
pub struct AppState {
    pub config: GuiConfig,
    pub config_path: PathBuf,
    pub font_root: PathBuf,
    pub db_path: PathBuf,
    pub index_status: IndexStatus,
    pub load_status: LoadStatus,
    pub font_session: Option<FontSession>,
    pub is_busy: bool,
    pub active_filter: ResultFilter,
    pub show_raw_text: bool,
    pub displayed_rows: Vec<ResultRow>,
    pub last_notice: Option<(RowKind, String)>,
    pub status_hint: Option<String>,
}

impl AppState {
    pub fn new(config: GuiConfig, config_path: PathBuf, exe_dir: &Path) -> Self {
        let font_root = config.resolved_font_root(exe_dir);
        let db_path = exe_dir.join(commands::INDEX_FILE_NAME);

        Self {
            config,
            config_path,
            font_root,
            db_path,
            index_status: IndexStatus::Unknown,
            load_status: LoadStatus::Idle,
            font_session: Some(FontSession::new()),
            is_busy: false,
            active_filter: ResultFilter::All,
            show_raw_text: false,
            displayed_rows: Vec::new(),
            last_notice: None,
            status_hint: None,
        }
    }

    pub fn loaded_font_count(&self) -> usize {
        self.font_session
            .as_ref()
            .map(FontSession::loaded_count)
            .unwrap_or_default()
    }

    pub fn has_active_load(&self) -> bool {
        matches!(&self.load_status, LoadStatus::Loaded(_)) || self.loaded_font_count() > 0
    }

    pub fn window_title(&self) -> String {
        if self.is_busy {
            format!("{} — Working...", commands::APP_TITLE)
        } else if self.loaded_font_count() > 0 {
            format!(
                "{} — {} Font(s) Active",
                commands::APP_TITLE,
                self.loaded_font_count()
            )
        } else {
            commands::APP_TITLE.to_owned()
        }
    }

    pub fn banner_text(&self) -> String {
        match &self.load_status {
            LoadStatus::AnalyzingSubtitles => {
                "Analyzing subtitle files, checking rules, and resolving required fonts..."
                    .to_owned()
            }
            LoadStatus::LoadingFonts => "Checking and loading font files...".to_owned(),
            LoadStatus::Loaded(view) => view.summary_banner(),
            LoadStatus::UnloadFailed(error) => {
                format!("Unload incomplete: {}", collapse_single_line(error))
            }
            LoadStatus::Failed(error) => {
                format!("Load failed: {}", collapse_single_line(error))
            }
            LoadStatus::Idle => {
                if matches!(
                    self.index_status,
                    IndexStatus::Building { .. }
                        | IndexStatus::Updating { .. }
                        | IndexStatus::Inspecting
                ) || !self.index_status.is_ready()
                {
                    self.index_status.status_text()
                } else if let Some((_, notice)) = &self.last_notice {
                    format!(
                        "{notice}  —  Drop .ass, .ssa, .zip, .7z, or .rar files here to load fonts."
                    )
                } else {
                    "Ready — Drag & drop .ass, .ssa, .zip, .7z, or .rar files anywhere in this window, or use Load Files / Load Folder.".to_owned()
                }
            }
        }
    }

    pub fn index_overview_label(&self) -> String {
        match &self.index_status {
            IndexStatus::Building { .. } => "Scanning font library...".to_owned(),
            IndexStatus::Updating { .. } => "Updating font index...".to_owned(),
            IndexStatus::Ready {
                scanned_files,
                indexed_files,
                failed_files,
                unavailable_files,
                ..
            } => {
                let mut label =
                    format!("{indexed_files} indexed / {scanned_files} discovered font file(s)");
                if *failed_files > 0 || *unavailable_files > 0 {
                    label.push_str(&format!(
                        " ({failed_files} parse warning(s), {unavailable_files} unavailable)"
                    ));
                }
                label
            }
            IndexStatus::Failed(error) => {
                format!("Index failed: {}", collapse_single_line(error))
            }
            _ => self.index_status.status_text(),
        }
    }

    pub fn compute_rows(&self) -> Vec<ResultRow> {
        match &self.load_status {
            LoadStatus::Loaded(view) => view.rows(self.active_filter),
            _ => view_model::overview_rows(
                &self.font_root,
                &self.index_overview_label(),
                self.last_notice
                    .as_ref()
                    .map(|(kind, text)| (*kind, text.as_str())),
            ),
        }
    }

    pub fn filter_button_label(&self, filter: ResultFilter, base_name: &str) -> String {
        match &self.load_status {
            LoadStatus::Loaded(view) => {
                let count = view.count_for_filter(filter);
                if self.active_filter == filter {
                    format!("● {base_name} ({count})")
                } else {
                    format!("{base_name} ({count})")
                }
            }
            _ => base_name.to_owned(),
        }
    }

    pub fn session_status_text(&self) -> String {
        let count = self.loaded_font_count();
        if count > 0 {
            format!("Session: {count} font(s) loaded")
        } else {
            "Session: idle".to_owned()
        }
    }
}

#[derive(Debug, Clone)]
pub enum IndexStatus {
    Unknown,
    Inspecting,
    DisabledByConfig,
    Missing,
    OutdatedSchema {
        schema_version: u32,
    },
    RootMismatch {
        indexed_root: PathBuf,
        configured_root: PathBuf,
    },
    Building {
        processed_files: usize,
        total_files: usize,
    },
    Ready {
        font_root: PathBuf,
        scanned_files: usize,
        indexed_files: usize,
        failed_files: usize,
        unavailable_files: usize,
    },
    Updating {
        processed_files: usize,
        total_files: usize,
    },
    Failed(String),
}

impl IndexStatus {
    pub fn building() -> Self {
        Self::Building {
            processed_files: 0,
            total_files: 0,
        }
    }

    pub fn updating() -> Self {
        Self::Updating {
            processed_files: 0,
            total_files: 0,
        }
    }

    pub fn with_progress(&self, progress: IndexProgress) -> Option<Self> {
        match self {
            Self::Building { .. } => Some(Self::Building {
                processed_files: progress.processed_files,
                total_files: progress.total_files,
            }),
            Self::Updating { .. } => Some(Self::Updating {
                processed_files: progress.processed_files,
                total_files: progress.total_files,
            }),
            _ => None,
        }
    }

    pub fn progress_bar_pos(&self) -> Option<(u32, u32)> {
        match self {
            Self::Building {
                processed_files,
                total_files,
            }
            | Self::Updating {
                processed_files,
                total_files,
            } if *total_files > 0 => Some((
                (*processed_files).min(u32::MAX as usize) as u32,
                (*total_files).min(u32::MAX as usize) as u32,
            )),
            _ => None,
        }
    }

    pub fn from_summary(summary: &ScanSummary) -> Self {
        Self::Ready {
            font_root: summary.root.clone(),
            scanned_files: summary.scanned_files,
            indexed_files: summary.indexed_files,
            failed_files: summary.failed_files,
            unavailable_files: summary.unavailable_files,
        }
    }

    pub fn from_inspection(inspection: FontIndexInspection) -> Self {
        match inspection {
            FontIndexInspection::Ready(summary) => Self::from_summary(&summary),
            FontIndexInspection::MissingMetadata => Self::Missing,
            FontIndexInspection::OutdatedSchema { schema_version } => {
                Self::OutdatedSchema { schema_version }
            }
            FontIndexInspection::RootMismatch {
                indexed_root,
                configured_root,
            } => Self::RootMismatch {
                indexed_root,
                configured_root,
            },
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }

    pub fn load_block_message(&self) -> String {
        match self {
            Self::RootMismatch {
                indexed_root,
                configured_root,
            } => format!(
                "Build the index for {} before loading subtitles. Current index is bound to {}.",
                configured_root.display(),
                indexed_root.display()
            ),
            Self::OutdatedSchema { schema_version } => format!(
                "Rebuild the outdated font index before loading subtitles. Current schema version: {schema_version}."
            ),
            Self::DisabledByConfig => "Build the font index before loading subtitles.".to_owned(),
            Self::Missing => "Build the font index before loading subtitles.".to_owned(),
            Self::Failed(error) => {
                format!("Fix the font index error before loading subtitles: {error}")
            }
            _ => "Build or update the font index first.".to_owned(),
        }
    }

    pub fn status_text(&self) -> String {
        match self {
            Self::Unknown => "Index status: unknown".to_owned(),
            Self::Inspecting => "Index status: checking".to_owned(),
            Self::DisabledByConfig => {
                "Index status: startup indexing disabled; build the index before loading subtitles"
                    .to_owned()
            }
            Self::Missing => {
                "Index status: missing or invalid; build the index before loading subtitles"
                    .to_owned()
            }
            Self::OutdatedSchema { schema_version } => format!(
                "Index status: schema version {schema_version} is outdated; rebuild the index before loading subtitles"
            ),
            Self::RootMismatch {
                indexed_root,
                configured_root,
            } => format!(
                "Index status: bound to {}; build the index for {} before loading subtitles",
                indexed_root.display(),
                configured_root.display()
            ),
            Self::Building {
                processed_files,
                total_files,
            } => {
                if *total_files > 0 {
                    format!("Index status: rebuilding ({processed_files}/{total_files})")
                } else {
                    "Index status: rebuilding".to_owned()
                }
            }
            Self::Ready {
                font_root,
                scanned_files,
                indexed_files,
                failed_files,
                ..
            } => {
                if *failed_files > 0 {
                    format!(
                        "Index ready: {} available, {} indexed ({} failed) under {}",
                        scanned_files,
                        indexed_files,
                        failed_files,
                        font_root.display()
                    )
                } else {
                    format!(
                        "Index ready: {} available file(s), {} indexed file(s) under {}",
                        scanned_files,
                        indexed_files,
                        font_root.display()
                    )
                }
            }
            Self::Updating {
                processed_files,
                total_files,
            } => {
                if *total_files > 0 {
                    format!("Index status: updating ({processed_files}/{total_files})")
                } else {
                    "Index status: updating".to_owned()
                }
            }
            Self::Failed(error) => format!("Index failed: {error}"),
        }
    }
}

#[derive(Debug, Clone)]
pub enum LoadStatus {
    Idle,
    AnalyzingSubtitles,
    LoadingFonts,
    Loaded(SubtitleLoadView),
    UnloadFailed(String),
    Failed(String),
}

impl LoadStatus {
    pub fn status_text(&self) -> String {
        match self {
            Self::Idle => "Load status: idle".to_owned(),
            Self::AnalyzingSubtitles => "Load status: analyzing subtitles".to_owned(),
            Self::LoadingFonts => "Load status: loading fonts".to_owned(),
            Self::Loaded(view) => {
                let mut parts = vec![format!("{} local", view.loaded_local_font_count)];
                if view.failed_local_font_count > 0 {
                    parts.push(format!("{} failed", view.failed_local_font_count));
                }
                if view.warning_count() > 0 {
                    parts.push(format!("{} warnings", view.warning_count()));
                }
                parts.push(format!(
                    "{} system skipped",
                    view.skipped_system_alias_count
                ));
                parts.push(format!("{} missing", view.missing_alias_count));
                parts.push(format!(
                    "{} declared unused",
                    view.declared_but_unused_alias_count
                ));
                format!("Load complete: {}", parts.join(", "))
            }
            Self::UnloadFailed(error) => format!("Unload failed: {error}"),
            Self::Failed(error) => format!("Load failed: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state() -> AppState {
        AppState::new(
            GuiConfig::default(),
            PathBuf::from("sub_font_loader.toml"),
            Path::new("D:\\App"),
        )
    }

    #[test]
    fn window_title_reflects_busy_and_idle_states() {
        let mut state = test_state();
        assert_eq!(state.window_title(), commands::APP_TITLE);

        state.is_busy = true;
        assert_eq!(state.window_title(), "Sub Font Loader — Working...");
    }

    #[test]
    fn index_overview_label_stays_stable_during_progress_ticks() {
        let mut state = test_state();
        state.index_status = IndexStatus::Building {
            processed_files: 1,
            total_files: 100,
        };
        let first = state.index_overview_label();

        state.index_status = IndexStatus::Building {
            processed_files: 50,
            total_files: 100,
        };
        let second = state.index_overview_label();

        assert_eq!(first, second);
        assert_eq!(first, "Scanning font library...");
    }

    #[test]
    fn filter_button_label_includes_active_marker_and_count_when_loaded() {
        let mut state = test_state();
        assert_eq!(
            state.filter_button_label(ResultFilter::Missing, "Missing"),
            "Missing"
        );

        let view = SubtitleLoadView {
            missing_aliases: vec!["A".to_owned(), "B".to_owned()],
            missing_alias_count: 2,
            ..Default::default()
        };
        state.load_status = LoadStatus::Loaded(view);
        state.active_filter = ResultFilter::Missing;

        assert_eq!(
            state.filter_button_label(ResultFilter::Missing, "Missing"),
            "● Missing (2)"
        );
        assert_eq!(
            state.filter_button_label(ResultFilter::All, "All"),
            "All (2)"
        );
    }
}
