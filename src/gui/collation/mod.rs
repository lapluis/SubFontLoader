mod state;
mod view_model;
mod worker;

use std::{
    env,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use winsafe::{self as w, co, gui, prelude::*};

use super::{
    commands, dialogs,
    dispatch::{UiDispatcher, panic_message},
    layout::{
        WINDOW_SIZE, button, check_box, edit_multiline_text, filter_button_at, label,
        minimum_track_size, row_colors, set_window_visible, window_ex_style, window_style,
    },
    view_model::{RowKind, collapse_single_line},
};

use self::{
    state::{CollationAppState, CollationStatus},
    view_model::CollationFilter,
    worker::{CollationEvent, CollationTask},
};

const APP_TITLE: &str = "SubFontChecker";
const WORKSPACE_TOP_Y: i32 = 112;

const BTN_CHECK_FILES: &str = "Check Files / Archive...";
const BTN_CHECK_FOLDER: &str = "Check Folder...";
const BTN_CLEAR: &str = "Clear";
const LBL_INPUTS: &str = "Inputs:";

pub fn run() -> Result<()> {
    let startup_inputs = env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let _com_guard =
        w::CoInitializeEx(co::COINIT::APARTMENTTHREADED | co::COINIT::DISABLE_OLE1DDE)?;
    let state = Arc::new(Mutex::new(CollationAppState::default()));

    CollationWindow::create_and_run(state, startup_inputs)
        .map_err(|error| anyhow::anyhow!(error))?;
    Ok(())
}

pub fn show_startup_error(message: &str) {
    let text = format!("{APP_TITLE} failed to start:\r\n\r\n{message}");
    let _ = w::HWND::NULL.MessageBox(&text, APP_TITLE, co::MB::OK | co::MB::ICONERROR);
}

#[derive(Clone)]
struct CollationWindow {
    wnd: gui::WindowMain,
    dispatcher: UiDispatcher,
    check_files_btn: gui::Button,
    check_dir_btn: gui::Button,
    clear_btn: gui::Button,
    copy_btn: gui::Button,
    progress_bar: gui::ProgressBar,
    check_glyphs_chk: gui::CheckBox,
    skip_zero_chk: gui::CheckBox,
    filter_all_btn: gui::Button,
    filter_used_btn: gui::Button,
    filter_unused_files_btn: gui::Button,
    filter_missing_btn: gui::Button,
    filter_warnings_btn: gui::Button,
    filter_failed_btn: gui::Button,
    filter_unused_styles_btn: gui::Button,
    view_mode_btn: gui::Button,
    result_list: gui::ListView,
    result_edit: gui::Edit,
    status_bar: gui::StatusBar,
    row_kinds: Arc<Mutex<Vec<RowKind>>>,
    active_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    active_worker: Arc<Mutex<Option<thread::JoinHandle<()>>>>,
}

impl CollationWindow {
    fn create_and_run(
        state: Arc<Mutex<CollationAppState>>,
        startup_inputs: Vec<PathBuf>,
    ) -> w::AnyResult<i32> {
        let (check_glyphs, skip_zero_duration) = {
            let state = state.lock().unwrap();
            (
                state.options.check_missing_glyphs,
                state.options.skip_zero_duration_lines,
            )
        };

        let wnd = gui::WindowMain::new(gui::WindowMainOpts {
            title: APP_TITLE,
            class_icon: gui::Icon::Idi(co::IDI::APPLICATION),
            size: gui::dpi(WINDOW_SIZE.0, WINDOW_SIZE.1),
            style: window_style(),
            ex_style: window_ex_style(),
            ..Default::default()
        });
        let dispatcher = UiDispatcher::new(wnd.clone());

        let _inputs_lbl = label(&wnd, LBL_INPUTS, 16, 19, 82);
        let check_files_btn = button(
            &wnd,
            BTN_CHECK_FILES,
            102,
            14,
            176,
            28,
            (gui::Horz::None, gui::Vert::None),
            true,
        );
        let check_dir_btn = button(
            &wnd,
            BTN_CHECK_FOLDER,
            286,
            14,
            120,
            28,
            (gui::Horz::None, gui::Vert::None),
            false,
        );
        let clear_btn = button(
            &wnd,
            BTN_CLEAR,
            414,
            14,
            78,
            28,
            (gui::Horz::None, gui::Vert::None),
            false,
        );
        let copy_btn = button(
            &wnd,
            commands::BTN_COPY_REPORT,
            500,
            14,
            108,
            28,
            (gui::Horz::None, gui::Vert::None),
            false,
        );
        let progress_bar = gui::ProgressBar::new(
            &wnd,
            gui::ProgressBarOpts {
                position: gui::dpi(620, 17),
                size: gui::dpi(324, 22),
                resize_behavior: (gui::Horz::Resize, gui::Vert::None),
                ..Default::default()
            },
        );

        let _opts_lbl = label(&wnd, commands::LBL_OPTIONS, 16, 53, 82);
        let check_glyphs_chk = check_box(
            &wnd,
            commands::CHK_CHECK_MISSING_GLYPHS,
            102,
            51,
            195,
            check_glyphs,
        );
        let skip_zero_chk = check_box(
            &wnd,
            commands::CHK_SKIP_ZERO_DURATION,
            307,
            51,
            210,
            skip_zero_duration,
        );

        let filter_all_btn = filter_button_at(&wnd, "All", 16, 80, 78);
        let filter_used_btn = filter_button_at(&wnd, "Used", 100, 80, 96);
        let filter_unused_files_btn = filter_button_at(&wnd, "Unused Files", 202, 80, 126);
        let filter_missing_btn = filter_button_at(&wnd, "Missing", 334, 80, 102);
        let filter_warnings_btn = filter_button_at(&wnd, "Warnings", 442, 80, 110);
        let filter_failed_btn = filter_button_at(&wnd, "Failed", 558, 80, 96);
        let filter_unused_styles_btn = filter_button_at(&wnd, "Unused Styles", 660, 80, 140);
        let view_mode_btn = button(
            &wnd,
            commands::BTN_RAW_TEXT_VIEW,
            824,
            80,
            120,
            26,
            (gui::Horz::Repos, gui::Vert::None),
            false,
        );

        let result_list = gui::ListView::new(
            &wnd,
            gui::ListViewOpts {
                position: gui::dpi(16, WORKSPACE_TOP_Y),
                size: gui::dpi(928, 532),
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
                height: gui::dpi_y(532),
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
                gui::SbPart::Fixed(gui::dpi_x(180)),
            ],
        );

        let app = Self {
            wnd,
            dispatcher,
            check_files_btn,
            check_dir_btn,
            clear_btn,
            copy_btn,
            progress_bar,
            check_glyphs_chk,
            skip_zero_chk,
            filter_all_btn,
            filter_used_btn,
            filter_unused_files_btn,
            filter_missing_btn,
            filter_warnings_btn,
            filter_failed_btn,
            filter_unused_styles_btn,
            view_mode_btn,
            result_list,
            result_edit,
            status_bar,
            row_kinds: Arc::new(Mutex::new(Vec::new())),
            active_cancel: Arc::new(Mutex::new(None)),
            active_worker: Arc::new(Mutex::new(None)),
        };

        app.dispatcher.bind();
        app.events(state, startup_inputs);
        let exit_code = app.wnd.run_main(None);
        app.shutdown();
        exit_code
    }

    fn shutdown(&self) {
        self.dispatcher.close();
        if let Some(cancel) = self.active_cancel.lock().unwrap().take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = self.active_worker.lock().unwrap().take() {
            let _ = handle.join();
        }
    }

    fn events(&self, state: Arc<Mutex<CollationAppState>>, startup_inputs: Vec<PathBuf>) {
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

        let app = self.clone();
        let state_for_create = Arc::clone(&state);
        self.wnd.on().wm_create(move |_| {
            app.wnd.hwnd().DragAcceptFiles(true);
            let _ = app.result_list.hwnd().SetWindowTheme("Explorer", None);
            app.fit_workspace_above_status_bar()?;
            app.set_report_text("")?;
            {
                let mut state = state_for_create.lock().unwrap();
                app.update_ui(&mut state);
            }
            if !startup_inputs.is_empty() {
                app.start_check_inputs(Arc::clone(&state_for_create), startup_inputs.clone());
            }
            Ok(0)
        });

        let app = self.clone();
        let state_for_files = Arc::clone(&state);
        self.check_files_btn.on().bn_clicked(move || {
            let paths = dialogs::choose_input_files(
                app.wnd.hwnd(),
                "Choose Subtitles, Fonts, or Archives",
            )?;
            if !paths.is_empty() {
                app.start_check_inputs(Arc::clone(&state_for_files), paths);
            }
            Ok(())
        });

        let app = self.clone();
        let state_for_dir = Arc::clone(&state);
        self.check_dir_btn.on().bn_clicked(move || {
            if let Some(folder) =
                dialogs::choose_folder(app.wnd.hwnd(), "Choose Subtitles & Fonts Folder")?
            {
                app.start_check_inputs(Arc::clone(&state_for_dir), vec![folder]);
            }
            Ok(())
        });

        let app = self.clone();
        let state_for_clear = Arc::clone(&state);
        self.clear_btn.on().bn_clicked(move || {
            let mut state = state_for_clear.lock().unwrap();
            if !state.is_busy {
                state.status = CollationStatus::Idle;
                state.active_filter = CollationFilter::All;
                state.last_notice = None;
                state.status_hint = None;
                state.progress = None;
                let _ = app.set_report_text("");
                app.update_ui(&mut state);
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

        self.bind_filter_button(&self.filter_all_btn, &state, CollationFilter::All);
        self.bind_filter_button(&self.filter_used_btn, &state, CollationFilter::Used);
        self.bind_filter_button(
            &self.filter_unused_files_btn,
            &state,
            CollationFilter::UnusedFiles,
        );
        self.bind_filter_button(&self.filter_missing_btn, &state, CollationFilter::Missing);
        self.bind_filter_button(&self.filter_warnings_btn, &state, CollationFilter::Warnings);
        self.bind_filter_button(&self.filter_failed_btn, &state, CollationFilter::Failed);
        self.bind_filter_button(
            &self.filter_unused_styles_btn,
            &state,
            CollationFilter::UnusedStyles,
        );

        let app = self.clone();
        let state_for_glyphs = Arc::clone(&state);
        self.check_glyphs_chk.on().bn_clicked(move || {
            let checked = app.check_glyphs_chk.is_checked();
            let mut state = state_for_glyphs.lock().unwrap();
            state.options.check_missing_glyphs = checked;
            app.update_ui(&mut state);
            Ok(())
        });

        let app = self.clone();
        let state_for_skip_zero = Arc::clone(&state);
        self.skip_zero_chk.on().bn_clicked(move || {
            let checked = app.skip_zero_chk.is_checked();
            let mut state = state_for_skip_zero.lock().unwrap();
            state.options.skip_zero_duration_lines = checked;
            app.update_ui(&mut state);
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
                        dialogs::show_message_with_title(
                            app.wnd.hwnd(),
                            APP_TITLE,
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
            if state_for_drop.lock().unwrap().is_busy {
                return Ok(());
            }

            let dropped_paths = params
                .hdrop
                .DragQueryFile()?
                .collect::<w::SysResult<Vec<_>>>()?
                .into_iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>();
            app.start_check_inputs(Arc::clone(&state_for_drop), dropped_paths);
            Ok(())
        });
    }

    fn bind_filter_button(
        &self,
        button: &gui::Button,
        state: &Arc<Mutex<CollationAppState>>,
        filter: CollationFilter,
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

    fn start_check_inputs(&self, state: Arc<Mutex<CollationAppState>>, inputs: Vec<PathBuf>) {
        if inputs.is_empty() {
            return;
        }

        let task = {
            let mut state = state.lock().unwrap();
            if state.is_busy {
                return;
            }
            state.status = CollationStatus::Checking;
            state.status_hint = None;
            state.progress = None;
            state.is_busy = true;
            self.update_ui(&mut state);

            CollationTask {
                inputs,
                options: state.options,
            }
        };

        if let Some(previous) = self.active_worker.lock().unwrap().take() {
            let _ = previous.join();
        }

        let dispatcher = self.dispatcher.clone();
        let app = self.clone();
        let progress_dispatcher = self.dispatcher.clone();
        let progress_app = self.clone();
        let progress_state = Arc::clone(&state);
        let cancel = Arc::new(AtomicBool::new(false));
        *self.active_cancel.lock().unwrap() = Some(Arc::clone(&cancel));

        let handle = thread::spawn(move || {
            let mut last_emit = Instant::now() - Duration::from_secs(1);
            let event = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                worker::run_task_with_progress_and_cancel(
                    task,
                    |progress| {
                        if !progress.is_boundary()
                            && last_emit.elapsed() < Duration::from_millis(50)
                        {
                            return;
                        }
                        last_emit = Instant::now();

                        let app_for_ui = progress_app.clone();
                        let state_for_ui = Arc::clone(&progress_state);
                        progress_dispatcher.post(move || {
                            let mut state = state_for_ui.lock().unwrap();
                            if state.is_busy {
                                state.set_progress(progress.processed, progress.total);
                                app_for_ui.update_ui(&mut state);
                            }
                            Ok(())
                        });
                    },
                    cancel,
                )
            }))
            .unwrap_or_else(|payload| {
                CollationEvent::Error(format!(
                    "background task panicked: {}",
                    panic_message(payload.as_ref())
                ))
            });

            if !dispatcher.is_closed() {
                dispatcher.post(move || {
                    app.apply_event(Arc::clone(&state), event);
                    Ok(())
                });
            }
        });

        *self.active_worker.lock().unwrap() = Some(handle);
    }

    fn apply_event(&self, state: Arc<Mutex<CollationAppState>>, event: CollationEvent) {
        *self.active_cancel.lock().unwrap() = None;
        let mut error_dialog = None;

        {
            let mut state = state.lock().unwrap();
            state.is_busy = false;

            match event {
                CollationEvent::Checked(view) => {
                    let rendered = view.render_text();
                    let total = view.scanned_font_count;
                    state.active_filter = CollationFilter::All;
                    state.last_notice = None;
                    state.status = CollationStatus::Checked(view);
                    state.set_progress(total, total);
                    let _ = self.set_report_text(&rendered);
                }
                CollationEvent::Cancelled => {
                    state.status = CollationStatus::Idle;
                    state.last_notice = Some((RowKind::Info, "Check cancelled".to_owned()));
                    state.progress = None;
                }
                CollationEvent::Error(error) => {
                    state.status = CollationStatus::Failed(error.clone());
                    state.last_notice = Some((RowKind::Failed, error.clone()));
                    state.progress = None;
                    error_dialog = Some(error);
                }
            }

            self.update_ui(&mut state);
        }

        if let Some(error) = error_dialog {
            dialogs::show_message_with_title(self.wnd.hwnd(), APP_TITLE, &error);
        }
    }

    fn copy_report(&self, state: &Arc<Mutex<CollationAppState>>) {
        let report_text = {
            let state = state.lock().unwrap();
            match &state.status {
                CollationStatus::Checked(view) => {
                    edit_multiline_text(&view.render_text()).into_owned()
                }
                _ => format!(
                    "{}\r\n{}",
                    state.primary_status_text(),
                    state.secondary_status_text()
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
                dialogs::show_message_with_title(
                    self.wnd.hwnd(),
                    APP_TITLE,
                    &format!("Failed to copy report to clipboard: {error}"),
                );
            }
        }
    }

    fn fit_workspace_above_status_bar(&self) -> w::SysResult<()> {
        let client_rc = self.wnd.hwnd().GetClientRect()?;
        let sb_rc = self.status_bar.hwnd().GetWindowRect()?;
        let sb_height = (sb_rc.bottom - sb_rc.top).max(0);
        let top = gui::dpi_y(WORKSPACE_TOP_Y);
        let left = gui::dpi_x(16);
        let width = (client_rc.right - gui::dpi_x(32)).max(100);
        let height = (client_rc.bottom - top - sb_height - gui::dpi_y(8)).max(100);

        for hwnd in [self.result_list.hwnd(), self.result_edit.hwnd()] {
            hwnd.SetWindowPos(
                w::HwndPlace::None,
                w::POINT { x: left, y: top },
                w::SIZE {
                    cx: width,
                    cy: height,
                },
                co::SWP::NOZORDER,
            )?;
        }

        let _ = self.result_list.cols().get(3).set_width_to_fill();
        Ok(())
    }

    fn update_ui(&self, state: &mut CollationAppState) {
        let _ = self.wnd.hwnd().SetWindowText(&state.window_title());

        let next_rows = state.compute_rows();
        if state.displayed_rows != next_rows {
            state.displayed_rows = next_rows;
            self.sync_result_list(state);
        }

        self.sync_workspace_visibility(state.show_raw_text);
        self.update_controls(state);
        self.update_progress_bar(state);
        self.update_status_bar(state);
    }

    fn sync_result_list(&self, state: &CollationAppState) {
        {
            let mut row_kinds = self.row_kinds.lock().unwrap();
            row_kinds.clear();
            row_kinds.extend(state.displayed_rows.iter().map(|row| row.kind));
        }

        self.result_list.set_redraw(false);
        let _ = self.result_list.items().delete_all();
        for row in &state.displayed_rows {
            let _ = self.result_list.items().add(
                &[
                    row.status.as_str(),
                    row.item.as_str(),
                    row.detail.as_str(),
                    row.location.as_str(),
                ],
                None,
                (),
            );
        }
        self.result_list.set_redraw(true);
        let _ = self.result_list.cols().get(3).set_width_to_fill();
        let _ = self.result_list.hwnd().InvalidateRect(None, true);
    }

    fn sync_workspace_visibility(&self, show_raw_text: bool) {
        set_window_visible(self.result_list.hwnd(), !show_raw_text);
        set_window_visible(self.result_edit.hwnd(), show_raw_text);
        let mode_label = if show_raw_text {
            commands::BTN_TABLE_VIEW
        } else {
            commands::BTN_RAW_TEXT_VIEW
        };
        let _ = self.view_mode_btn.hwnd().SetWindowText(mode_label);
    }

    fn update_controls(&self, state: &CollationAppState) {
        let idle = !state.is_busy;
        let has_checked_view = matches!(state.status, CollationStatus::Checked(_));

        self.wnd.hwnd().DragAcceptFiles(idle);
        self.check_files_btn.hwnd().EnableWindow(idle);
        self.check_dir_btn.hwnd().EnableWindow(idle);
        self.clear_btn.hwnd().EnableWindow(idle && has_checked_view);
        self.copy_btn.hwnd().EnableWindow(idle);
        self.view_mode_btn.hwnd().EnableWindow(idle);

        for (btn, filter, name) in [
            (&self.filter_all_btn, CollationFilter::All, "All"),
            (&self.filter_used_btn, CollationFilter::Used, "Used"),
            (
                &self.filter_unused_files_btn,
                CollationFilter::UnusedFiles,
                "Unused Files",
            ),
            (
                &self.filter_missing_btn,
                CollationFilter::Missing,
                "Missing",
            ),
            (
                &self.filter_warnings_btn,
                CollationFilter::Warnings,
                "Warnings",
            ),
            (&self.filter_failed_btn, CollationFilter::Failed, "Failed"),
            (
                &self.filter_unused_styles_btn,
                CollationFilter::UnusedStyles,
                "Unused Styles",
            ),
        ] {
            let _ = btn
                .hwnd()
                .SetWindowText(&state.filter_button_label(filter, name));
            btn.hwnd().EnableWindow(idle && has_checked_view);
        }

        self.check_glyphs_chk
            .set_check(state.options.check_missing_glyphs);
        self.skip_zero_chk
            .set_check(state.options.skip_zero_duration_lines);
        self.check_glyphs_chk.hwnd().EnableWindow(idle);
        self.skip_zero_chk.hwnd().EnableWindow(idle);
    }

    fn update_progress_bar(&self, state: &CollationAppState) {
        if let Some((done, total)) = state.progress {
            self.progress_bar.set_range(0, total);
            self.progress_bar.set_position(done);
        } else {
            self.progress_bar.set_range(0, 100);
            self.progress_bar.set_position(0);
        }

        self.progress_bar.set_state(co::PBST::NORMAL);
    }

    fn update_status_bar(&self, state: &CollationAppState) {
        let part0 = collapse_single_line(&state.primary_status_text());
        let part1 = collapse_single_line(&state.secondary_status_text());
        let part2 = "Collation (no GDI load)";

        let _ = self.status_bar.parts().get(0).set_text(&part0);
        let _ = self.status_bar.parts().get(1).set_text(&part1);
        let _ = self.status_bar.parts().get(2).set_text(part2);
    }

    fn set_report_text(&self, text: &str) -> w::SysResult<()> {
        let text = edit_multiline_text(text);
        self.result_edit.set_text(&text)
    }
}
