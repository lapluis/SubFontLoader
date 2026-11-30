use std::path::{Path, PathBuf};

use crate::service::{FontIndexInspection, IndexProgress, ManagedFontSession, ScanSummary};

use super::{
    commands,
    config::GuiConfig,
    view_model::{
        self, ResultFilter, ResultRow, RowKind, SubtitleLoadView, collapse_single_line,
        display_path,
    },
};

#[derive(Debug)]
pub struct AppState {
    pub config: GuiConfig,
    pub config_path: PathBuf,
    pub font_root: PathBuf,
    pub db_path: PathBuf,
    pub index_status: IndexStatus,
    pub load_status: LoadStatus,
    pub font_session: Option<ManagedFontSession>,
    pub is_busy: bool,
    pub active_filter: ResultFilter,
    pub show_raw_text: bool,
    pub displayed_rows: Vec<ResultRow>,
    pub last_notice: Option<(RowKind, String)>,
    pub status_hint: Option<String>,
    pub progress: Option<(u32, u32)>,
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
            font_session: Some(ManagedFontSession::new()),
            is_busy: false,
            active_filter: ResultFilter::All,
            show_raw_text: false,
            displayed_rows: Vec::new(),
            last_notice: None,
            status_hint: None,
            progress: None,
        }
    }

    pub fn set_progress(&mut self, current: usize, total: usize) {
        self.progress = (total > 0).then(|| {
            (
                current.min(u32::MAX as usize) as u32,
                total.min(u32::MAX as usize) as u32,
            )
        });
    }

    pub fn sync_idle_progress(&mut self) {
        let loaded = self.loaded_font_count();
        self.set_progress(loaded, loaded);
    }

    pub fn loaded_font_count(&self) -> usize {
        self.font_session
            .as_ref()
            .map(ManagedFontSession::loaded_count)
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

    pub fn load_status_bar_text(&self) -> String {
        if let Some(hint) = &self.status_hint {
            return hint.clone();
        }

        match &self.load_status {
            LoadStatus::Idle => {
                if let Some((_, notice)) = &self.last_notice {
                    notice.clone()
                } else if self.index_status.is_ready() {
                    "Ready — Drag & drop files here to load fonts".to_owned()
                } else {
                    "Load status: idle".to_owned()
                }
            }
            status => status.status_text(),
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

    pub fn from_summary(summary: &ScanSummary) -> Self {
        Self::Ready {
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
                display_path(configured_root),
                display_path(indexed_root)
            ),
            Self::OutdatedSchema { schema_version } => format!(
                "Rebuild the outdated font index before loading subtitles. Current schema version: {schema_version}."
            ),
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
                display_path(indexed_root),
                display_path(configured_root)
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
                scanned_files,
                indexed_files,
                failed_files,
                ..
            } => {
                if *failed_files > 0 {
                    format!(
                        "Index ready: {scanned_files} available, {indexed_files} indexed ({failed_files} failed)"
                    )
                } else {
                    format!(
                        "Index ready: {scanned_files} available file(s), {indexed_files} indexed file(s)"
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
            Self::AnalyzingSubtitles => "Analyzing subtitles...".to_owned(),
            Self::LoadingFonts => "Loading fonts...".to_owned(),
            Self::Loaded(view) => {
                if view.subtitle_count == 0 && view.required_alias_count == 0 {
                    "Direct font load".to_owned()
                } else {
                    format!(
                        "Loaded {} subtitle(s), {} required font(s)",
                        view.subtitle_count, view.required_alias_count
                    )
                }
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
            PathBuf::from("SubFontLoader.toml"),
            Path::new("D:\\App"),
        )
    }

    #[test]
    fn window_title_reflects_busy_and_idle_states() {
        let mut state = test_state();
        assert_eq!(state.window_title(), commands::APP_TITLE);

        state.is_busy = true;
        assert_eq!(state.window_title(), "SubFontLoader — Working...");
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

    #[test]
    fn progress_state_tracks_load_override_and_unload_rollback() {
        let mut state = test_state();
        assert_eq!(state.progress, None);

        state.set_progress(0, 3);
        assert_eq!(state.progress, Some((0, 3)));
        state.set_progress(3, 3);
        assert_eq!(state.progress, Some((3, 3)));

        // Starting an index update overwrites the bar cleanly.
        state.set_progress(1, 10);
        assert_eq!(state.progress, Some((1, 10)));

        // Unload retracts from total back to zero.
        state.set_progress(2, 3);
        assert_eq!(state.progress, Some((2, 3)));
        state.set_progress(0, 3);
        assert_eq!(state.progress, Some((0, 3)));

        // Idle with no loaded fonts resets to None.
        state.sync_idle_progress();
        assert_eq!(state.progress, None);
    }
}
