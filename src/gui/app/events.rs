use std::{
    path::PathBuf,
    sync::{Arc, Mutex, atomic::Ordering},
};

use winsafe::{self as w, co, gui, prelude::*};

use crate::service::{self, DroppedInputKind, SubtitleResolveOptions};

use super::{
    super::{
        config::GuiConfig,
        dialogs,
        layout::{edit_multiline_text, minimum_track_size, row_colors},
        state::{AppState, IndexStatus, LoadStatus},
        view_model::{ResultFilter, RowKind},
        worker::GuiTask,
    },
    MainWindow, make_inspect_task, make_update_task,
};

impl MainWindow {
    pub(super) fn events(&self, state: Arc<Mutex<AppState>>, startup_inputs: Vec<PathBuf>) {
        let min_track_size = minimum_track_size();
        self.wnd.on().wm_get_min_max_info(move |info| {
            info.info.ptMinTrackSize = w::POINT {
                x: min_track_size.0,
                y: min_track_size.1,
            };
            Ok(())
        });

        let app = self.clone();
        self.wnd.on().wm_size(move |params| {
            if params.request != co::SIZE_R::MINIMIZED {
                let _ = app.result_list.cols().get(3).set_width_to_fill();
            }
            Ok(())
        });

        let app = self.clone();
        self.wnd.on().wm_destroy(move || {
            app.dispatcher.close();
            if let Some(cancel) = app.active_cancel.lock().unwrap().as_ref() {
                cancel.store(true, Ordering::Relaxed);
            }
            Ok(())
        });

        let state_for_fontchange = Arc::clone(&state);
        self.wnd.on().wm(co::WM::FONTCHANGE, move |_| {
            let should_invalidate = {
                let state = state_for_fontchange.lock().unwrap();
                !state.is_busy && !state.has_active_load()
            };
            if should_invalidate {
                service::invalidate_system_font_library();
            }
            Ok(0)
        });

        let app = self.clone();
        let state_for_create = Arc::clone(&state);
        self.wnd.on().wm_create(move |_| {
            app.initialize_after_create(Arc::clone(&state_for_create), startup_inputs.clone())?;
            Ok(0)
        });

        let app = self.clone();
        let state_for_change = Arc::clone(&state);
        self.change_dir_btn.on().bn_clicked(move || {
            if let Some(folder) = dialogs::choose_folder(app.wnd.hwnd(), "Choose Font Directory")? {
                app.change_font_root(Arc::clone(&state_for_change), folder)?;
            }
            Ok(())
        });

        let app = self.clone();
        let state_for_update = Arc::clone(&state);
        self.update_btn.on().bn_clicked(move || {
            let blocked = {
                let state = state_for_update.lock().unwrap();
                state.is_busy || state.has_active_load()
            };
            if !blocked {
                app.start_index_task(
                    Arc::clone(&state_for_update),
                    IndexStatus::updating(),
                    make_update_task(&state_for_update),
                    None,
                );
            }
            Ok(())
        });

        let app = self.clone();
        let state_for_load = Arc::clone(&state);
        self.load_btn.on().bn_clicked(move || {
            if state_for_load.lock().unwrap().has_active_load() {
                app.start_unload(Arc::clone(&state_for_load));
            } else {
                let paths = dialogs::choose_input_files(
                    app.wnd.hwnd(),
                    "Choose Subtitle Files, Fonts, or Archives",
                )?;
                if !paths.is_empty() {
                    app.start_load_inputs(Arc::clone(&state_for_load), paths);
                }
            }
            Ok(())
        });

        let app = self.clone();
        let state_for_load_dir = Arc::clone(&state);
        self.load_dir_btn.on().bn_clicked(move || {
            if !state_for_load_dir.lock().unwrap().has_active_load()
                && let Some(folder) =
                    dialogs::choose_folder(app.wnd.hwnd(), "Choose Subtitle Directory")?
            {
                app.start_load_inputs(Arc::clone(&state_for_load_dir), vec![folder]);
            }
            Ok(())
        });

        let app = self.clone();
        let state_for_copy = Arc::clone(&state);
        self.copy_btn.on().bn_clicked(move || {
            app.copy_report(&state_for_copy);
            Ok(())
        });

        let app = self.clone();
        let state_for_view = Arc::clone(&state);
        self.view_mode_btn.on().bn_clicked(move || {
            let mut state = state_for_view.lock().unwrap();
            state.show_raw_text = !state.show_raw_text;
            app.update_ui(&mut state);
            Ok(())
        });

        self.bind_filter_button(&self.filter_all_btn, &state, ResultFilter::All);
        self.bind_filter_button(&self.filter_loaded_btn, &state, ResultFilter::Loaded);
        self.bind_filter_button(&self.filter_missing_btn, &state, ResultFilter::Missing);
        self.bind_filter_button(&self.filter_warnings_btn, &state, ResultFilter::Warnings);
        self.bind_filter_button(&self.filter_failed_btn, &state, ResultFilter::Failed);
        self.bind_filter_button(
            &self.filter_skipped_btn,
            &state,
            ResultFilter::SystemSkipped,
        );
        self.bind_filter_button(&self.filter_unused_btn, &state, ResultFilter::Unused);

        let app = self.clone();
        let state_for_avoid_sys = Arc::clone(&state);
        self.avoid_sys_chk.on().bn_clicked(move || {
            let checked = app.avoid_sys_chk.is_checked();
            app.update_config_flag(&state_for_avoid_sys, |config| {
                config.avoid_system_fonts = checked;
            });
            Ok(())
        });

        let app = self.clone();
        let state_for_glyphs = Arc::clone(&state);
        self.check_glyphs_chk.on().bn_clicked(move || {
            let checked = app.check_glyphs_chk.is_checked();
            app.update_config_flag(&state_for_glyphs, |config| {
                config.check_missing_glyphs = checked;
            });
            Ok(())
        });

        let app = self.clone();
        let state_for_skip_zero = Arc::clone(&state);
        self.skip_zero_chk.on().bn_clicked(move || {
            let checked = app.skip_zero_chk.is_checked();
            app.update_config_flag(&state_for_skip_zero, |config| {
                config.skip_zero_duration_lines = checked;
            });
            Ok(())
        });

        let row_kinds_for_draw = Arc::clone(&self.row_kinds);
        self.result_list
            .on()
            .nm_custom_draw(move |params| match params.mcd.dwDrawStage {
                co::CDDS::PREPAINT => Ok(co::CDRF::NOTIFYITEMDRAW),
                co::CDDS::ITEMPREPAINT => {
                    let row_index = params.mcd.dwItemSpec;
                    let kind = row_kinds_for_draw.lock().unwrap().get(row_index).copied();
                    if let Some(kind) = kind {
                        let (fg, bg) = row_colors(kind, row_index);
                        params.clrText = fg;
                        params.clrTextBk = bg;
                        return Ok(co::CDRF::NEWFONT);
                    }
                    Ok(co::CDRF::DODEFAULT)
                }
                _ => Ok(co::CDRF::DODEFAULT),
            });

        let app = self.clone();
        let state_for_dbl = Arc::clone(&state);
        self.result_list.on().nm_dbl_clk(move |params| {
            if params.iItem < 0 {
                return Ok(());
            }

            let item_text = {
                let state = state_for_dbl.lock().unwrap();
                state
                    .displayed_rows
                    .get(params.iItem as usize)
                    .map(|row| row.item.clone())
                    .filter(|item| !item.is_empty())
            };
            if let Some(item_text) = item_text {
                match dialogs::copy_to_clipboard(app.wnd.hwnd(), &item_text) {
                    Ok(()) => {
                        let mut state = state_for_dbl.lock().unwrap();
                        state.status_hint = Some(format!("Copied to clipboard: {item_text}"));
                        app.update_status_bar(&state);
                    }
                    Err(error) => {
                        dialogs::show_message(
                            app.wnd.hwnd(),
                            &format!("Failed to copy to clipboard: {error}"),
                        );
                    }
                }
            }
            Ok(())
        });

        let app = self.clone();
        let state_for_drop = Arc::clone(&state);
        self.wnd.on().wm_drop_files(move |params| {
            {
                let mut state = state_for_drop.lock().unwrap();
                if state.is_busy {
                    return Ok(());
                }
                if state.has_active_load() {
                    state.status_hint =
                        Some("Unload the current fonts before loading new files".to_owned());
                    app.update_status_bar(&state);
                    return Ok(());
                }
            }

            let dropped_paths = params
                .hdrop
                .DragQueryFile()?
                .collect::<w::SysResult<Vec<_>>>()?
                .into_iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>();
            app.start_load_inputs(Arc::clone(&state_for_drop), dropped_paths);
            Ok(())
        });
    }

