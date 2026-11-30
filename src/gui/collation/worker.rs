use std::path::PathBuf;

use crate::service::{self, CollationOptions};

use super::view_model::CollationView;

#[derive(Debug)]
pub struct CollationTask {
    pub inputs: Vec<PathBuf>,
    pub options: CollationOptions,
}

#[derive(Debug)]
pub enum CollationEvent {
    Checked(CollationView),
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollationProgress {
    pub processed: usize,
    pub total: usize,
}

impl CollationProgress {
    pub fn is_boundary(self) -> bool {
        self.processed == 0 || self.processed == self.total
    }
}

pub fn run_task_with_progress<F>(task: CollationTask, mut on_progress: F) -> CollationEvent
where
    F: FnMut(CollationProgress),
{
    match service::collate_subtitles_and_fonts_with_progress(
        &task.inputs,
        task.options,
        |processed, total| on_progress(CollationProgress { processed, total }),
    ) {
        Ok(outcome) => CollationEvent::Checked(CollationView::from_outcome(outcome)),
        Err(error) => CollationEvent::Error(format!("{error:#}")),
    }
}
