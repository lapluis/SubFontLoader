use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

use anyhow::Result;

use crate::service::{
    self, FontIndexInspection, IndexProgress, ManagedFontSession, ScanSummary,
    SubtitleResolveOptions, UnloadSummary, is_operation_cancelled,
};

use super::view_model::SubtitleLoadView;

#[derive(Debug)]
pub enum GuiTask {
    InspectIndex {
        font_root: PathBuf,
        db_path: PathBuf,
    },
    UpdateIndex {
        font_root: PathBuf,
        db_path: PathBuf,
    },
    SwitchFontRoot {
        old_session: ManagedFontSession,
        font_root: PathBuf,
        db_path: PathBuf,
    },
    LoadSubtitleInputs {
        inputs: Vec<PathBuf>,
        font_root: PathBuf,
        db_path: PathBuf,
        options: SubtitleResolveOptions,
        current_session: ManagedFontSession,
    },
    LoadDirectFontFiles {
        paths: Vec<PathBuf>,
        current_session: ManagedFontSession,
    },
    LoadDirectFontArchive {
        archive_path: PathBuf,
        current_session: ManagedFontSession,
    },
    UnloadFonts {
        session: ManagedFontSession,
    },
}

impl GuiTask {
    /// Extracts any `ManagedFontSession` owned by this task so the caller can keep it alive
    /// outside `catch_unwind` across errors, cancellations, and worker panics.
    pub fn take_session(&mut self) -> Option<ManagedFontSession> {
        match self {
            Self::InspectIndex { .. } | Self::UpdateIndex { .. } => None,
            Self::SwitchFontRoot { old_session, .. } => Some(std::mem::take(old_session)),
            Self::LoadSubtitleInputs {
                current_session, ..
            }
            | Self::LoadDirectFontFiles {
                current_session, ..
            }
            | Self::LoadDirectFontArchive {
                current_session, ..
            } => Some(std::mem::take(current_session)),
            Self::UnloadFonts { session } => Some(std::mem::take(session)),
        }
    }
}

