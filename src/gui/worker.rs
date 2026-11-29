use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

use anyhow::Result;

use crate::{
    font_loader::FontSession,
    index::{FontIndex, FontIndexInspection, IndexProgress, ScanSummary, is_index_cancelled},
    scanner,
    service::{self, SubtitleResolveOptions},
};

use super::view_model::SubtitleLoadView;

#[derive(Debug)]
pub enum GuiTask {
    EnsureIndexOnStartup {
        font_root: PathBuf,
        db_path: PathBuf,
    },
    InspectIndex {
        font_root: PathBuf,
        db_path: PathBuf,
    },
    UpdateIndex {
        font_root: PathBuf,
        db_path: PathBuf,
    },
    SwitchFontRoot {
        old_session: FontSession,
        font_root: PathBuf,
        db_path: PathBuf,
    },
    LoadSubtitleInputs {
        inputs: Vec<PathBuf>,
        font_root: PathBuf,
        db_path: PathBuf,
        options: SubtitleResolveOptions,
        current_session: FontSession,
    },
    LoadDirectFontFiles {
        paths: Vec<PathBuf>,
        current_session: FontSession,
    },
    LoadDirectFontArchive {
        archive_path: PathBuf,
        current_session: FontSession,
    },
    UnloadFonts {
        session: FontSession,
    },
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
        session: FontSession,
        unloaded_count: usize,
        unload_error: Option<String>,
    },
    FontsLoaded {
        view: SubtitleLoadView,
        session: FontSession,
    },
    FontsUnloaded {
        session: FontSession,
        unloaded_count: usize,
    },
    UnloadFailed {
        session: FontSession,
        error: String,
    },
    Cancelled,
    Error(String),
}

#[cfg(test)]
pub fn run_task(task: GuiTask) -> GuiEvent {
    run_task_with_progress(task, |_| {})
}

#[cfg(test)]
pub fn run_task_with_progress<F>(task: GuiTask, on_progress: F) -> GuiEvent
where
    F: FnMut(IndexProgress),
{
    run_task_with_progress_and_cancel(task, on_progress, Arc::new(AtomicBool::new(false)))
}

pub fn run_task_with_progress_and_cancel<F>(
    task: GuiTask,
    on_progress: F,
    cancel: Arc<AtomicBool>,
) -> GuiEvent
where
    F: FnMut(IndexProgress),
{
    let is_index_task = matches!(
        task,
        GuiTask::EnsureIndexOnStartup { .. }
            | GuiTask::InspectIndex { .. }
            | GuiTask::UpdateIndex { .. }
            | GuiTask::SwitchFontRoot { .. }
    );

    match run_task_inner(task, on_progress, &cancel) {
        Ok(event) => event,
        Err(error) if is_index_cancelled(&error) => GuiEvent::Cancelled,
        Err(error) if is_index_task => GuiEvent::IndexFailed {
            error: format!("{error:#}"),
        },
        Err(error) => GuiEvent::Error(format!("{error:#}")),
    }
}