    fn bind_filter_button(
        &self,
        button: &gui::Button,
        state: &Arc<Mutex<AppState>>,
        filter: ResultFilter,
    ) {
        let app = self.clone();
        let state = Arc::clone(state);
        button.on().bn_clicked(move || {
            let mut state = state.lock().unwrap();
            state.active_filter = filter;
            state.show_raw_text = false;
            app.update_ui(&mut state);
            Ok(())
        });
    }

    fn initialize_after_create(
        &self,
        state: Arc<Mutex<AppState>>,
        startup_inputs: Vec<PathBuf>,
    ) -> w::AnyResult<()> {
        self.wnd.hwnd().DragAcceptFiles(true);
        let _ = self.result_list.hwnd().SetWindowTheme("Explorer", None);
        self.fit_workspace_above_status_bar()?;
        self.set_report_text("")?;

        {
            let mut state = state.lock().unwrap();
            self.update_ui(&mut state);
        }

        self.start_index_task(
            Arc::clone(&state),
            IndexStatus::Inspecting,
            make_inspect_task(&state),
            Some(startup_inputs),
        );

        Ok(())
    }

    fn change_font_root(&self, state: Arc<Mutex<AppState>>, folder: PathBuf) -> w::AnyResult<()> {
        let task = {
            let mut state = state.lock().unwrap();
            if state.is_busy {
                return Ok(());
            }
            let new_root = folder.canonicalize().unwrap_or(folder);
            let old_root = state
                .font_root
                .canonicalize()
                .unwrap_or_else(|_| state.font_root.clone());

            if service::paths_equal(&old_root, &new_root) {
                return Ok(());
            }

            state.index_status = IndexStatus::building();
            state.load_status = LoadStatus::Idle;
            state.last_notice = None;
            state.status_hint = None;
            state.progress = None;
            state.is_busy = true;
            let _ = self.set_report_text("");
            self.update_ui(&mut state);

            GuiTask::SwitchFontRoot {
                old_session: state.font_session.take().unwrap_or_default(),
                font_root: new_root,
                db_path: state.db_path.clone(),
            }
        };

        self.spawn_worker(state, task, None);
        Ok(())
    }

