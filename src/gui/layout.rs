use std::{borrow::Cow, sync::Mutex};

use winsafe::{self as w, co, gui, prelude::*};

use super::{
    commands,
    view_model::{ResultRow, RowKind},
};

pub(super) const WINDOW_SIZE: (i32, i32) = (960, 680);
pub(super) const WORKSPACE_TOP_Y: i32 = 146;

pub(super) fn row_colors(kind: RowKind, row_index: usize) -> (w::COLORREF, w::COLORREF) {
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
        RowKind::Warning => (
            w::COLORREF::from_rgb(0x59, 0x25, 0xDC),
            w::COLORREF::from_rgb(0xF4, 0xF3, 0xFF),
        ),
        RowKind::SystemSkipped => (w::COLORREF::from_rgb(0x34, 0x40, 0x54), zebra),
        #[cfg(feature = "collation")]
        RowKind::UnusedFile => (
            w::COLORREF::from_rgb(0x85, 0x4D, 0x0E),
            w::COLORREF::from_rgb(0xFE, 0xFC, 0xE8),
        ),
        RowKind::Unused => (w::COLORREF::from_rgb(0x66, 0x70, 0x85), zebra),
        RowKind::Info => (w::COLORREF::from_rgb(0x1D, 0x29, 0x39), zebra),
    }
}

pub(super) fn set_window_visible(hwnd: &w::HWND, visible: bool) {
    if hwnd.IsWindowVisible() != visible {
        hwnd.ShowWindow(if visible { co::SW::SHOW } else { co::SW::HIDE });
    }
}

pub(super) fn fit_workspace_above_status_bar(
    wnd: &gui::WindowMain,
    status_bar: &gui::StatusBar,
    result_list: &gui::ListView,
    result_edit: &gui::Edit,
    top_y: i32,
) -> w::SysResult<()> {
    let client_rc = wnd.hwnd().GetClientRect()?;
    let sb_rc = status_bar.hwnd().GetWindowRect()?;
    let sb_height = (sb_rc.bottom - sb_rc.top).max(0);
    let top = gui::dpi_y(top_y);
    let left = gui::dpi_x(16);
    let width = (client_rc.right - gui::dpi_x(32)).max(100);
    let height = (client_rc.bottom - top - sb_height - gui::dpi_y(8)).max(100);

    for hwnd in [result_list.hwnd(), result_edit.hwnd()] {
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

    let _ = result_list.cols().get(3).set_width_to_fill();
    Ok(())
}

pub(super) fn sync_result_list(
    result_list: &gui::ListView,
    row_kinds: &Mutex<Vec<RowKind>>,
    rows: &[ResultRow],
) {
    {
        let mut kinds = row_kinds.lock().unwrap();
        kinds.clear();
        kinds.extend(rows.iter().map(|row| row.kind));
    }

    result_list.set_redraw(false);
    let _ = result_list.items().delete_all();
    for row in rows {
        let _ = result_list.items().add(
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
    result_list.set_redraw(true);
    let _ = result_list.cols().get(3).set_width_to_fill();
    let _ = result_list.hwnd().InvalidateRect(None, true);
}

pub(super) fn sync_workspace_visibility(
    result_list: &gui::ListView,
    result_edit: &gui::Edit,
    view_mode_btn: &gui::Button,
    show_raw_text: bool,
) {
    set_window_visible(result_list.hwnd(), !show_raw_text);
    set_window_visible(result_edit.hwnd(), show_raw_text);
    let mode_label = if show_raw_text {
        commands::BTN_TABLE_VIEW
    } else {
        commands::BTN_RAW_TEXT_VIEW
    };
    let _ = view_mode_btn.hwnd().SetWindowText(mode_label);
}

pub(super) fn update_progress_bar(progress_bar: &gui::ProgressBar, progress: Option<(u32, u32)>) {
    if let Some((done, total)) = progress {
        progress_bar.set_range(0, total);
        progress_bar.set_position(done);
    } else {
        progress_bar.set_range(0, 100);
        progress_bar.set_position(0);
    }

    progress_bar.set_state(co::PBST::NORMAL);
}

pub(super) fn set_report_text(result_edit: &gui::Edit, text: &str) -> w::SysResult<()> {
    let text = edit_multiline_text(text);
    result_edit.set_text(&text)
}

pub(super) fn window_style() -> co::WS {
    co::WS::CAPTION
        | co::WS::SYSMENU
        | co::WS::CLIPCHILDREN
        | co::WS::BORDER
        | co::WS::VISIBLE
        | co::WS::SIZEBOX
        | co::WS::MINIMIZEBOX
        | co::WS::MAXIMIZEBOX
}

pub(super) fn window_ex_style() -> co::WS_EX {
    co::WS_EX::LEFT | co::WS_EX::ACCEPTFILES
}

pub(super) fn minimum_track_size() -> (i32, i32) {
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

pub(super) fn label(
    wnd: &gui::WindowMain,
    text: &'static str,
    x: i32,
    y: i32,
    width: i32,
) -> gui::Label {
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
pub(super) fn button(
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

pub(super) fn filter_button(
    wnd: &gui::WindowMain,
    text: &'static str,
    x: i32,
    width: i32,
) -> gui::Button {
    filter_button_at(wnd, text, x, 114, width)
}

pub(super) fn filter_button_at(
    wnd: &gui::WindowMain,
    text: &'static str,
    x: i32,
    y: i32,
    width: i32,
) -> gui::Button {
    button(
        wnd,
        text,
        x,
        y,
        width,
        26,
        (gui::Horz::None, gui::Vert::None),
        false,
    )
}

pub(super) fn check_box(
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

pub(super) fn edit_multiline_text(text: &str) -> Cow<'_, str> {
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

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use winsafe::gui;

    use super::{WINDOW_SIZE, edit_multiline_text, minimum_track_size};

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
