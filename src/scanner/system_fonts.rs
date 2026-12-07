use std::{
    collections::HashSet,
    env,
    path::{Path, PathBuf},
};

use winsafe::{self as w, co};

use super::{discover_fonts_lossy, is_supported_font};

pub fn discover_system_font_paths() -> Vec<PathBuf> {
    let mut seen_paths = HashSet::<String>::new();
    let mut candidate_paths = Vec::<PathBuf>::new();

    for root in system_font_roots() {
        if !root.is_dir() {
            continue;
        }
        let (fonts, _warnings) = discover_fonts_lossy(&root, true);
        for path in fonts {
            let key = path.to_string_lossy().to_lowercase();
            if seen_paths.insert(key) {
                candidate_paths.push(path);
            }
        }
    }

    for reg_path in enumerate_registry_font_paths() {
        if is_supported_font(&reg_path) && reg_path.is_file() {
            let key = reg_path.to_string_lossy().to_lowercase();
            if seen_paths.insert(key) {
                candidate_paths.push(reg_path);
            }
        }
    }

    candidate_paths
}

fn system_font_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();

    if let Some(windir) = env::var_os("WINDIR") {
        roots.push(PathBuf::from(windir).join("Fonts"));
    }

    if let Some(local_app_data) = env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local_app_data).join("Microsoft\\Windows\\Fonts"));
    }

    roots
}

fn enumerate_registry_font_paths() -> Vec<PathBuf> {
    const SUBKEY: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Fonts";
    let mut results = Vec::new();

    let system_dir = env::var_os("WINDIR").map(|w| PathBuf::from(w).join("Fonts"));
    let user_dir =
        env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Microsoft\\Windows\\Fonts"));

    read_registry_hive(
        &w::HKEY::LOCAL_MACHINE,
        SUBKEY,
        system_dir.as_deref(),
        &mut results,
    );
    read_registry_hive(
        &w::HKEY::CURRENT_USER,
        SUBKEY,
        user_dir.as_deref(),
        &mut results,
    );

    results
}

fn read_registry_hive(
    hive: &w::HKEY,
    subkey: &str,
    default_dir: Option<&Path>,
    out: &mut Vec<PathBuf>,
) {
    let Ok(hkey) = hive.RegOpenKeyEx(Some(subkey), co::REG_OPTION::default(), co::KEY::READ) else {
        return;
    };
    let Ok(iter) = hkey.RegEnumValue() else {
        return;
    };

    for entry in iter.flatten() {
        let (val_name, reg_type) = entry;
        if reg_type != co::REG::SZ && reg_type != co::REG::EXPAND_SZ {
            continue;
        }
        let Ok(reg_val) = hkey.RegGetValue(
            None,
            Some(&val_name),
            co::RRF::RT_REG_SZ | co::RRF::RT_REG_EXPAND_SZ,
        ) else {
            continue;
        };
        let raw_path = match reg_val {
            w::RegistryValue::Sz(s) | w::RegistryValue::ExpandSz(s) => s,
            _ => continue,
        };
        let trimmed = raw_path.trim_matches('\0').trim();
        if trimmed.is_empty() {
            continue;
        }
        let path = if trimmed.contains('\\') || trimmed.contains('/') {
            PathBuf::from(trimmed)
        } else if let Some(dir) = default_dir {
            dir.join(trimmed)
        } else {
            continue;
        };
        out.push(path);
    }
}
