use winsafe::{self as w, prelude::*};

use super::{
    super::{
        commands, layout,
        state::{AppState, LoadStatus},
        view_model::{ResultFilter, collapse_single_line, display_path},
    },
    MainWindow,
};

impl MainWindow {
    pub(super) fn fit_workspace_above_status_bar(&self) -> w::SysResult<()> {
        layout::fit_workspace_above_status_bar(
            &self.wnd,
            &self.status_bar,
            &self.result_list,
            &self.result_edit,
            layout::WORKSPACE_TOP_Y,
        )
    }

    pub(super) fn update_ui(&self, state: &mut AppState) {
        let _ = self.wnd.hwnd().SetWindowText(&state.window_title());

        let font_root_text = display_path(&state.font_root);
        if self.font_root_edit.hwnd().GetWindowText().ok().as_deref()
            != Some(font_root_text.as_str())
        {
            let _ = self.font_root_edit.set_text(&font_root_text);
        }

        let next_rows = state.compute_rows();
        if state.displayed_rows != next_rows {
            state.displayed_rows = next_rows;
            layout::sync_result_list(&self.result_list, &self.row_kinds, &state.displayed_rows);
        }

        layout::sync_workspace_visibility(
            &self.result_list,
            &self.result_edit,
            &self.view_mode_btn,
            state.show_raw_text,
        );
        self.update_filter_and_action_controls(state);
        layout::update_progress_bar(&self.progress_bar, state.progress);
        self.update_status_bar(state);
    }

    fn update_filter_and_action_controls(&self, state: &AppState) {
        let idle = !state.is_busy;
        let has_active_load = state.has_active_load();
        let has_loaded_view = matches!(state.load_status, LoadStatus::Loaded(_));
        let loaded_count = state.loaded_font_count();

        let load_button_text = if has_active_load {
            format!("{} ({loaded_count})", commands::BTN_UNLOAD_FONTS)
        } else {
            commands::BTN_LOAD_SUBTITLE_FILES.to_owned()
        };
        let _ = self.load_btn.hwnd().SetWindowText(&load_button_text);
        self.wnd.hwnd().DragAcceptFiles(idle);
        self.change_dir_btn.hwnd().EnableWindow(idle);
        self.update_btn
            .hwnd()
            .EnableWindow(idle && !has_active_load);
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

        self.avoid_sys_chk
            .set_check(state.config.avoid_system_fonts);
        self.check_glyphs_chk
            .set_check(state.config.check_missing_glyphs);
        self.skip_zero_chk
            .set_check(state.config.skip_zero_duration_lines);
        self.avoid_sys_chk.hwnd().EnableWindow(idle);
        self.check_glyphs_chk.hwnd().EnableWindow(idle);
        self.skip_zero_chk.hwnd().EnableWindow(idle);
    }

    pub(super) fn update_status_bar(&self, state: &AppState) {
        let part0 = collapse_single_line(&state.index_status.status_text());
        let part1 = collapse_single_line(&state.load_status_bar_text());
        let part2 = state.session_status_text();

        let _ = self.status_bar.parts().get(0).set_text(&part0);
        let _ = self.status_bar.parts().get(1).set_text(&part1);
        let _ = self.status_bar.parts().get(2).set_text(&part2);
    }

    pub(super) fn set_report_text(&self, text: &str) -> w::SysResult<()> {
        layout::set_report_text(&self.result_edit, text)
    }
}
