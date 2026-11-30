#![allow(non_snake_case)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    match sub_font_loader::gui::collation::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            sub_font_loader::gui::collation::show_startup_error(&format!("{error:#}"));
            std::process::ExitCode::FAILURE
        }
    }
}
