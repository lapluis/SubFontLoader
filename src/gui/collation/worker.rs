use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

use crate::service::{self, CollationOptions, is_operation_cancelled};

use super::view_model::CollationView;

#[derive(Debug)]
pub struct CollationTask {
    pub inputs: Vec<PathBuf>,
    pub options: CollationOptions,
}

#[derive(Debug)]
pub enum CollationEvent {
    Checked(CollationView),
    Cancelled,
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

pub fn run_task_with_progress_and_cancel<F>(
    task: CollationTask,
    mut on_progress: F,
    cancel: Arc<AtomicBool>,
) -> CollationEvent
where
    F: FnMut(CollationProgress),
{
    match service::collate_subtitles_and_fonts_with_progress_and_cancel(
        &task.inputs,
        task.options,
        |processed, total| on_progress(CollationProgress { processed, total }),
        &cancel,
    ) {
        Ok(outcome) => CollationEvent::Checked(CollationView::from_outcome(outcome)),
        Err(error) if is_operation_cancelled(&error) => CollationEvent::Cancelled,
        Err(error) => CollationEvent::Error(format!("{error:#}")),
    }
}
