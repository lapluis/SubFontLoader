use std::{
    borrow::Cow,
    env,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use winsafe::{self as w, co, gui, prelude::*};

use crate::{font::index::FontIndexInspection, session::FontSession};

use super::{
    commands,
    config::GuiConfig,
    state::{AppState, IndexStatus, LoadStatus},
    view_model::{ResultFilter, RowKind, collapse_single_line},
    worker::{self, GuiEvent, GuiTask},
};

const WINDOW_SIZE: (i32, i32) = (960, 680);
const WORKSPACE_TOP_Y: i32 = 172;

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
    let text = format!("Sub Font Loader failed to start:\r\n\r\n{message}");
    let _ = w::HWND::NULL.MessageBox(&text, commands::APP_TITLE, co::MB::OK | co::MB::ICONERROR);
}

#[derive(Clone)]
struct MainWindow {
    wnd: gui::WindowMain,
    font_root_edit: gui::Edit,
    change_dir_btn: gui::Button,
    update_btn: gui::Button,
    load_btn: gui::Button,
    load_dir_btn: gui::Button,
    copy_btn: gui::Button,
    progress_bar: gui::ProgressBar,
    auto_index_chk: gui::CheckBox,
    auto_load_chk: gui::CheckBox,
    avoid_sys_chk: gui::CheckBox,
    banner_lbl: gui::Label,
    filter_all_btn: gui::Button,
    filter_loaded_btn: gui::Button,
    filter_missing_btn: gui::Button,
    filter_failed_btn: gui::Button,
    filter_skipped_btn: gui::Button,
    filter_unused_btn: gui::Button,
    view_mode_btn: gui::Button,
    result_list: gui::ListView,
    result_edit: gui::Edit,
    status_bar: gui::StatusBar,
}

