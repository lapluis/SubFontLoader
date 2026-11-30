use winsafe::{self as w, co, gui, prelude::*};

use super::{
    super::{
        commands,
        layout::{self, edit_multiline_text, set_window_visible},
        state::{AppState, IndexStatus, LoadStatus},
        view_model::{ResultFilter, collapse_single_line},
    },
    MainWindow,
};

impl MainWindow {
    pub(super) fn fit_workspace_above_status_bar(&self) -> w::SysResult<()> {
        let client_rc = self.wnd.hwnd().GetClientRect()?;
        let sb_rc = self.status_bar.hwnd().GetWindowRect()?;
        let sb_height = (sb_rc.bottom - sb_rc.top).max(0);
        let top = gui::dpi_y(layout::WORKSPACE_TOP_Y);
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

    pub(super) fn update_ui(&self, state: &mut AppState) {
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
            (
                &self.filter_warnings_btn,
                ResultFilter::Warnings,
                "Warnings",
            ),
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
        self.check_glyphs_chk
            .set_check(state.config.check_missing_glyphs);
        self.auto_index_chk.hwnd().EnableWindow(idle);
        self.auto_load_chk.hwnd().EnableWindow(idle);
        self.avoid_sys_chk.hwnd().EnableWindow(idle);
        self.check_glyphs_chk.hwnd().EnableWindow(idle);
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

    pub(super) fn update_status_bar(&self, state: &AppState) {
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

    pub(super) fn set_report_text(&self, text: &str) -> w::SysResult<()> {
        let text = edit_multiline_text(text);
        self.result_edit.set_text(&text)
    }
}
