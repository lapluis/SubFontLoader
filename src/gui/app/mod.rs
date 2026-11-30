mod events;
mod render;

use std::{
    env,
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use winsafe::{self as w, co, gui, prelude::*};

use crate::service::{self, DroppedInputKind, ManagedFontSession};

use super::{
    commands,
    config::GuiConfig,
    dialogs,
    layout::{
        WINDOW_SIZE, WORKSPACE_TOP_Y, button, check_box, filter_button, label, window_ex_style,
        window_style,
    },
    state::{AppState, IndexStatus, LoadStatus},
    view_model::{ResultFilter, RowKind, collapse_single_line},
    worker::{self, GuiEvent, GuiTask, WorkerProgress},
};

pub fn run() -> Result<()> {
    let exe_path = env::current_exe().context("failed to locate current executable")?;
    let exe_dir = exe_path
        .parent()
        .context("current executable has no parent directory")?
        .to_path_buf();
    let config_path = exe_dir.join(commands::CONFIG_FILE_NAME);
    let config = match GuiConfig::load(&config_path) {
        Ok(config) => config,
        Err(error) => {
            let _ = w::HWND::NULL.MessageBox(
                &format!(
                    "Failed to load the config file, using defaults for this session.\r\n{}\r\n\r\n{error:#}",
                    config_path.display()
                ),
                commands::APP_TITLE,
                co::MB::OK | co::MB::ICONWARNING,
            );
            GuiConfig::default()
        }
    };

    if !config_path.exists() {
        config.save(&config_path)?;
    }

    let startup_inputs = env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let _com_guard =
        w::CoInitializeEx(co::COINIT::APARTMENTTHREADED | co::COINIT::DISABLE_OLE1DDE)?;
    let state = Arc::new(Mutex::new(AppState::new(config, config_path, &exe_dir)));

    MainWindow::create_and_run(state, startup_inputs).map_err(|error| anyhow::anyhow!(error))?;
    Ok(())
}

pub fn show_startup_error(message: &str) {
    let text = format!("SubFontLoader failed to start:\r\n\r\n{message}");
    let _ = w::HWND::NULL.MessageBox(&text, commands::APP_TITLE, co::MB::OK | co::MB::ICONERROR);
}

#[derive(Clone)]
pub(super) struct MainWindow {
    pub(super) wnd: gui::WindowMain,
    pub(super) font_root_edit: gui::Edit,
    pub(super) change_dir_btn: gui::Button,
    pub(super) update_btn: gui::Button,
    pub(super) load_btn: gui::Button,
    pub(super) load_dir_btn: gui::Button,
    pub(super) copy_btn: gui::Button,
    pub(super) progress_bar: gui::ProgressBar,
    pub(super) avoid_sys_chk: gui::CheckBox,
    pub(super) check_glyphs_chk: gui::CheckBox,
    pub(super) skip_zero_chk: gui::CheckBox,
    pub(super) filter_all_btn: gui::Button,
    pub(super) filter_loaded_btn: gui::Button,
    pub(super) filter_missing_btn: gui::Button,
    pub(super) filter_warnings_btn: gui::Button,
    pub(super) filter_failed_btn: gui::Button,
    pub(super) filter_skipped_btn: gui::Button,
    pub(super) filter_unused_btn: gui::Button,
    pub(super) view_mode_btn: gui::Button,
    pub(super) result_list: gui::ListView,
    pub(super) result_edit: gui::Edit,
    pub(super) status_bar: gui::StatusBar,
    pub(super) row_kinds: Arc<Mutex<Vec<RowKind>>>,
    pub(super) active_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
}

impl MainWindow {
    fn create_and_run(
        state: Arc<Mutex<AppState>>,
        startup_inputs: Vec<PathBuf>,
    ) -> w::AnyResult<i32> {
        let (avoid_system, check_glyphs, skip_zero_duration) = {
            let state = state.lock().unwrap();
            (
                state.config.avoid_system_fonts,
                state.config.check_missing_glyphs,
                state.config.skip_zero_duration_lines,
            )
        };

        let wnd = gui::WindowMain::new(gui::WindowMainOpts {
            title: commands::APP_TITLE,
            class_icon: gui::Icon::Idi(co::IDI::APPLICATION),
            size: gui::dpi(WINDOW_SIZE.0, WINDOW_SIZE.1),
            style: window_style(),
            ex_style: window_ex_style(),
            ..Default::default()
        });

        let _font_lbl = label(&wnd, commands::LBL_FONT_LIBRARY, 16, 18, 82);
        let font_root_edit = gui::Edit::new(
            &wnd,
            gui::EditOpts {
                position: gui::dpi(102, 15),
                width: gui::dpi_x(574),
                height: gui::dpi_y(24),
                control_style: co::ES::AUTOHSCROLL | co::ES::READONLY | co::ES::NOHIDESEL,
                resize_behavior: (gui::Horz::Resize, gui::Vert::None),
                ..Default::default()
            },
        );
        let change_dir_btn = button(
            &wnd,
            commands::BTN_CHANGE_FONT_DIR,
            684,
            14,
            130,
            26,
            (gui::Horz::Repos, gui::Vert::None),
            false,
        );
        let update_btn = button(
            &wnd,
            commands::BTN_UPDATE_INDEX,
            822,
            14,
            122,
            26,
            (gui::Horz::Repos, gui::Vert::None),
            false,
        );

        let _subs_lbl = label(&wnd, commands::LBL_SUBTITLES, 16, 53, 82);
        let load_btn = button(
            &wnd,
            commands::BTN_LOAD_SUBTITLE_FILES,
            102,
            48,
            176,
            28,
            (gui::Horz::None, gui::Vert::None),
            true,
        );
        let load_dir_btn = button(
            &wnd,
            commands::BTN_LOAD_SUBTITLE_DIR,
            286,
            48,
            120,
            28,
            (gui::Horz::None, gui::Vert::None),
            false,
        );
        let copy_btn = button(
            &wnd,
            commands::BTN_COPY_REPORT,
            414,
            48,
            108,
            28,
            (gui::Horz::None, gui::Vert::None),
            false,
        );
        let progress_bar = gui::ProgressBar::new(
            &wnd,
            gui::ProgressBarOpts {
                position: gui::dpi(534, 51),
                size: gui::dpi(410, 22),
                resize_behavior: (gui::Horz::Resize, gui::Vert::None),
                ..Default::default()
            },
        );

        let _opts_lbl = label(&wnd, commands::LBL_OPTIONS, 16, 87, 82);
        let avoid_sys_chk = check_box(
            &wnd,
            commands::CHK_AVOID_SYSTEM_FONTS,
            102,
            85,
            200,
            avoid_system,
        );
        let check_glyphs_chk = check_box(
            &wnd,
            commands::CHK_CHECK_MISSING_GLYPHS,
            312,
            85,
            195,
            check_glyphs,
        );
        let skip_zero_chk = check_box(
            &wnd,
            commands::CHK_SKIP_ZERO_DURATION,
            517,
            85,
            210,
            skip_zero_duration,
        );

        let filter_all_btn = filter_button(&wnd, "All", 16, 86);
        let filter_loaded_btn = filter_button(&wnd, "Loaded", 108, 108);
        let filter_missing_btn = filter_button(&wnd, "Missing", 222, 110);
        let filter_warnings_btn = filter_button(&wnd, "Warnings", 338, 118);
        let filter_failed_btn = filter_button(&wnd, "Failed", 462, 104);
        let filter_skipped_btn = filter_button(&wnd, "System", 572, 114);
        let filter_unused_btn = filter_button(&wnd, "Unused", 692, 112);
        let view_mode_btn = button(
            &wnd,
            commands::BTN_RAW_TEXT_VIEW,
            824,
            114,
            120,
            26,
            (gui::Horz::Repos, gui::Vert::None),
            false,
        );

        let result_list = gui::ListView::new(
            &wnd,
            gui::ListViewOpts {
                position: gui::dpi(16, WORKSPACE_TOP_Y),
                size: gui::dpi(928, 498),
                control_style: co::LVS::REPORT | co::LVS::SHOWSELALWAYS | co::LVS::SINGLESEL,
                control_ex_style: co::LVS_EX::FULLROWSELECT | co::LVS_EX::DOUBLEBUFFER,
                resize_behavior: (gui::Horz::Resize, gui::Vert::Resize),
                columns: &[
                    ("Status", gui::dpi_x(120)),
                    ("Font / Item", gui::dpi_x(260)),
                    ("File / Details", gui::dpi_x(240)),
                    ("Location", gui::dpi_x(290)),
                ],
                ..Default::default()
            },
        );
        let result_edit = gui::Edit::new(
            &wnd,
            gui::EditOpts {
                position: gui::dpi(16, WORKSPACE_TOP_Y),
                width: gui::dpi_x(928),
                height: gui::dpi_y(498),
                control_style: co::ES::MULTILINE
                    | co::ES::AUTOVSCROLL
                    | co::ES::AUTOHSCROLL
                    | co::ES::READONLY
                    | co::ES::WANTRETURN
                    | co::ES::NOHIDESEL,
                window_style: co::WS::CHILD
                    | co::WS::GROUP
                    | co::WS::TABSTOP
                    | co::WS::VSCROLL
                    | co::WS::HSCROLL,
                resize_behavior: (gui::Horz::Resize, gui::Vert::Resize),
                ..Default::default()
            },
        );
        let status_bar = gui::StatusBar::new(
            &wnd,
            &[
                gui::SbPart::Proportional(3),
                gui::SbPart::Proportional(2),
                gui::SbPart::Fixed(gui::dpi_x(170)),
            ],
        );

        let app = Self {
            wnd,
            font_root_edit,
            change_dir_btn,
            update_btn,
            load_btn,
            load_dir_btn,
            copy_btn,
            progress_bar,
            avoid_sys_chk,
            check_glyphs_chk,
            skip_zero_chk,
            filter_all_btn,
            filter_loaded_btn,
            filter_missing_btn,
            filter_warnings_btn,
            filter_failed_btn,
            filter_skipped_btn,
            filter_unused_btn,
            view_mode_btn,
            result_list,
            result_edit,
            status_bar,
            row_kinds: Arc::new(Mutex::new(Vec::new())),
            active_cancel: Arc::new(Mutex::new(None)),
        };

        app.events(state, startup_inputs);
        app.wnd.run_main(None)
    }

    pub(super) fn spawn_worker(
        &self,
        state: Arc<Mutex<AppState>>,
        task: GuiTask,
        startup_inputs: Option<Vec<PathBuf>>,
    ) {
        let dispatcher = self.wnd.clone();
        let app = self.clone();
        let progress_dispatcher = self.wnd.clone();
        let progress_app = self.clone();
        let progress_state = Arc::clone(&state);
        let cancel = Arc::new(AtomicBool::new(false));
        *self.active_cancel.lock().unwrap() = Some(Arc::clone(&cancel));

        thread::spawn(move || {
            let mut last_emit = Instant::now() - Duration::from_secs(1);
            let event = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                worker::run_task_with_progress_and_cancel(
                    task,
                    |progress| {
                        let is_boundary = progress.is_boundary();
                        if !is_boundary && last_emit.elapsed() < Duration::from_millis(50) {
                            return;
                        }
                        last_emit = Instant::now();

                        let app_for_ui = progress_app.clone();
                        let state_for_ui = Arc::clone(&progress_state);
                        progress_dispatcher.run_ui_thread(move || {
                            let mut state = state_for_ui.lock().unwrap();
                            if state.is_busy {
                                match progress {
                                    WorkerProgress::Index(index_progress) => {
                                        if let Some(next_status) =
                                            state.index_status.with_progress(index_progress)
                                        {
                                            state.index_status = next_status;
                                            state.set_progress(
                                                index_progress.processed_files,
                                                index_progress.total_files,
                                            );
                                            app_for_ui.update_ui(&mut state);
                                        }
                                    }
                                    WorkerProgress::FontLoad { processed, total } => {
                                        state.set_progress(processed, total);
                                        app_for_ui.update_ui(&mut state);
                                    }
                                    WorkerProgress::FontUnload { remaining, total } => {
                                        state.set_progress(remaining, total);
                                        app_for_ui.update_ui(&mut state);
                                    }
                                }
                            }
                            Ok(())
                        });
                    },
                    cancel,
                )
            }))
            .unwrap_or_else(|payload| {
                GuiEvent::Error(format!(
                    "background task panicked: {}",
                    panic_message(payload.as_ref())
                ))
            });

            dispatcher.run_ui_thread(move || {
                app.apply_event(Arc::clone(&state), event, startup_inputs)?;
                Ok(())
            });
        });
    }

    fn apply_event(
        &self,
        state: Arc<Mutex<AppState>>,
        event: GuiEvent,
        startup_inputs: Option<Vec<PathBuf>>,
    ) -> w::AnyResult<()> {
        *self.active_cancel.lock().unwrap() = None;
        let mut auto_load = None;
        let mut error_dialog = None;

        {
            let mut state = state.lock().unwrap();
            state.is_busy = false;

            match event {
                GuiEvent::IndexReady { summary } => {
                    state.index_status = IndexStatus::from_summary(&summary);
                    state.load_status = LoadStatus::Idle;
                    state.last_notice = None;

                    if let Some(inputs) = startup_inputs
                        && !inputs.is_empty()
                    {
                        auto_load = Some(inputs);
                    }
                }
                GuiEvent::IndexFailed { error } => {
                    state.index_status = IndexStatus::Failed(error.clone());
                    state.last_notice = Some((RowKind::Failed, error));
                    if let Some(inputs) = startup_inputs
                        && !inputs.is_empty()
                        && matches!(
                            service::classify_dropped_inputs(&inputs),
                            DroppedInputKind::FontFiles | DroppedInputKind::FontArchive
                        )
                    {
                        auto_load = Some(inputs);
                    }
                }
                GuiEvent::IndexUnavailable { inspection } => {
                    state.index_status = IndexStatus::from_inspection(inspection);
                    state.last_notice = None;
                    if let Some(inputs) = startup_inputs
                        && !inputs.is_empty()
                        && matches!(
                            service::classify_dropped_inputs(&inputs),
                            DroppedInputKind::FontFiles | DroppedInputKind::FontArchive
                        )
                    {
                        auto_load = Some(inputs);
                    }
                }
                GuiEvent::FontRootSwitched {
                    summary,
                    session,
                    unloaded_count,
                    unload_error,
                } => {
                    let remaining = session.loaded_count();
                    state.font_session = Some(session);
                    state.index_status = IndexStatus::from_summary(&summary);

                    let mut report =
                        format!("Font directory switched.\r\nUnloaded fonts: {unloaded_count}");
                    if let Some(error) = &unload_error {
                        report.push_str(&format!("\r\nUnload error: {error}"));
                    }

                    if remaining > 0 {
                        let message = format!(
                            "{remaining} font(s) could not be unloaded; press Unload Fonts to retry"
                        );
                        state.load_status = LoadStatus::UnloadFailed(message.clone());
                        state.last_notice = Some((RowKind::Failed, message.clone()));
                        report.push_str(&format!("\r\n{message}"));
                    } else {
                        state.load_status = LoadStatus::Idle;
                        let notice_kind = if unload_error.is_some() {
                            RowKind::Failed
                        } else {
                            RowKind::Info
                        };
                        state.last_notice = Some((notice_kind, collapse_single_line(&report)));
                    }

                    let _ = self.set_report_text(&report);
                }
                GuiEvent::FontsLoaded { view, session } => {
                    let rendered = view.render_text();
                    state.font_session = Some(session);
                    state.active_filter = ResultFilter::All;
                    state.last_notice = None;
                    state.load_status = LoadStatus::Loaded(view);
                    let _ = self.set_report_text(&rendered);
                }
                GuiEvent::FontsUnloaded {
                    session,
                    unloaded_count,
                } => {
                    let remaining = session.loaded_count();
                    state.font_session = Some(session);

                    if remaining == 0 {
                        state.load_status = LoadStatus::Idle;
                        state.progress = None;
                        let message = format!("Unloaded {unloaded_count} font(s)");
                        state.last_notice = Some((RowKind::Info, message.clone()));
                        let _ = self.set_report_text(&message);
                    } else {
                        state.set_progress(remaining, remaining + unloaded_count);
                        let message = format!(
                            "{remaining} font(s) could not be unloaded; press Unload Fonts to retry"
                        );
                        state.load_status = LoadStatus::UnloadFailed(message.clone());
                        state.last_notice = Some((RowKind::Failed, message.clone()));
                        let _ = self.set_report_text(&format!(
                            "Unloaded fonts: {unloaded_count}\r\n{message}"
                        ));
                    }
                }
                GuiEvent::UnloadFailed { session, error } => {
                    let remaining = session.loaded_count();
                    state.font_session = Some(session);
                    state.sync_idle_progress();

                    let message = if remaining > 0 {
                        format!(
                            "{error}; {remaining} font(s) remain loaded; press Unload Fonts to retry"
                        )
                    } else {
                        format!("{error}; all fonts were removed from the session")
                    };
                    state.load_status = LoadStatus::UnloadFailed(message.clone());
                    state.last_notice = Some((RowKind::Failed, message.clone()));
                    let _ = self.set_report_text(&format!("Failed to unload fonts: {message}"));
                }
                GuiEvent::Cancelled => {
                    if matches!(
                        state.index_status,
                        IndexStatus::Building { .. } | IndexStatus::Updating { .. }
                    ) {
                        state.index_status =
                            IndexStatus::Failed("Index operation cancelled".to_owned());
                    }
                    state.last_notice =
                        Some((RowKind::Info, "Index operation cancelled".to_owned()));
                }
                GuiEvent::Error(error) => {
                    if matches!(
                        state.index_status,
                        IndexStatus::Building { .. } | IndexStatus::Updating { .. }
                    ) {
                        state.index_status = IndexStatus::Failed(error.clone());
                    }
                    state.load_status = LoadStatus::Failed(error.clone());
                    state.last_notice = Some((RowKind::Failed, error.clone()));
                    state
                        .font_session
                        .get_or_insert_with(ManagedFontSession::new);
                    error_dialog = Some(error);
                }
            }

            if !matches!(state.load_status, LoadStatus::UnloadFailed(_)) {
                state.sync_idle_progress();
            }

            self.update_ui(&mut state);
        }

        if let Some(error) = error_dialog {
            dialogs::show_message(self.wnd.hwnd(), &error);
        }

        if let Some(inputs) = auto_load {
            self.start_load_inputs(state, inputs);
        }

        Ok(())
    }
}

pub(super) fn make_inspect_task(state: &Arc<Mutex<AppState>>) -> GuiTask {
    let state = state.lock().unwrap();
    GuiTask::InspectIndex {
        font_root: state.font_root.clone(),
        db_path: state.db_path.clone(),
    }
}

pub(super) fn make_update_task(state: &Arc<Mutex<AppState>>) -> GuiTask {
    let state = state.lock().unwrap();
    GuiTask::UpdateIndex {
        font_root: state.font_root.clone(),
        db_path: state.db_path.clone(),
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic payload".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::panic_message;

    #[test]
    fn panic_message_reads_common_payloads() {
        let str_payload: Box<dyn std::any::Any + Send> = Box::new("boom");
        let string_payload: Box<dyn std::any::Any + Send> = Box::new("message".to_owned());

        assert_eq!(panic_message(str_payload.as_ref()), "boom");
        assert_eq!(panic_message(string_payload.as_ref()), "message");
    }
}