    fn start_index_task(
        &self,
        state: Arc<Mutex<AppState>>,
        status: IndexStatus,
        task: GuiTask,
        startup_inputs: Option<Vec<PathBuf>>,
    ) {
        {
            let mut state = state.lock().unwrap();
            state.index_status = status;
            state.status_hint = None;
            state.progress = None;
            state.is_busy = true;
            self.update_ui(&mut state);
        }

        self.spawn_worker(state, task, startup_inputs);
    }

    pub(super) fn start_load_inputs(&self, state: Arc<Mutex<AppState>>, inputs: Vec<PathBuf>) {
        if inputs.is_empty() {
            return;
        }

        let input_kind = service::classify_dropped_inputs(&inputs);

        let task = {
            let mut state = state.lock().unwrap();
            if state.is_busy {
                Err("Another operation is already running.".to_owned())
            } else if state.has_active_load() {
                Err("Unload the current fonts before loading new files.".to_owned())
            } else {
                match input_kind {
                    DroppedInputKind::FontFiles => {
                        state.load_status = LoadStatus::LoadingFonts;
                        state.status_hint = None;
                        state.progress = None;
                        state.is_busy = true;
                        self.update_ui(&mut state);

                        Ok(GuiTask::LoadDirectFontFiles {
                            paths: inputs,
                            current_session: state.font_session.take().unwrap_or_default(),
                        })
                    }
                    DroppedInputKind::FontArchive => {
                        state.load_status = LoadStatus::LoadingFonts;
                        state.status_hint = None;
                        state.progress = None;
                        state.is_busy = true;
                        self.update_ui(&mut state);

                        Ok(GuiTask::LoadDirectFontArchive {
                            archive_path: inputs.into_iter().next().expect("font archive path"),
                            current_session: state.font_session.take().unwrap_or_default(),
                        })
                    }
                    DroppedInputKind::Subtitles => {
                        if !state.index_status.is_ready() {
                            let message = state.index_status.load_block_message();
                            state.load_status = LoadStatus::Failed(message.clone());
                            state.last_notice = Some((RowKind::Failed, message.clone()));
                            self.update_ui(&mut state);
                            Err(message)
                        } else {
                            state.load_status = LoadStatus::AnalyzingSubtitles;
                            state.status_hint = None;
                            state.progress = None;
                            state.is_busy = true;
                            self.update_ui(&mut state);

                            Ok(GuiTask::LoadSubtitleInputs {
                                inputs,
                                font_root: state.font_root.clone(),
                                db_path: state.db_path.clone(),
                                options: SubtitleResolveOptions {
                                    avoid_system_fonts: state.config.avoid_system_fonts,
                                    check_missing_glyphs: state.config.check_missing_glyphs,
                                    skip_zero_duration_lines: state.config.skip_zero_duration_lines,
                                },
                                current_session: state.font_session.take().unwrap_or_default(),
                            })
                        }
                    }
                }
            }
        };

        match task {
            Ok(task) => self.spawn_worker(state, task, None),
            Err(message) => dialogs::show_message(self.wnd.hwnd(), &message),
        }
    }

