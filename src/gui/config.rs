use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiConfig {
    pub font_root: String,
    pub avoid_system_fonts: bool,
    pub check_missing_glyphs: bool,
    pub skip_zero_duration_lines: bool,
}

impl Default for GuiConfig {
    fn default() -> Self {
        Self {
            font_root: String::new(),
            avoid_system_fonts: true,
            check_missing_glyphs: true,
            skip_zero_duration_lines: true,
        }
    }
}

impl GuiConfig {
    pub fn load(config_path: &Path) -> Result<Self> {
        if !config_path.exists() {
            return Ok(Self::default());
        }

        let content = fs::read_to_string(config_path)
            .with_context(|| format!("failed to read config {}", config_path.display()))?;
        toml::from_str(&content)
            .with_context(|| format!("failed to parse config {}", config_path.display()))
    }

    pub fn save(&self, config_path: &Path) -> Result<()> {
        let content = toml::to_string_pretty(self).context("failed to serialize GUI config")?;
        let parent = config_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut temp = NamedTempFile::new_in(parent).with_context(|| {
            format!(
                "failed to create temporary config file in {}",
                parent.display()
            )
        })?;
        temp.write_all(content.as_bytes()).with_context(|| {
            format!(
                "failed to write temporary config for {}",
                config_path.display()
            )
        })?;
        temp.as_file().sync_all().with_context(|| {
            format!(
                "failed to flush temporary config for {}",
                config_path.display()
            )
        })?;
        temp.persist(config_path)
            .map_err(|err| err.error)
            .with_context(|| format!("failed to persist config {}", config_path.display()))?;
        Ok(())
    }

    pub fn resolved_font_root(&self, exe_dir: &Path) -> PathBuf {
        let trimmed = self.font_root.trim();
        if trimmed.is_empty() {
            exe_dir.to_path_buf()
        } else {
            let path = PathBuf::from(trimmed);
            if path.is_relative() {
                exe_dir.join(path)
            } else {
                path
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_persists_atomically_and_resolves_relative_font_root_against_exe_dir() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let config_path = temp_dir.path().join("SubFontLoader.toml");
        let cfg = GuiConfig {
            font_root: "fonts\\custom".to_owned(),
            avoid_system_fonts: false,
            check_missing_glyphs: true,
            skip_zero_duration_lines: false,
        };
        cfg.save(&config_path)?;

        let loaded = GuiConfig::load(&config_path)?;
        assert_eq!(loaded.font_root, "fonts\\custom");
        assert!(!loaded.avoid_system_fonts);
        assert_eq!(
            loaded.resolved_font_root(Path::new("D:\\Portable\\SubFontLoader")),
            PathBuf::from("D:\\Portable\\SubFontLoader").join("fonts\\custom")
        );
        assert_eq!(
            GuiConfig::default().resolved_font_root(Path::new("D:\\Portable\\SubFontLoader")),
            PathBuf::from("D:\\Portable\\SubFontLoader")
        );
        Ok(())
    }
}
