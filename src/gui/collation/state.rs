use crate::service::CollationOptions;

use super::super::view_model::{ResultRow, RowKind};
use super::{
    APP_TITLE,
    view_model::{self, CollationFilter, CollationView},
};

#[derive(Debug)]
pub struct CollationAppState {
    pub options: CollationOptions,
    pub status: CollationStatus,
    pub is_busy: bool,
    pub active_filter: CollationFilter,
    pub show_raw_text: bool,
    pub displayed_rows: Vec<ResultRow>,
    pub last_notice: Option<(RowKind, String)>,
    pub status_hint: Option<String>,
    pub progress: Option<(u32, u32)>,
}

impl Default for CollationAppState {
    fn default() -> Self {
        Self {
            options: CollationOptions::default(),
            status: CollationStatus::Idle,
            is_busy: false,
            active_filter: CollationFilter::All,
            show_raw_text: false,
            displayed_rows: Vec::new(),
            last_notice: None,
            status_hint: None,
            progress: None,
        }
    }
}

impl CollationAppState {
    pub fn set_progress(&mut self, current: usize, total: usize) {
        self.progress = (total > 0).then(|| {
            (
                current.min(u32::MAX as usize) as u32,
                total.min(u32::MAX as usize) as u32,
            )
        });
    }

    pub fn window_title(&self) -> String {
        if self.is_busy {
            format!("{APP_TITLE} — Checking...")
        } else if let CollationStatus::Checked(view) = &self.status {
            format!(
                "{APP_TITLE} — {} Used / {} Unused / {} Missing",
                view.used_font_files.len(),
                view.unused_font_files.len(),
                view.missing_aliases.len(),
            )
        } else {
            APP_TITLE.to_owned()
        }
    }

    pub fn primary_status_text(&self) -> String {
        match &self.status {
            CollationStatus::Idle => {
                "Ready — Drag & drop subtitles + fonts here to check usage".to_owned()
            }
            CollationStatus::Checking => "Checking subtitles and font files...".to_owned(),
            CollationStatus::Checked(view) => format!(
                "Checked {} subtitle(s), {} font file(s)",
                view.subtitle_count, view.scanned_font_count
            ),
            CollationStatus::Failed(error) => format!("Check failed: {error}"),
        }
    }

    pub fn secondary_status_text(&self) -> String {
        if let Some(hint) = &self.status_hint {
            return hint.clone();
        }
        if let CollationStatus::Checked(view) = &self.status {
            format!(
                "Used: {} | Unused files: {} | Missing: {}",
                view.used_font_files.len(),
                view.unused_font_files.len(),
                view.missing_aliases.len()
            )
        } else if let Some((_, notice)) = &self.last_notice {
            notice.clone()
        } else {
            "Idle".to_owned()
        }
    }

    pub fn compute_rows(&self) -> Vec<ResultRow> {
        match &self.status {
            CollationStatus::Checked(view) => view.rows(self.active_filter),
            _ => view_model::overview_rows(
                self.last_notice
                    .as_ref()
                    .map(|(kind, text)| (*kind, text.as_str())),
            ),
        }
    }

    pub fn filter_button_label(&self, filter: CollationFilter, base_name: &str) -> String {
        match &self.status {
            CollationStatus::Checked(view) => {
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
}

#[derive(Debug, Clone)]
pub enum CollationStatus {
    Idle,
    Checking,
    Checked(CollationView),
    Failed(String),
}
