use std::path::PathBuf;

use crate::{
    font::index::{FontIndexInspection, IndexProgress, ScanSummary},
    session::FontSession,
};

use super::{commands, config::GuiConfig, view_model::SubtitleLoadView};

#[derive(Debug)]
pub struct AppState {
    pub config: GuiConfig,
    pub config_path: PathBuf,
    pub exe_dir: PathBuf,
    pub font_root: PathBuf,
    pub db_path: PathBuf,
    pub index_status: IndexStatus,
    pub load_status: LoadStatus,
    pub font_session: Option<FontSession>,
    pub is_busy: bool,
}

impl AppState {
    pub fn new(config: GuiConfig, config_path: PathBuf, exe_dir: PathBuf) -> Self {
        let font_root = config.resolved_font_root(&exe_dir);
        let db_path = exe_dir.join(commands::INDEX_FILE_NAME);

        Self {
            config,
            config_path,
            exe_dir,
            font_root,
            db_path,
            index_status: IndexStatus::Unknown,
            load_status: LoadStatus::Idle,
            font_session: Some(FontSession::new()),
            is_busy: false,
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
            } => format!(
                "Index ready: {} available file(s), {} indexed file(s) under {}",
                scanned_files,
                indexed_files,
                font_root.display()
            ),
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
    Loaded(SubtitleLoadView),
    UnloadFailed(String),
    Failed(String),
}

impl LoadStatus {
    pub fn status_text(&self) -> String {
        match self {
            Self::Idle => "Load status: idle".to_owned(),
            Self::AnalyzingSubtitles => "Load status: analyzing subtitles".to_owned(),
            Self::Loaded(view) if view.failed_local_font_count > 0 => format!(
                "Load complete: {} local, {} failed, {} system skipped, {} missing, {} declared unused",
                view.loaded_local_font_count,
                view.failed_local_font_count,
                view.skipped_system_alias_count,
                view.missing_alias_count,
                view.declared_but_unused_alias_count
            ),
            Self::Loaded(view) => format!(
                "Load complete: {} local, {} system skipped, {} missing, {} declared unused",
                view.loaded_local_font_count,
                view.skipped_system_alias_count,
                view.missing_alias_count,
                view.declared_but_unused_alias_count
            ),
            Self::UnloadFailed(error) => format!("Unload failed: {error}"),
            Self::Failed(error) => format!("Load failed: {error}"),
        }
    }
}
