use std::path::PathBuf;

use winsafe::{self as w, co, prelude::*};

use super::commands;

pub(super) fn choose_subtitle_files(owner: &w::HWND) -> w::AnyResult<Vec<PathBuf>> {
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

    if !dialog.Show(owner)? {
        return Ok(Vec::new());
    }

    let mut paths = Vec::new();
    for item in dialog.GetResults()?.iter()? {
        paths.push(PathBuf::from(item?.GetDisplayName(co::SIGDN::FILESYSPATH)?));
    }
    Ok(paths)
}

pub(super) fn choose_folder(owner: &w::HWND, title: &str) -> w::AnyResult<Option<PathBuf>> {
    let dialog = create_open_dialog()?;
    dialog.SetOptions(
        dialog.GetOptions()?
            | co::FOS::FORCEFILESYSTEM
            | co::FOS::PICKFOLDERS
            | co::FOS::PATHMUSTEXIST
            | co::FOS::NOCHANGEDIR,
    )?;
    dialog.SetTitle(title)?;

    if !dialog.Show(owner)? {
        return Ok(None);
    }

    Ok(Some(PathBuf::from(
        dialog.GetResult()?.GetDisplayName(co::SIGDN::FILESYSPATH)?,
    )))
}

pub(super) fn copy_to_clipboard(owner: &w::HWND, text: &str) -> w::SysResult<()> {
    let utf16: Vec<u8> = text
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    let hclip = owner.OpenClipboard()?;
    hclip.EmptyClipboard()?;
    hclip.SetClipboardData(co::CF::UNICODETEXT, &utf16)?;
    Ok(())
}

#[cfg(feature = "collation")]
pub(super) fn choose_collation_files(owner: &w::HWND) -> w::AnyResult<Vec<PathBuf>> {
    let dialog = create_open_dialog()?;
    dialog.SetOptions(
        dialog.GetOptions()?
            | co::FOS::FORCEFILESYSTEM
            | co::FOS::FILEMUSTEXIST
            | co::FOS::PATHMUSTEXIST
            | co::FOS::ALLOWMULTISELECT
            | co::FOS::NOCHANGEDIR,
    )?;
    dialog.SetTitle("Choose Subtitles, Fonts, or Archives")?;
    dialog.SetFileTypes(&[
        (
            "Subtitles, fonts, and archives",
            "*.ass;*.ssa;*.ttf;*.otf;*.ttc;*.otc;*.zip;*.7z;*.rar",
        ),
        ("Subtitle files", "*.ass;*.ssa"),
        ("Font files", "*.ttf;*.otf;*.ttc;*.otc"),
        ("Archive files", "*.zip;*.7z;*.rar"),
        ("All files", "*.*"),
    ])?;
    dialog.SetFileTypeIndex(1)?;

    if !dialog.Show(owner)? {
        return Ok(Vec::new());
    }

    let mut paths = Vec::new();
    for item in dialog.GetResults()?.iter()? {
        paths.push(PathBuf::from(item?.GetDisplayName(co::SIGDN::FILESYSPATH)?));
    }
    Ok(paths)
}

pub(super) fn show_message(owner: &w::HWND, message: &str) {
    let _ = owner.MessageBox(
        message,
        commands::APP_TITLE,
        co::MB::OK | co::MB::ICONINFORMATION,
    );
}

#[cfg(feature = "collation")]
pub(super) fn show_message_with_title(owner: &w::HWND, title: &str, message: &str) {
    let _ = owner.MessageBox(message, title, co::MB::OK | co::MB::ICONINFORMATION);
}

fn create_open_dialog() -> w::AnyResult<w::IFileOpenDialog> {
    Ok(w::CoCreateInstance::<w::IFileOpenDialog>(
        &co::CLSID::FileOpenDialog,
        None::<&w::IUnknown>,
        co::CLSCTX::INPROC_SERVER,
    )?)
}