    fn start_unload(&self, state: Arc<Mutex<AppState>>) {
        let task = {
            let mut state = state.lock().unwrap();
            if state.is_busy || !state.has_active_load() {
                return;
            }

            let loaded = state.loaded_font_count();
            state.is_busy = true;
            state.load_status = LoadStatus::Idle;
            state.status_hint = None;
            state.set_progress(loaded, loaded);
            self.update_ui(&mut state);

            GuiTask::UnloadFonts {
                session: state.font_session.take().unwrap_or_default(),
            }
        };

        self.spawn_worker(state, task, None);
    }

    fn copy_report(&self, state: &Arc<Mutex<AppState>>) {
        let report_text = {
            let state = state.lock().unwrap();
            match &state.load_status {
                LoadStatus::Loaded(view) => edit_multiline_text(&view.render_text()).into_owned(),
                _ => format!(
                    "{}\r\n{}",
                    state.index_status.status_text(),
                    state.load_status_bar_text()
                ),
            }
        };

        match dialogs::copy_to_clipboard(self.wnd.hwnd(), &report_text) {
            Ok(()) => {
                let mut state = state.lock().unwrap();
                state.status_hint = Some("Copied report to clipboard".to_owned());
                self.update_status_bar(&state);
            }
            Err(error) => {
                dialogs::show_message(
                    self.wnd.hwnd(),
                    &format!("Failed to copy report to clipboard: {error}"),
                );
            }
        }
    }

    fn update_config_flag<F>(&self, state: &Arc<Mutex<AppState>>, update: F)
    where
        F: FnOnce(&mut GuiConfig),
    {
        let save_error = {
            let mut state = state.lock().unwrap();
            let previous = state.config.clone();
            update(&mut state.config);
            let result = state.config.save(&state.config_path);
            if result.is_err() {
                state.config = previous;
            }
            self.update_ui(&mut state);
            result.err().map(|error| format!("{error:#}"))
        };

        if let Some(error) = save_error {
            dialogs::show_message(
                self.wnd.hwnd(),
                &format!("Failed to save config:\r\n{error}"),
            );
        }
    }
}