fn run_task_inner<F>(task: GuiTask, on_progress: F, cancel: &AtomicBool) -> Result<GuiEvent>
where
    F: FnMut(IndexProgress),
{
    match task {
        GuiTask::EnsureIndexOnStartup { font_root, db_path } => {
            match service::ensure_index_on_startup_with_cancel(
                &font_root,
                &db_path,
                on_progress,
                cancel,
            )? {
                FontIndexInspection::Ready(summary) => Ok(GuiEvent::IndexReady { summary }),
                inspection => Ok(GuiEvent::IndexUnavailable { inspection }),
            }
        }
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
                on_progress,
                cancel,
            )?;
            Ok(GuiEvent::IndexReady { summary })
        }
        GuiTask::SwitchFontRoot {
            mut old_session,
            font_root,
            db_path,
        } => {
            let loaded_before = old_session.loaded_count();
            let unload_error = old_session
                .unload_all()
                .err()
                .map(|error| format!("{error:#}"));
            let unloaded_count = loaded_before.saturating_sub(old_session.loaded_count());

            let mut index = FontIndex::open(&db_path)?;
            let (font_paths, scan_warnings) = scanner::discover_fonts_lossy(&font_root, true);
            let summary = index.rebuild_root_with_cancel(
                &font_root,
                &font_paths,
                &scan_warnings,
                on_progress,
                cancel,
            )?;
            Ok(GuiEvent::FontRootSwitched {
                summary,
                session: old_session,
                unloaded_count,
                unload_error,
            })
        }
        GuiTask::LoadSubtitleInputs {
            inputs,
            font_root,
            db_path,
            options,
            mut current_session,
        } => {
            let outcome = service::resolve_and_load_subtitles_with_options(
                &inputs,
                &font_root,
                &db_path,
                options,
                &mut current_session,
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

            Ok(GuiEvent::FontsLoaded {
                view,
                session: current_session,
            })
        }
        GuiTask::LoadDirectFontFiles {
            paths,
            mut current_session,
        } => {
            let outcome = service::load_direct_font_files(&paths, &mut current_session)?;
            let mut view = SubtitleLoadView::from_direct_font_load(
                outcome.loaded_groups,
                outcome.failed_fonts,
            );
            view.check_warnings = outcome.check_warnings;
            Ok(GuiEvent::FontsLoaded {
                view,
                session: current_session,
            })
        }
        GuiTask::LoadDirectFontArchive {
            archive_path,
            mut current_session,
        } => {
            let outcome = service::load_direct_font_archive(&archive_path, &mut current_session)?;
            let mut view = SubtitleLoadView::from_direct_font_load(
                outcome.loaded_groups,
                outcome.failed_fonts,
            );
            view.check_warnings = outcome.check_warnings;
            Ok(GuiEvent::FontsLoaded {
                view,
                session: current_session,
            })
        }
        GuiTask::UnloadFonts { mut session } => match session.unload_all() {
            Ok(summary) => Ok(GuiEvent::FontsUnloaded {
                session,
                unloaded_count: summary.unloaded.len(),
            }),
            Err(error) => Ok(GuiEvent::UnloadFailed {
                session,
                error: format!("{error:#}"),
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::*;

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

        {
            let mut index = FontIndex::open(&db_path)?;
            index.rebuild_root(&font_root, &[], &[])?;
        }

        let event = run_task(GuiTask::InspectIndex { font_root, db_path });

        assert!(matches!(event, GuiEvent::IndexReady { .. }));
        Ok(())
    }

    #[test]
    fn startup_with_matching_index_indexes_new_fonts() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;

        {
            let mut index = FontIndex::open(&db_path)?;
            index.rebuild_root(&font_root, &[], &[])?;
        }

        let Some(source_font) = first_system_font() else {
            return Ok(());
        };
        let added_font = font_root.join("added.ttf");
        fs::copy(source_font, &added_font)?;

        let inspection = service::ensure_index_on_startup(&font_root, &db_path, |_| {})?;
        let FontIndexInspection::Ready(summary) = inspection else {
            anyhow::bail!("expected a ready inspection, got {inspection:?}");
        };

        assert_eq!(summary.scanned_files, 1);
        assert_eq!(summary.indexed_files, 1);
        assert_eq!(summary.failed_files, 0);

        let analysis = crate::font::analyze_font_file(&added_font)?;
        let family = analysis
            .faces
            .first()
            .and_then(|face| face.family_name.clone())
            .expect("system font has a family name");
        let index = FontIndex::open(&db_path)?;
        assert!(!index.query_name(&family)?.is_empty());
        Ok(())
    }

    #[test]
    fn load_subtitle_inputs_supports_zip_archives() -> Result<()> {
        use std::io::Write;

        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;

        {
            let mut index = FontIndex::open(&db_path)?;
            index.rebuild_root(&font_root, &[], &[])?;
        }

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

        let event = run_task(GuiTask::LoadSubtitleInputs {
            inputs: vec![zip_path],
            font_root,
            db_path,
            options: SubtitleResolveOptions {
                avoid_system_fonts: false,
                check_missing_glyphs: true,
                skip_zero_duration_lines: true,
            },
            current_session: FontSession::new(),
        });

        let GuiEvent::FontsLoaded { view, .. } = event else {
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
    fn load_direct_font_archive_validates_loads_and_unloads() -> Result<()> {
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

        let event = run_task(GuiTask::LoadDirectFontArchive {
            archive_path: zip_path,
            current_session: FontSession::new(),
        });

        let GuiEvent::FontsLoaded { view, mut session } = event else {
            anyhow::bail!("expected FontsLoaded, got {event:?}");
        };
        assert_eq!(view.loaded_local_font_count, 1);
        assert_eq!(view.failed_local_font_count, 0);
        assert_eq!(session.loaded_count(), 1);

        let unload = session.unload_all()?;
        assert_eq!(unload.unloaded.len(), 1);
        assert_eq!(session.loaded_count(), 0);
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
