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
    worker::{self, GuiEvent, GuiTask},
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
    let state = Arc::new(Mutex::new(AppState::new(config, config_path, exe_dir)));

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
    progress_bar: gui::ProgressBar,
    auto_index_chk: gui::CheckBox,
    auto_load_chk: gui::CheckBox,
    avoid_sys_chk: gui::CheckBox,
    result_edit: gui::Edit,
    status_edit: gui::Edit,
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
            size: gui::dpi(WINDOW_SIZE.0, WINDOW_SIZE.1),
            style: window_style(),
            ex_style: window_ex_style(),
            ..Default::default()
        });

        let font_root_edit = gui::Edit::new(
            &wnd,
            gui::EditOpts {
                position: gui::dpi(12, 13),
                width: gui::dpi_x(688),
                height: gui::dpi_y(24),
                control_style: co::ES::AUTOHSCROLL | co::ES::READONLY | co::ES::NOHIDESEL,
                resize_behavior: (gui::Horz::Resize, gui::Vert::None),
                ..Default::default()
            },
        );
        let change_dir_btn = button(
            &wnd,
            commands::BTN_CHANGE_FONT_DIR,
            712,
            12,
            160,
            (gui::Horz::Repos, gui::Vert::None),
        );
        let update_btn = button(
            &wnd,
            commands::BTN_UPDATE_INDEX,
            12,
            46,
            120,
            (gui::Horz::None, gui::Vert::None),
        );
        let load_btn = button(
            &wnd,
            commands::BTN_LOAD_SUBTITLE_FILES,
            144,
            46,
            150,
            (gui::Horz::None, gui::Vert::None),
        );
        let load_dir_btn = button(
            &wnd,
            commands::BTN_LOAD_SUBTITLE_DIR,
            306,
            46,
            145,
            (gui::Horz::None, gui::Vert::None),
        );
        let progress_bar = gui::ProgressBar::new(
            &wnd,
            gui::ProgressBarOpts {
                position: gui::dpi(464, 48),
                size: gui::dpi(408, 22),
                resize_behavior: (gui::Horz::Resize, gui::Vert::None),
                ..Default::default()
            },
        );
        let auto_index_chk = check_box(&wnd, commands::CHK_AUTO_INDEX, 12, 80, 190, auto_index);
        let auto_load_chk = check_box(&wnd, commands::CHK_AUTO_LOAD_SUBS, 214, 80, 220, auto_load);
        let avoid_sys_chk = check_box(
            &wnd,
            commands::CHK_AVOID_SYSTEM_FONTS,
            446,
            80,
            220,
            avoid_system,
        );
        let result_edit = gui::Edit::new(
            &wnd,
            gui::EditOpts {
                position: gui::dpi(12, 110),
                width: gui::dpi_x(860),
                height: gui::dpi_y(427),
                control_style: co::ES::MULTILINE
                    | co::ES::AUTOVSCROLL
                    | co::ES::AUTOHSCROLL
                    | co::ES::READONLY
                    | co::ES::WANTRETURN
                    | co::ES::NOHIDESEL,
                window_style: co::WS::CHILD
                    | co::WS::GROUP
                    | co::WS::TABSTOP
                    | co::WS::VISIBLE
                    | co::WS::VSCROLL
                    | co::WS::HSCROLL,
                resize_behavior: (gui::Horz::Resize, gui::Vert::Resize),
                ..Default::default()
            },
        );
        let status_edit = gui::Edit::new(
            &wnd,
            gui::EditOpts {
                position: gui::dpi(12, 550),
                width: gui::dpi_x(860),
                height: gui::dpi_y(70),
                control_style: co::ES::MULTILINE
                    | co::ES::AUTOVSCROLL
                    | co::ES::READONLY
                    | co::ES::NOHIDESEL,
                window_style: co::WS::CHILD
                    | co::WS::GROUP
                    | co::WS::TABSTOP
                    | co::WS::VISIBLE
                    | co::WS::VSCROLL,
                resize_behavior: (gui::Horz::Resize, gui::Vert::Repos),
                ..Default::default()
            },
        );

        let app = Self {
            wnd,
            font_root_edit,
            change_dir_btn,
            update_btn,
            load_btn,
            load_dir_btn,
            progress_bar,
            auto_index_chk,
            auto_load_chk,
            avoid_sys_chk,
            result_edit,
            status_edit,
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

    fn initialize_after_create(
        &self,
        state: Arc<Mutex<AppState>>,
        startup_inputs: Vec<PathBuf>,
    ) -> w::AnyResult<()> {
        self.wnd.hwnd().DragAcceptFiles(true);
        self.set_report_text("")?;

        let auto_index = state.lock().unwrap().config.auto_index_on_startup;
        self.update_ui(&state.lock().unwrap());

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
            state.is_busy = true;
            let _ = self.set_report_text("");

            GuiTask::SwitchFontRoot {
                old_session: state.font_session.take().unwrap_or_default(),
                font_root: new_root,
                db_path: state.db_path.clone(),
            }
        };

        self.update_ui(&state.lock().unwrap());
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
            state.is_busy = true;
            self.update_ui(&state);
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
                self.update_ui(&state);
                self.show_message(&message);
                return;
            }

            state.load_status = LoadStatus::AnalyzingSubtitles;
            state.is_busy = true;
            self.update_ui(&state);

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
            self.update_ui(&state);

            GuiTask::UnloadFonts {
                session: state.font_session.take().unwrap_or_default(),
            }
        };

        self.spawn_worker(state, task, None);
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
            self.update_ui(&state);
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
                            app_for_ui.update_ui(&state);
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

                    if let Some(inputs) = startup_inputs
                        && state.config.auto_load_startup_subtitles
                        && !inputs.is_empty()
                    {
                        auto_load = Some(inputs);
                    }
                }
                GuiEvent::IndexFailed { error } => {
                    state.index_status = IndexStatus::Failed(error);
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
                    if let Some(error) = unload_error {
                        report.push_str(&format!("\r\nUnload error: {error}"));
                    }

                    if remaining > 0 {
                        let message = format!(
                            "{remaining} font(s) could not be unloaded; press Unload Fonts to retry"
                        );
                        state.load_status = LoadStatus::UnloadFailed(message.clone());
                        report.push_str(&format!("\r\n{message}"));
                    } else {
                        state.load_status = LoadStatus::Idle;
                    }

                    let _ = self.set_report_text(&report);
                }
                GuiEvent::FontsLoaded { view, session } => {
                    let rendered = view.render_text();
                    state.font_session = Some(session);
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
                        let _ = self.set_report_text(&format!("Unloaded fonts: {unloaded_count}"));
                    } else {
                        let message = format!(
                            "{remaining} font(s) could not be unloaded; press Unload Fonts to retry"
                        );
                        state.load_status = LoadStatus::UnloadFailed(message.clone());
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
                    state.font_session.get_or_insert_with(FontSession::new);
                    self.show_message(&error);
                }
            }

            self.update_ui(&state);
        }

        if let Some(inputs) = auto_load {
            self.start_load_inputs(state, inputs);
        }

        Ok(())
    }

    fn update_ui(&self, state: &AppState) {
        let _ = self
            .font_root_edit
            .set_text(&state.font_root.to_string_lossy());
        let _ = self.status_edit.set_text(&format!(
            "{}\r\n{}\r\nLoaded session fonts: {}\r\nExecutable directory: {}\r\nConfig: auto_index_on_startup={}, auto_load_startup_subtitles={}, avoid_system_fonts={}",
            state.index_status.status_text(),
            state.load_status.status_text(),
            state.loaded_font_count(),
            state.exe_dir.display(),
            state.config.auto_index_on_startup,
            state.config.auto_load_startup_subtitles,
            state.config.avoid_system_fonts,
        ));

        let idle = !state.is_busy;
        let has_active_load = state.has_active_load();
        let load_button_text = if has_active_load {
            commands::BTN_UNLOAD_FONTS
        } else {
            commands::BTN_LOAD_SUBTITLE_FILES
        };
        let _ = self.load_btn.hwnd().SetWindowText(load_button_text);
        self.wnd.hwnd().DragAcceptFiles(idle && !has_active_load);
        self.change_dir_btn.hwnd().EnableWindow(idle);
        self.update_btn.hwnd().EnableWindow(idle);
        self.load_btn
            .hwnd()
            .EnableWindow(idle && (has_active_load || state.index_status.is_ready()));
        self.load_dir_btn
            .hwnd()
            .EnableWindow(idle && !has_active_load && state.index_status.is_ready());

        self.auto_index_chk
            .set_check(state.config.auto_index_on_startup);
        self.auto_load_chk
            .set_check(state.config.auto_load_startup_subtitles);
        self.avoid_sys_chk
            .set_check(state.config.avoid_system_fonts);
        self.auto_index_chk.hwnd().EnableWindow(idle);
        self.auto_load_chk.hwnd().EnableWindow(idle);
        self.avoid_sys_chk.hwnd().EnableWindow(idle);

        if let Some((done, total)) = state.index_status.progress_bar_pos() {
            self.progress_bar.set_range(0, total);
            self.progress_bar.set_position(done);
        } else {
            self.progress_bar.set_range(0, 100);
            self.progress_bar.set_position(0);
        }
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

const WINDOW_SIZE: (i32, i32) = (900, 650);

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

fn button(
    wnd: &gui::WindowMain,
    text: &'static str,
    x: i32,
    y: i32,
    width: i32,
    resize_behavior: (gui::Horz, gui::Vert),
) -> gui::Button {
    gui::Button::new(
        wnd,
        gui::ButtonOpts {
            text,
            position: gui::dpi(x, y),
            width: gui::dpi_x(width),
            height: gui::dpi_y(26),
            resize_behavior,
            ..Default::default()
        },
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
