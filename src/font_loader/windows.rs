use std::{collections::BTreeSet, os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};

use anyhow::{Result, bail};
use windows_sys::Win32::{
    Foundation::{LPARAM, WPARAM},
    Graphics::Gdi::{
        AddFontResourceW, DEFAULT_CHARSET, EnumFontFamiliesExW, GetDC, HDC, LOGFONTW, ReleaseDC,
        RemoveFontResourceW, TEXTMETRICW,
    },
    UI::WindowsAndMessaging::{HWND_BROADCAST, SendNotifyMessageW, WM_FONTCHANGE},
};

fn to_wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn add_font_resource(path: &Path) -> Result<i32> {
    let wide = to_wide_path(path);
    let count = unsafe { AddFontResourceW(wide.as_ptr()) };

    if count == 0 {
        bail!("failed to add font resource: {}", path.display());
    }

    Ok(count)
}

pub fn remove_font_resource(path: &Path) -> Result<()> {
    let wide = to_wide_path(path);
    let removed = unsafe { RemoveFontResourceW(wide.as_ptr()) };

    if removed == 0 {
        bail!("failed to remove font resource: {}", path.display());
    }

    Ok(())
}

pub fn broadcast_font_change() -> Result<()> {
    let sent =
        unsafe { SendNotifyMessageW(HWND_BROADCAST, WM_FONTCHANGE, 0 as WPARAM, 0 as LPARAM) };

    if sent == 0 {
        bail!("failed to broadcast font-change notification");
    }

    Ok(())
}

pub fn enumerate_font_families(include_vertical: bool) -> Result<BTreeSet<String>> {
    let dc = ScreenDeviceContext::get()?;
    let query = LOGFONTW {
        lfCharSet: DEFAULT_CHARSET,
        ..Default::default()
    };

    let mut collector = FontFamilyCollector {
        families: BTreeSet::new(),
        include_vertical,
    };

    unsafe {
        EnumFontFamiliesExW(
            dc.hdc,
            &query,
            Some(collect_font_family),
            &mut collector as *mut FontFamilyCollector as LPARAM,
            0,
        );
    }

    if collector.families.is_empty() {
        bail!("Windows did not return any visible font families");
    }

    Ok(collector.families)
}

struct ScreenDeviceContext {
    hdc: HDC,
}

impl ScreenDeviceContext {
    fn get() -> Result<Self> {
        let hdc = unsafe { GetDC(null_mut()) };

        if hdc.is_null() {
            bail!("failed to get the screen device context");
        }

        Ok(Self { hdc })
    }
}

impl Drop for ScreenDeviceContext {
    fn drop(&mut self) {
        unsafe {
            ReleaseDC(null_mut(), self.hdc);
        }
    }
}

struct FontFamilyCollector {
    families: BTreeSet<String>,
    include_vertical: bool,
}

unsafe extern "system" fn collect_font_family(
    log_font: *const LOGFONTW,
    _text_metric: *const TEXTMETRICW,
    _font_type: u32,
    lparam: LPARAM,
) -> i32 {
    if log_font.is_null() || lparam == 0 {
        return 1;
    }

    let collector = unsafe { &mut *(lparam as *mut FontFamilyCollector) };
    let face_name = wide_z_to_string(unsafe { &(*log_font).lfFaceName });

    if face_name.is_empty() {
        return 1;
    }

    if !collector.include_vertical && face_name.starts_with('@') {
        return 1;
    }

    collector.families.insert(face_name);
    1
}

fn wide_z_to_string(value: &[u16]) -> String {
    let end = value
        .iter()
        .position(|character| *character == 0)
        .unwrap_or(value.len());

    String::from_utf16_lossy(&value[..end])
}