impl MainWindow {
    fn create_and_run(
        state: Arc<Mutex<AppState>>,
        startup_inputs: Vec<PathBuf>,
    ) -> w::AnyResult<i32> {
        let (auto_index, auto_load, avoid_system) = {
            let state = state.lock().unwrap();
            (
                state.config.auto_index_on_startup,
                state.config.auto_load_startup_subtitles,
                state.config.avoid_system_fonts,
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
        let auto_index_chk = check_box(&wnd, commands::CHK_AUTO_INDEX, 102, 85, 185, auto_index);
        let auto_load_chk = check_box(&wnd, commands::CHK_AUTO_LOAD_SUBS, 298, 85, 210, auto_load);
        let avoid_sys_chk = check_box(
            &wnd,
            commands::CHK_AVOID_SYSTEM_FONTS,
            520,
            85,
            210,
            avoid_system,
        );

        let banner_lbl = gui::Label::new(
            &wnd,
            gui::LabelOpts {
                text: "",
                position: gui::dpi(16, 115),
                size: gui::dpi(928, 20),
                control_style: co::SS::LEFTNOWORDWRAP | co::SS::NOPREFIX,
                resize_behavior: (gui::Horz::Resize, gui::Vert::None),
                ..Default::default()
            },
        );

        let filter_all_btn = filter_button(&wnd, "All", 16, 96);
        let filter_loaded_btn = filter_button(&wnd, "Loaded", 118, 112);
        let filter_missing_btn = filter_button(&wnd, "Missing", 236, 112);
        let filter_failed_btn = filter_button(&wnd, "Failed", 354, 104);
        let filter_skipped_btn = filter_button(&wnd, "System", 464, 126);
        let filter_unused_btn = filter_button(&wnd, "Unused", 596, 112);
        let view_mode_btn = button(
            &wnd,
            commands::BTN_RAW_TEXT_VIEW,
            824,
            140,
            120,
            26,
            (gui::Horz::Repos, gui::Vert::None),
            false,
        );

        let result_list = gui::ListView::new(
            &wnd,
            gui::ListViewOpts {
                position: gui::dpi(16, WORKSPACE_TOP_Y),
                size: gui::dpi(928, 472),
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
                height: gui::dpi_y(472),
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
            auto_index_chk,
            auto_load_chk,
            avoid_sys_chk,
            banner_lbl,
            filter_all_btn,
            filter_loaded_btn,
            filter_missing_btn,
            filter_failed_btn,
            filter_skipped_btn,
            filter_unused_btn,
            view_mode_btn,
            result_list,
            result_edit,
            status_bar,
        };

        app.events(state, startup_inputs);
        app.wnd.run_main(None)
    }

    fn events(&self, state: Arc<Mutex<AppState>>, startup_inputs: Vec<PathBuf>) {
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
        let state_for_create = Arc::clone(&state);
        self.wnd.on().wm_create(move |_| {
            app.initialize_after_create(Arc::clone(&state_for_create), startup_inputs.clone())?;
            Ok(0)
        });

        let app = self.clone();
        let state_for_change = Arc::clone(&state);
        self.change_dir_btn.on().bn_clicked(move || {
            if let Some(folder) = app.choose_folder("Choose Font Directory")? {
                app.change_font_root(Arc::clone(&state_for_change), folder)?;
            }
            Ok(())
        });

        let app = self.clone();
        let state_for_update = Arc::clone(&state);
        self.update_btn.on().bn_clicked(move || {
            app.start_index_task(
                Arc::clone(&state_for_update),
                IndexStatus::updating(),
                make_update_task(&state_for_update),
                None,
            );
            Ok(())
        });

        let app = self.clone();
        let state_for_load = Arc::clone(&state);
        self.load_btn.on().bn_clicked(move || {
            if state_for_load.lock().unwrap().has_active_load() {
                app.start_unload(Arc::clone(&state_for_load));
            } else {
                let paths = app.choose_subtitle_files()?;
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
                && let Some(folder) = app.choose_folder("Choose Subtitle Directory")?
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
        self.bind_filter_button(&self.filter_failed_btn, &state, ResultFilter::Failed);
        self.bind_filter_button(
            &self.filter_skipped_btn,
            &state,
            ResultFilter::SystemSkipped,
        );
        self.bind_filter_button(&self.filter_unused_btn, &state, ResultFilter::Unused);

        let app = self.clone();
        let state_for_auto_index = Arc::clone(&state);
        self.auto_index_chk.on().bn_clicked(move || {
            let checked = app.auto_index_chk.is_checked();
            app.update_config_flag(&state_for_auto_index, |config| {
                config.auto_index_on_startup = checked;
            });
            Ok(())
        });

        let app = self.clone();
        let state_for_auto_load = Arc::clone(&state);
        self.auto_load_chk.on().bn_clicked(move || {
            let checked = app.auto_load_chk.is_checked();
            app.update_config_flag(&state_for_auto_load, |config| {
                config.auto_load_startup_subtitles = checked;
            });
            Ok(())
        });

        let app = self.clone();
        let state_for_avoid_sys = Arc::clone(&state);
        self.avoid_sys_chk.on().bn_clicked(move || {
            let checked = app.avoid_sys_chk.is_checked();
            app.update_config_flag(&state_for_avoid_sys, |config| {
                config.avoid_system_fonts = checked;
            });
            Ok(())
        });

        let state_for_draw = Arc::clone(&state);
        self.result_list
            .on()
            .nm_custom_draw(move |params| match params.mcd.dwDrawStage {
                co::CDDS::PREPAINT => Ok(co::CDRF::NOTIFYITEMDRAW),
                co::CDDS::ITEMPREPAINT => {
                    let row_index = params.mcd.dwItemSpec;
                    let kind = state_for_draw
                        .try_lock()
                        .ok()
                        .and_then(|state| state.displayed_rows.get(row_index).map(|row| row.kind));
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
            };
            if let Some(item_text) = item_text {
                match app.copy_to_clipboard(&item_text) {
                    Ok(()) => {
                        let mut state = state_for_dbl.lock().unwrap();
                        state.status_hint = Some(format!("Copied to clipboard: {item_text}"));
                        app.update_status_bar(&state);
                    }
                    Err(error) => {
                        app.show_message(&format!("Failed to copy to clipboard: {error}"));
                    }
                }
            }
            Ok(())
        });

        let app = self.clone();
        let state_for_drop = Arc::clone(&state);
        self.wnd.on().wm_drop_files(move |params| {
            let reject_drop = {
                let state = state_for_drop.lock().unwrap();
                state.is_busy || state.has_active_load()
            };
            if reject_drop {
                return Ok(());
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

        let auto_index = {
            let mut state = state.lock().unwrap();
            let auto_index = state.config.auto_index_on_startup;
            self.update_ui(&mut state);
            auto_index
        };

        if auto_index {
            self.start_index_task(
                Arc::clone(&state),
                IndexStatus::building(),
                make_startup_index_task(&state),
                Some(startup_inputs),
            );
        } else {
            self.start_index_task(
                Arc::clone(&state),
                IndexStatus::Inspecting,
                make_inspect_task(&state),
                Some(startup_inputs),
            );
        }

        Ok(())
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

    fn change_font_root(&self, state: Arc<Mutex<AppState>>, folder: PathBuf) -> w::AnyResult<()> {
        let task = {
            let mut state = state.lock().unwrap();
            let new_root = folder.canonicalize().unwrap_or(folder);
            let old_root = state
                .font_root
                .canonicalize()
                .unwrap_or_else(|_| state.font_root.clone());

            if paths_equal(&old_root, &new_root) {
                return Ok(());
            }

            state.font_root = new_root.clone();
            state.config.font_root = new_root.to_string_lossy().into_owned();
            state.config.save(&state.config_path)?;
            state.index_status = IndexStatus::building();
            state.load_status = LoadStatus::Idle;
            state.last_notice = None;
            state.status_hint = None;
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
            state.is_busy = true;
            self.update_ui(&mut state);
        }

        self.spawn_worker(state, task, startup_inputs);
    }

    fn start_load_inputs(&self, state: Arc<Mutex<AppState>>, inputs: Vec<PathBuf>) {
        if inputs.is_empty() {
            return;
        }

        let task = {
            let mut state = state.lock().unwrap();
            if state.is_busy {
                self.show_message("Another operation is already running.");
                return;
            }

            if state.has_active_load() {
                self.show_message("Unload the current fonts before loading another subtitle.");
                return;
            }

            if !state.index_status.is_ready() {
                let message = state.index_status.load_block_message();
                state.load_status = LoadStatus::Failed(message.clone());
                state.last_notice = Some((RowKind::Failed, message.clone()));
                self.update_ui(&mut state);
                self.show_message(&message);
                return;
            }

            state.load_status = LoadStatus::AnalyzingSubtitles;
            state.status_hint = None;
            state.is_busy = true;
            self.update_ui(&mut state);

            GuiTask::LoadSubtitleInputs {
                inputs,
                font_root: state.font_root.clone(),
                db_path: state.db_path.clone(),
                avoid_system_fonts: state.config.avoid_system_fonts,
                current_session: state.font_session.take().unwrap_or_default(),
            }
        };

        self.spawn_worker(state, task, None);
    }

    fn start_unload(&self, state: Arc<Mutex<AppState>>) {
        let task = {
            let mut state = state.lock().unwrap();
            if state.is_busy || !state.has_active_load() {
                return;
            }

            state.is_busy = true;
            state.load_status = LoadStatus::Idle;
            state.status_hint = None;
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
                    state.banner_text()
                ),
            }
        };

        match self.copy_to_clipboard(&report_text) {
            Ok(()) => {
                let mut state = state.lock().unwrap();
                state.status_hint = Some("Copied report to clipboard".to_owned());
                self.update_status_bar(&state);
            }
            Err(error) => {
                self.show_message(&format!("Failed to copy report to clipboard: {error}"));
            }
        }
    }

    fn copy_to_clipboard(&self, text: &str) -> w::SysResult<()> {
        let utf16: Vec<u8> = text
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        let hclip = self.wnd.hwnd().OpenClipboard()?;
        hclip.EmptyClipboard()?;
        hclip.SetClipboardData(co::CF::UNICODETEXT, &utf16)?;
        Ok(())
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
            self.show_message(&format!("Failed to save config:\r\n{error}"));
        }
    }

    fn spawn_worker(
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

        thread::spawn(move || {
            let mut last_emit = Instant::now() - Duration::from_secs(1);
            let event = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                worker::run_task_with_progress(task, |progress| {
                    let is_boundary = progress.processed_files == 0
                        || progress.processed_files == progress.total_files;
                    if !is_boundary && last_emit.elapsed() < Duration::from_millis(50) {
                        return;
                    }
                    last_emit = Instant::now();

                    let app_for_ui = progress_app.clone();
                    let state_for_ui = Arc::clone(&progress_state);
                    progress_dispatcher.run_ui_thread(move || {
                        let mut state = state_for_ui.lock().unwrap();
                        if state.is_busy
                            && let Some(next_status) = state.index_status.with_progress(progress)
                        {
                            state.index_status = next_status;
                            app_for_ui.update_ui(&mut state);
                        }
                        Ok(())
                    });
                })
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
        let mut auto_load = None;

        {
            let mut state = state.lock().unwrap();
            state.is_busy = false;

            match event {
                GuiEvent::IndexReady { summary } => {
                    state.index_status = IndexStatus::from_summary(&summary);
                    state.load_status = LoadStatus::Idle;
                    state.last_notice = None;

                    if let Some(inputs) = startup_inputs
                        && state.config.auto_load_startup_subtitles
                        && !inputs.is_empty()
                    {
                        auto_load = Some(inputs);
                    }
                }
                GuiEvent::IndexFailed { error } => {
                    state.index_status = IndexStatus::Failed(error.clone());
                    state.last_notice = Some((RowKind::Failed, error));
                }
                GuiEvent::IndexUnavailable { inspection } => {
                    state.index_status = match inspection {
                        FontIndexInspection::MissingMetadata
                            if !state.config.auto_index_on_startup && !state.db_path.exists() =>
                        {
                            IndexStatus::DisabledByConfig
                        }
                        inspection => IndexStatus::from_inspection(inspection),
                    };
                    state.last_notice = None;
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
                        let message = format!("Unloaded {unloaded_count} font(s)");
                        state.last_notice = Some((RowKind::Info, message.clone()));
                        let _ = self.set_report_text(&message);
                    } else {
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
                GuiEvent::Error(error) => {
                    if matches!(
                        state.index_status,
                        IndexStatus::Building { .. } | IndexStatus::Updating { .. }
                    ) {
                        state.index_status = IndexStatus::Failed(error.clone());
                    }
                    state.load_status = LoadStatus::Failed(error.clone());
                    state.last_notice = Some((RowKind::Failed, error.clone()));
                    state.font_session.get_or_insert_with(FontSession::new);
                    self.show_message(&error);
                }
            }

            self.update_ui(&mut state);
        }

        if let Some(inputs) = auto_load {
            self.start_load_inputs(state, inputs);
        }

        Ok(())
    }

    fn update_ui(&self, state: &mut AppState) {
        let _ = self.wnd.hwnd().SetWindowText(&state.window_title());

        let font_root_text = state.font_root.to_string_lossy();
        if self.font_root_edit.hwnd().GetWindowText().ok().as_deref()
            != Some(font_root_text.as_ref())
        {
            let _ = self.font_root_edit.set_text(&font_root_text);
        }

        let _ = self.banner_lbl.hwnd().SetWindowText(&state.banner_text());

        let next_rows = state.compute_rows();
        if state.displayed_rows != next_rows {
            state.displayed_rows = next_rows;
            self.sync_result_list(state);
        }

        self.sync_workspace_visibility(state.show_raw_text);
        self.update_filter_and_action_controls(state);
        self.update_progress_bar(state);
        self.update_status_bar(state);
    }

    fn sync_result_list(&self, state: &AppState) {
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

    fn update_filter_and_action_controls(&self, state: &AppState) {
        let idle = !state.is_busy;
        let has_active_load = state.has_active_load();
        let has_loaded_view = matches!(state.load_status, LoadStatus::Loaded(_));
        let loaded_count = state.loaded_font_count();

        let load_button_text = if has_active_load {
            if loaded_count > 0 {
                format!("{} ({loaded_count})", commands::BTN_UNLOAD_FONTS)
            } else {
                commands::BTN_UNLOAD_FONTS.to_owned()
            }
        } else {
            commands::BTN_LOAD_SUBTITLE_FILES.to_owned()
        };
        let _ = self.load_btn.hwnd().SetWindowText(&load_button_text);
        self.wnd.hwnd().DragAcceptFiles(idle && !has_active_load);
        self.change_dir_btn.hwnd().EnableWindow(idle);
        self.update_btn.hwnd().EnableWindow(idle);
        self.load_btn
            .hwnd()
            .EnableWindow(idle && (has_active_load || state.index_status.is_ready()));
        self.load_dir_btn
            .hwnd()
            .EnableWindow(idle && !has_active_load && state.index_status.is_ready());
        self.copy_btn.hwnd().EnableWindow(idle);
        self.view_mode_btn.hwnd().EnableWindow(idle);

        for (btn, filter, name) in [
            (&self.filter_all_btn, ResultFilter::All, "All"),
            (&self.filter_loaded_btn, ResultFilter::Loaded, "Loaded"),
            (&self.filter_missing_btn, ResultFilter::Missing, "Missing"),
            (&self.filter_failed_btn, ResultFilter::Failed, "Failed"),
            (
                &self.filter_skipped_btn,
                ResultFilter::SystemSkipped,
                "System",
            ),
            (&self.filter_unused_btn, ResultFilter::Unused, "Unused"),
        ] {
            let _ = btn
                .hwnd()
                .SetWindowText(&state.filter_button_label(filter, name));
            btn.hwnd().EnableWindow(idle && has_loaded_view);
        }

        self.auto_index_chk
            .set_check(state.config.auto_index_on_startup);
        self.auto_load_chk
            .set_check(state.config.auto_load_startup_subtitles);
        self.avoid_sys_chk
            .set_check(state.config.avoid_system_fonts);
        self.auto_index_chk.hwnd().EnableWindow(idle);
        self.auto_load_chk.hwnd().EnableWindow(idle);
        self.avoid_sys_chk.hwnd().EnableWindow(idle);
    }

    fn update_progress_bar(&self, state: &AppState) {
        if let Some((done, total)) = state.index_status.progress_bar_pos() {
            self.progress_bar.set_range(0, total);
            self.progress_bar.set_position(done);
        } else {
            self.progress_bar.set_range(0, 100);
            self.progress_bar.set_position(0);
        }

        let bar_state = if matches!(state.index_status, IndexStatus::Failed(_))
            || matches!(state.load_status, LoadStatus::Failed(_))
        {
            co::PBST::ERROR
        } else if matches!(state.load_status, LoadStatus::UnloadFailed(_))
            || matches!(
                &state.load_status,
                LoadStatus::Loaded(view)
                    if view.missing_alias_count > 0 || view.failed_total_count() > 0
            )
        {
            co::PBST::PAUSED
        } else {
            co::PBST::NORMAL
        };
        self.progress_bar.set_state(bar_state);
    }

    fn update_status_bar(&self, state: &AppState) {
        let part0 = collapse_single_line(&state.index_status.status_text());
        let part1 = match &state.status_hint {
            Some(hint) => collapse_single_line(hint),
            None => collapse_single_line(&state.load_status.status_text()),
        };
        let part2 = state.session_status_text();

        let _ = self.status_bar.parts().get(0).set_text(&part0);
        let _ = self.status_bar.parts().get(1).set_text(&part1);
        let _ = self.status_bar.parts().get(2).set_text(&part2);
    }

    fn set_report_text(&self, text: &str) -> w::SysResult<()> {
        let text = edit_multiline_text(text);
        self.result_edit.set_text(&text)
    }

    fn choose_subtitle_files(&self) -> w::AnyResult<Vec<PathBuf>> {
        let dialog = create_open_dialog()?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | co::FOS::FORCEFILESYSTEM
                | co::FOS::FILEMUSTEXIST
                | co::FOS::PATHMUSTEXIST
                | co::FOS::ALLOWMULTISELECT
                | co::FOS::NOCHANGEDIR,
        )?;
        dialog.SetTitle("Choose Subtitle Files or Archives")?;
        dialog.SetFileTypes(&[
            ("Subtitles and archives", "*.ass;*.ssa;*.zip;*.7z;*.rar"),
            ("Subtitle files", "*.ass;*.ssa"),
            ("Archive files", "*.zip;*.7z;*.rar"),
            ("All files", "*.*"),
        ])?;
        dialog.SetFileTypeIndex(1)?;

        if !dialog.Show(self.wnd.hwnd())? {
            return Ok(Vec::new());
        }

        let mut paths = Vec::new();
        for item in dialog.GetResults()?.iter()? {
            paths.push(PathBuf::from(item?.GetDisplayName(co::SIGDN::FILESYSPATH)?));
        }
        Ok(paths)
    }

    fn choose_folder(&self, title: &str) -> w::AnyResult<Option<PathBuf>> {
        let dialog = create_open_dialog()?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | co::FOS::FORCEFILESYSTEM
                | co::FOS::PICKFOLDERS
                | co::FOS::PATHMUSTEXIST
                | co::FOS::NOCHANGEDIR,
        )?;
        dialog.SetTitle(title)?;

        if !dialog.Show(self.wnd.hwnd())? {
            return Ok(None);
        }

        Ok(Some(PathBuf::from(
            dialog.GetResult()?.GetDisplayName(co::SIGDN::FILESYSPATH)?,
        )))
    }

    fn show_message(&self, message: &str) {
        let _ = self.wnd.hwnd().MessageBox(
            message,
            commands::APP_TITLE,
            co::MB::OK | co::MB::ICONINFORMATION,
        );
    }
}

fn row_colors(kind: RowKind, row_index: usize) -> (w::COLORREF, w::COLORREF) {
    let zebra = if row_index.is_multiple_of(2) {
        w::COLORREF::from_rgb(0xFF, 0xFF, 0xFF)
    } else {
        w::COLORREF::from_rgb(0xF8, 0xFA, 0xFC)
    };

    match kind {
        RowKind::Loaded => (
            w::COLORREF::from_rgb(0x0E, 0x60, 0x36),
            w::COLORREF::from_rgb(0xF1, 0xFA, 0xF5),
        ),
        RowKind::Missing => (
            w::COLORREF::from_rgb(0xB4, 0x23, 0x18),
            w::COLORREF::from_rgb(0xFF, 0xF4, 0xF3),
        ),
        RowKind::Failed => (
            w::COLORREF::from_rgb(0x9A, 0x34, 0x12),
            w::COLORREF::from_rgb(0xFF, 0xF8, 0xEB),
        ),
        RowKind::SystemSkipped => (w::COLORREF::from_rgb(0x34, 0x40, 0x54), zebra),
        RowKind::Unused => (w::COLORREF::from_rgb(0x66, 0x70, 0x85), zebra),
        RowKind::Info => (w::COLORREF::from_rgb(0x1D, 0x29, 0x39), zebra),
    }
}

fn set_window_visible(hwnd: &w::HWND, visible: bool) {
    if hwnd.IsWindowVisible() != visible {
        hwnd.ShowWindow(if visible { co::SW::SHOW } else { co::SW::HIDE });
    }
}

fn window_style() -> co::WS {
    co::WS::CAPTION
        | co::WS::SYSMENU
        | co::WS::CLIPCHILDREN
        | co::WS::BORDER
        | co::WS::VISIBLE
        | co::WS::SIZEBOX
        | co::WS::MINIMIZEBOX
        | co::WS::MAXIMIZEBOX
}

fn window_ex_style() -> co::WS_EX {
    co::WS_EX::LEFT | co::WS_EX::ACCEPTFILES
}

fn minimum_track_size() -> (i32, i32) {
    let (width, height) = gui::dpi(WINDOW_SIZE.0, WINDOW_SIZE.1);
    let client_rect = w::RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };

    w::AdjustWindowRectEx(client_rect, window_style(), false, window_ex_style())
        .map(|rect| (rect.right - rect.left, rect.bottom - rect.top))
        .unwrap_or((width, height))
}

fn label(wnd: &gui::WindowMain, text: &'static str, x: i32, y: i32, width: i32) -> gui::Label {
    gui::Label::new(
        wnd,
        gui::LabelOpts {
            text,
            position: gui::dpi(x, y),
            size: gui::dpi(width, 20),
            ..Default::default()
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn button(
    wnd: &gui::WindowMain,
    text: &'static str,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    resize_behavior: (gui::Horz, gui::Vert),
    is_default: bool,
) -> gui::Button {
    gui::Button::new(
        wnd,
        gui::ButtonOpts {
            text,
            position: gui::dpi(x, y),
            width: gui::dpi_x(width),
            height: gui::dpi_y(height),
            control_style: if is_default {
                co::BS::DEFPUSHBUTTON
            } else {
                co::BS::PUSHBUTTON
            },
            resize_behavior,
            ..Default::default()
        },
    )
}

fn filter_button(wnd: &gui::WindowMain, text: &'static str, x: i32, width: i32) -> gui::Button {
    button(
        wnd,
        text,
        x,
        140,
        width,
        26,
        (gui::Horz::None, gui::Vert::None),
        false,
    )
}

fn check_box(
    wnd: &gui::WindowMain,
    text: &'static str,
    x: i32,
    y: i32,
    width: i32,
    checked: bool,
) -> gui::CheckBox {
    gui::CheckBox::new(
        wnd,
        gui::CheckBoxOpts {
            text,
            position: gui::dpi(x, y),
            size: gui::dpi(width, 22),
            check_state: if checked {
                co::BST::CHECKED
            } else {
                co::BST::UNCHECKED
            },
            ..Default::default()
        },
    )
}

fn edit_multiline_text(text: &str) -> Cow<'_, str> {
    if !needs_edit_line_ending_normalization(text) {
        return Cow::Borrowed(text);
    }

    let mut normalized = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                normalized.push_str("\r\n");
                if matches!(chars.peek(), Some('\n')) {
                    chars.next();
                }
            }
            '\n' => normalized.push_str("\r\n"),
            _ => normalized.push(ch),
        }
    }

    Cow::Owned(normalized)
}

fn needs_edit_line_ending_normalization(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.iter().enumerate().any(|(index, byte)| match byte {
        b'\n' => index == 0 || bytes[index - 1] != b'\r',
        b'\r' => bytes.get(index + 1) != Some(&b'\n'),
        _ => false,
    })
}

fn create_open_dialog() -> w::AnyResult<w::IFileOpenDialog> {
    Ok(w::CoCreateInstance::<w::IFileOpenDialog>(
        &co::CLSID::FileOpenDialog,
        None::<&w::IUnknown>,
        co::CLSCTX::INPROC_SERVER,
    )?)
}

fn make_startup_index_task(state: &Arc<Mutex<AppState>>) -> GuiTask {
    let state = state.lock().unwrap();
    GuiTask::EnsureIndexOnStartup {
        font_root: state.font_root.clone(),
        db_path: state.db_path.clone(),
    }
}

fn make_inspect_task(state: &Arc<Mutex<AppState>>) -> GuiTask {
    let state = state.lock().unwrap();
    GuiTask::InspectIndex {
        font_root: state.font_root.clone(),
        db_path: state.db_path.clone(),
    }
}

fn make_update_task(state: &Arc<Mutex<AppState>>) -> GuiTask {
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

fn paths_equal(left: &Path, right: &Path) -> bool {
    left == right
        || left
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::{WINDOW_SIZE, edit_multiline_text, minimum_track_size, panic_message};
    use std::borrow::Cow;
    use winsafe::gui;

    #[test]
    fn panic_message_reads_common_payloads() {
        let str_payload: Box<dyn std::any::Any + Send> = Box::new("boom");
        let string_payload: Box<dyn std::any::Any + Send> = Box::new("message".to_owned());

        assert_eq!(panic_message(str_payload.as_ref()), "boom");
        assert_eq!(panic_message(string_payload.as_ref()), "message");
    }

    #[test]
    fn minimum_track_size_covers_the_client_area() {
        let (client_width, client_height) = gui::dpi(WINDOW_SIZE.0, WINDOW_SIZE.1);
        let (min_width, min_height) = minimum_track_size();

        assert!(min_width > client_width);
        assert!(min_height > client_height);
    }

    #[test]
    fn edit_multiline_text_converts_lf_to_crlf() {
        assert_eq!(edit_multiline_text("one\ntwo").as_ref(), "one\r\ntwo");
    }

    #[test]
    fn edit_multiline_text_preserves_existing_crlf() {
        assert!(matches!(
            edit_multiline_text("one\r\ntwo"),
            Cow::Borrowed("one\r\ntwo")
        ));
    }

    #[test]
    fn edit_multiline_text_converts_bare_cr_to_crlf() {
        assert_eq!(edit_multiline_text("one\rtwo").as_ref(), "one\r\ntwo");
    }
}