#[derive(Debug)]
pub enum GuiEvent {
    IndexReady {
        summary: ScanSummary,
    },
    IndexUnavailable {
        inspection: FontIndexInspection,
    },
    IndexFailed {
        error: String,
    },
    FontRootSwitched {
        summary: ScanSummary,
        unloaded_count: usize,
        unload_error: Option<String>,
    },
    FontsLoaded {
        view: SubtitleLoadView,
    },
    FontsUnloaded {
        summary: UnloadSummary,
    },
    Cancelled,
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerProgress {
    Index(IndexProgress),
    FontLoad { processed: usize, total: usize },
    FontUnload { remaining: usize, total: usize },
}

impl WorkerProgress {
    pub fn is_boundary(self) -> bool {
        match self {
            Self::Index(progress) => {
                progress.processed_files == 0 || progress.processed_files == progress.total_files
            }
            Self::FontLoad { processed, total } => processed == 0 || processed == total,
            Self::FontUnload { remaining, total } => remaining == total || remaining == 0,
        }
    }
}

pub fn run_task_with_progress_and_cancel<F>(
    task: GuiTask,
    session_slot: &mut Option<ManagedFontSession>,
    on_progress: F,
    cancel: Arc<AtomicBool>,
) -> GuiEvent
where
    F: FnMut(WorkerProgress),
{
    let is_index_task = matches!(
        task,
        GuiTask::InspectIndex { .. } | GuiTask::UpdateIndex { .. } | GuiTask::SwitchFontRoot { .. }
    );

    match run_task_inner(task, session_slot, on_progress, &cancel) {
        Ok(event) => event,
        Err(error) if is_operation_cancelled(&error) => GuiEvent::Cancelled,
        Err(error) if is_index_task => GuiEvent::IndexFailed {
            error: format!("{error:#}"),
        },
        Err(error) => GuiEvent::Error(format!("{error:#}")),
    }
}

fn run_task_inner<F>(
    task: GuiTask,
    session_slot: &mut Option<ManagedFontSession>,
    mut on_progress: F,
    cancel: &AtomicBool,
) -> Result<GuiEvent>
where
    F: FnMut(WorkerProgress),
{
    match task {
        GuiTask::InspectIndex { font_root, db_path } => {
            match service::inspect_index_status(&font_root, &db_path)? {
                FontIndexInspection::Ready(summary) => Ok(GuiEvent::IndexReady { summary }),
                inspection => Ok(GuiEvent::IndexUnavailable { inspection }),
            }
        }
        GuiTask::UpdateIndex { font_root, db_path } => {
            let summary = service::update_or_rebuild_index_with_cancel(
                &font_root,
                &db_path,
                |progress| on_progress(WorkerProgress::Index(progress)),
                cancel,
            )?;
            Ok(GuiEvent::IndexReady { summary })
        }
        GuiTask::SwitchFontRoot {
            old_session,
            font_root,
            db_path,
        } => {
            let session = session_slot.get_or_insert(old_session);
            let outcome = service::switch_font_root_with_cancel(
                session,
                &font_root,
                &db_path,
                |progress| on_progress(WorkerProgress::Index(progress)),
                cancel,
            )?;
            Ok(GuiEvent::FontRootSwitched {
                summary: outcome.summary,
                unloaded_count: outcome.unloaded_count,
                unload_error: outcome.unload_error,
            })
        }
        GuiTask::LoadSubtitleInputs {
            inputs,
            font_root,
            db_path,
            options,
            current_session,
        } => {
            let session = session_slot.get_or_insert(current_session);
            let outcome = service::resolve_and_load_subtitles_with_progress_and_cancel(
                &inputs,
                &font_root,
                &db_path,
                options,
                session,
                |processed, total| on_progress(WorkerProgress::FontLoad { processed, total }),
                cancel,
            )?;
            let mut view = SubtitleLoadView::from_resolve_report(
                outcome.subtitle_count,
                outcome.required_alias_count,
                outcome.declared_but_unused_aliases,
                outcome.system_aliases,
                outcome.resolve_report,
                &outcome.load_summary,
            );
            view.failed_subtitle_files = outcome
                .failed_subtitle_files
                .iter()
                .map(|failure| format!("{}: {}", failure.path.display(), failure.error))
                .collect();
            view.check_warnings = outcome.check_warnings;

            Ok(GuiEvent::FontsLoaded { view })
        }
        GuiTask::LoadDirectFontFiles {
            paths,
            current_session,
        } => {
            let session = session_slot.get_or_insert(current_session);
            let outcome = service::load_direct_font_files_with_progress_and_cancel(
                &paths,
                session,
                |processed, total| on_progress(WorkerProgress::FontLoad { processed, total }),
                cancel,
            )?;
            let mut view = SubtitleLoadView::from_direct_font_load(
                outcome.loaded_groups,
                outcome.failed_fonts,
            );
            view.check_warnings = outcome.check_warnings;
            Ok(GuiEvent::FontsLoaded { view })
        }
        GuiTask::LoadDirectFontArchive {
            archive_path,
            current_session,
        } => {
            let session = session_slot.get_or_insert(current_session);
            let outcome = service::load_direct_font_archive_with_progress_and_cancel(
                &archive_path,
                session,
                |processed, total| on_progress(WorkerProgress::FontLoad { processed, total }),
                cancel,
            )?;
            let mut view = SubtitleLoadView::from_direct_font_load(
                outcome.loaded_groups,
                outcome.failed_fonts,
            );
            view.check_warnings = outcome.check_warnings;
            Ok(GuiEvent::FontsLoaded { view })
        }
        GuiTask::UnloadFonts { session: fallback } => {
            let session = session_slot.get_or_insert(fallback);
            let summary = session.unload_all_with_progress(|remaining, total| {
                on_progress(WorkerProgress::FontUnload { remaining, total })
            });
            Ok(GuiEvent::FontsUnloaded { summary })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::*;

    fn run_task(mut task: GuiTask) -> (GuiEvent, Option<ManagedFontSession>) {
        let mut session = task.take_session();
        let event = run_task_with_progress_and_cancel(
            task,
            &mut session,
            |_| {},
            Arc::new(AtomicBool::new(false)),
        );
        (event, session)
    }

    #[test]
    fn inspect_missing_index_does_not_create_database() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;

        let inspection = service::inspect_index_status(&font_root, &db_path)?;

        assert!(matches!(inspection, FontIndexInspection::MissingMetadata));
        assert!(!db_path.exists());
        Ok(())
    }

    #[test]
    fn inspect_task_reports_ready_index() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;

        service::update_or_rebuild_index(&font_root, &db_path, |_| {})?;

        let (event, _) = run_task(GuiTask::InspectIndex { font_root, db_path });

        assert!(matches!(event, GuiEvent::IndexReady { .. }));
        Ok(())
    }

    #[test]
    fn update_index_with_matching_root_indexes_new_fonts() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;

        service::update_or_rebuild_index(&font_root, &db_path, |_| {})?;

        let Some(source_font) = first_system_font() else {
            return Ok(());
        };
        let added_font = font_root.join("added.ttf");
        fs::copy(source_font, &added_font)?;

        let summary = service::update_or_rebuild_index(&font_root, &db_path, |_| {})?;

        assert_eq!(summary.scanned_files, 1);
        assert_eq!(summary.indexed_files, 1);
        assert_eq!(summary.failed_files, 0);

        let inspected = service::inspect_index_status(&font_root, &db_path)?;
        let FontIndexInspection::Ready(persisted) = inspected else {
            anyhow::bail!("expected persisted ready index, got {inspected:?}");
        };
        assert_eq!(persisted.indexed_files, 1);
        Ok(())
    }

