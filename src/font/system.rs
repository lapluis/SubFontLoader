use std::{collections::HashSet, env, path::PathBuf, sync::OnceLock};

use crate::{
    discover,
    font::{analyze_font_file, index::normalize_font_name},
};

static SYSTEM_FONT_ALIASES: OnceLock<HashSet<String>> = OnceLock::new();

pub fn cached_system_font_aliases() -> &'static HashSet<String> {
    SYSTEM_FONT_ALIASES.get_or_init(build_system_font_aliases)
}

fn build_system_font_aliases() -> HashSet<String> {
    let mut aliases = HashSet::new();

    for root in system_font_roots() {
        if !root.is_dir() {
            continue;
        }

        let (fonts, _warnings) = discover::discover_fonts_lossy(&root, true);
        for font_path in fonts {
            if let Ok(analysis) = analyze_font_file(&font_path) {
                for face in analysis.faces {
                    for alias in face.aliases {
                        let normalized = normalize_font_name(&alias.value);
                        if !normalized.is_empty() {
                            aliases.insert(normalized);
                        }
                    }
                }
            }
        }
    }

    aliases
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