    #[test]
    fn load_subtitle_inputs_supports_zip_archives() -> Result<()> {
        use std::io::Write;

        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;

        service::update_or_rebuild_index(&font_root, &db_path, |_| {})?;

        let zip_path = temp_dir.path().join("episode.zip");
        {
            let file = fs::File::create(&zip_path)?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("episode.ass", options)?;
            writer.write_all(
                concat!(
                    "[V4+ Styles]\n",
                    "Format: Name, Fontname\n",
                    "Style: Default,Unindexed Missing Font\n",
                    "[Events]\n",
                    "Format: Style, Text\n",
                    "Dialogue: UnknownStyle,hello\n",
                )
                .as_bytes(),
            )?;
            writer.finish()?;
        }

        let (event, _) = run_task(GuiTask::LoadSubtitleInputs {
            inputs: vec![zip_path],
            font_root,
            db_path,
            options: SubtitleResolveOptions {
                avoid_system_fonts: false,
                check_missing_glyphs: true,
                skip_zero_duration_lines: true,
            },
            current_session: ManagedFontSession::new(),
        });

        let GuiEvent::FontsLoaded { view } = event else {
            anyhow::bail!("expected FontsLoaded, got {event:?}");
        };
        assert_eq!(view.subtitle_count, 1);
        assert_eq!(
            view.missing_aliases,
            vec!["Unindexed Missing Font".to_owned()]
        );
        assert!(
            view.check_warnings
                .iter()
                .any(|w| w.status == "Undefined Style" && w.item == "UnknownStyle")
        );
        Ok(())
    }

    #[test]
    fn load_direct_font_archive_validates_loads_and_unloads_and_preserves_session_on_error()
    -> Result<()> {
        use std::io::Write;

        let Some(source_font) = first_system_font() else {
            return Ok(());
        };
        let font_bytes = fs::read(&source_font)?;

        let temp_dir = tempfile::tempdir()?;
        let zip_path = temp_dir.path().join("Episode01 [Fonts].zip");
        {
            let file = fs::File::create(&zip_path)?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("Sample.ttf", options)?;
            writer.write_all(&font_bytes)?;
            writer.finish()?;
        }

        let (event, session_opt) = run_task(GuiTask::LoadDirectFontArchive {
            archive_path: zip_path,
            current_session: ManagedFontSession::new(),
        });

        let GuiEvent::FontsLoaded { view } = event else {
            anyhow::bail!("expected FontsLoaded, got {event:?}");
        };
        let session = session_opt.expect("session returned");
        assert_eq!(view.loaded_local_font_count, 1);
        assert_eq!(view.failed_local_font_count, 0);
        assert_eq!(session.loaded_count(), 1);

        // Even when a subsequent task fails (e.g. switching to a non-existent font root),
        // the session slot remains intact and is never dropped or lost.
        let (err_event, recovered_opt) = run_task(GuiTask::LoadSubtitleInputs {
            inputs: Vec::new(),
            font_root: temp_dir.path().join("missing_dir"),
            db_path: temp_dir.path().join("missing.redb"),
            options: SubtitleResolveOptions::default(),
            current_session: session,
        });
        assert!(matches!(err_event, GuiEvent::Error(_)));
        let mut recovered = recovered_opt.expect("session preserved across task error");
        assert_eq!(recovered.loaded_count(), 1);

        let unload = recovered.unload_all();
        assert_eq!(unload.unloaded.len(), 1);
        assert_eq!(recovered.loaded_count(), 0);
        Ok(())
    }

    fn first_system_font() -> Option<PathBuf> {
        let fonts_dir = PathBuf::from(std::env::var_os("WINDIR")?).join("Fonts");

        fs::read_dir(fonts_dir)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                path.extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("ttf"))
            })
    }
}
