use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use tempfile::NamedTempFile;

#[derive(Debug, Clone, PartialEq, Eq)]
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
        parse_config_toml(&content)
            .with_context(|| format!("failed to parse config {}", config_path.display()))
    }

    pub fn save(&self, config_path: &Path) -> Result<()> {
        let content = serialize_config_toml(self);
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

fn serialize_config_toml(config: &GuiConfig) -> String {
    let mut out = String::with_capacity(160 + config.font_root.len());
    out.push_str("font_root = ");
    write_toml_basic_string(&mut out, &config.font_root);
    out.push('\n');
    out.push_str("avoid_system_fonts = ");
    out.push_str(if config.avoid_system_fonts {
        "true\n"
    } else {
        "false\n"
    });
    out.push_str("check_missing_glyphs = ");
    out.push_str(if config.check_missing_glyphs {
        "true\n"
    } else {
        "false\n"
    });
    out.push_str("skip_zero_duration_lines = ");
    out.push_str(if config.skip_zero_duration_lines {
        "true\n"
    } else {
        "false\n"
    });
    out
}

fn write_toml_basic_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\u{0008}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{000C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if c <= '\u{001F}' || c == '\u{007F}' => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn parse_config_toml(content: &str) -> Result<GuiConfig> {
    let mut config = GuiConfig::default();
    let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    let mut in_unknown_section = false;
    let mut seen_keys = [false; 4];

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        if is_toml_table_header(line) {
            in_unknown_section = true;
            continue;
        }
        if in_unknown_section {
            continue;
        }

        let Some((raw_key, raw_value)) = split_key_value(line) else {
            bail!("line {line_no}: expected 'key = value'");
        };
        let key = parse_toml_key(raw_key)
            .with_context(|| format!("line {line_no}: invalid key '{raw_key}'"))?;
        let value = raw_value.trim();

        match key.as_str() {
            "font_root" => {
                if std::mem::replace(&mut seen_keys[0], true) {
                    bail!("line {line_no}: duplicate key 'font_root'");
                }
                config.font_root = parse_toml_string(value)
                    .with_context(|| format!("line {line_no}: invalid string for 'font_root'"))?;
            }
            "avoid_system_fonts" => {
                if std::mem::replace(&mut seen_keys[1], true) {
                    bail!("line {line_no}: duplicate key 'avoid_system_fonts'");
                }
                config.avoid_system_fonts = parse_toml_bool(value).with_context(|| {
                    format!("line {line_no}: invalid boolean for 'avoid_system_fonts'")
                })?;
            }
            "check_missing_glyphs" => {
                if std::mem::replace(&mut seen_keys[2], true) {
                    bail!("line {line_no}: duplicate key 'check_missing_glyphs'");
                }
                config.check_missing_glyphs = parse_toml_bool(value).with_context(|| {
                    format!("line {line_no}: invalid boolean for 'check_missing_glyphs'")
                })?;
            }
            "skip_zero_duration_lines" => {
                if std::mem::replace(&mut seen_keys[3], true) {
                    bail!("line {line_no}: duplicate key 'skip_zero_duration_lines'");
                }
                config.skip_zero_duration_lines = parse_toml_bool(value).with_context(|| {
                    format!("line {line_no}: invalid boolean for 'skip_zero_duration_lines'")
                })?;
            }
            _ => {
                // Ignore unknown keys to remain compatible with #[serde(default)] behavior.
            }
        }
    }

    Ok(config)
}

fn is_toml_table_header(line: &str) -> bool {
    let header = strip_inline_comment(line).trim();
    header.starts_with('[') && header.ends_with(']') && header.len() >= 3
}

fn split_key_value(line: &str) -> Option<(&str, &str)> {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    for (idx, ch) in line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '=' => return Some((line[..idx].trim(), &line[idx + 1..])),
                _ => {}
            }
        }
    }

    None
}

fn parse_toml_key(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("empty key");
    }
    if trimmed.starts_with('"') || trimmed.starts_with('\'') {
        parse_toml_string(trimmed)
    } else {
        Ok(trimmed.to_owned())
    }
}

fn parse_toml_bool(raw: &str) -> Result<bool> {
    let token = strip_inline_comment(raw).trim();
    match token {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => bail!("expected 'true' or 'false', got '{token}'"),
    }
}

fn strip_inline_comment(raw: &str) -> &str {
    raw.split_once('#').map_or(raw, |(head, _)| head)
}

fn parse_toml_string(raw: &str) -> Result<String> {
    if let Some(rest) = raw.strip_prefix('"') {
        return parse_basic_string(rest);
    }
    if let Some(rest) = raw.strip_prefix('\'') {
        return parse_literal_string(rest);
    }
    bail!("string value must be quoted with '\"' or '\\''")
}

fn parse_literal_string(rest: &str) -> Result<String> {
    let Some((inner, trailing)) = rest.split_once('\'') else {
        bail!("unterminated single-quoted string");
    };
    ensure_only_whitespace_or_comment(trailing)?;
    Ok(inner.to_owned())
}

fn parse_basic_string(rest: &str) -> Result<String> {
    let mut out = String::with_capacity(rest.len());
    let mut chars = rest.chars();

    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                ensure_only_whitespace_or_comment(chars.as_str())?;
                return Ok(out);
            }
            '\\' => {
                let esc = chars
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("unterminated escape sequence"))?;
                match esc {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    'b' => out.push('\u{0008}'),
                    't' => out.push('\t'),
                    'n' => out.push('\n'),
                    'f' => out.push('\u{000C}'),
                    'r' => out.push('\r'),
                    'u' => out.push(parse_unicode_escape(&mut chars, 4)?),
                    'U' => out.push(parse_unicode_escape(&mut chars, 8)?),
                    other => bail!("unsupported escape sequence '\\{other}'"),
                }
            }
            c => out.push(c),
        }
    }

    bail!("unterminated double-quoted string")
}

fn parse_unicode_escape(chars: &mut std::str::Chars<'_>, digits: usize) -> Result<char> {
    let mut hex = String::with_capacity(digits);
    for _ in 0..digits {
        let Some(ch) = chars.next() else {
            bail!("incomplete unicode escape sequence");
        };
        hex.push(ch);
    }
    let code = u32::from_str_radix(&hex, 16)
        .with_context(|| format!("invalid hex digits '{hex}' in unicode escape"))?;
    char::from_u32(code).ok_or_else(|| anyhow::anyhow!("invalid unicode scalar value U+{code:04X}"))
}

fn ensure_only_whitespace_or_comment(trailing: &str) -> Result<()> {
    let trimmed = trailing.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        Ok(())
    } else {
        bail!("unexpected trailing content '{trimmed}'")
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
        assert_eq!(loaded, cfg);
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

    #[test]
    fn roundtrips_unicode_chinese_and_special_character_paths() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let config_path = temp_dir.path().join("SubFontLoader.toml");
        let cfg = GuiConfig {
            font_root: r#"D:\字体库\番剧 [2026] #1\日本語 & 한국어 "测试" '路径' (最终版)"#
                .to_owned(),
            avoid_system_fonts: true,
            check_missing_glyphs: false,
            skip_zero_duration_lines: true,
        };
        cfg.save(&config_path)?;

        let raw = fs::read_to_string(&config_path)?;
        assert!(raw.contains("字体库"));
        let loaded = GuiConfig::load(&config_path)?;
        assert_eq!(loaded, cfg);
        Ok(())
    }

    #[test]
    fn parses_bom_comments_literal_strings_unicode_escapes_and_defaults() -> Result<()> {
        let input = "\u{FEFF}# User edited config\n\
            font_root = 'D:\\字体库\\测试 #1\\Sub Fonts' # trailing comment\n\
            avoid_system_fonts = false # comment\n\
            unknown_future_flag = 123\n";
        let cfg = parse_config_toml(input)?;
        assert_eq!(cfg.font_root, r"D:\字体库\测试 #1\Sub Fonts");
        assert!(!cfg.avoid_system_fonts);
        assert!(cfg.check_missing_glyphs);
        assert!(cfg.skip_zero_duration_lines);

        let escaped = "font_root = \"D:\\\\\\u5B57\\u4F53\\U0001F4C1\"\n";
        let cfg_escaped = parse_config_toml(escaped)?;
        assert_eq!(cfg_escaped.font_root, "D:\\字体📁");
        Ok(())
    }

    #[test]
    fn supports_quoted_keys_ignores_unknown_sections_and_rejects_duplicate_keys() -> Result<()> {
        let input = concat!(
            "\"font_root\" = 'D:\\字体\\根路径'\n",
            "'avoid_system_fonts' = false\n",
            "\n",
            "[future_section] # unknown table\n",
            "font_root = \"should-not-override-root\"\n",
            "avoid_system_fonts = true\n",
        );
        let cfg = parse_config_toml(input)?;
        assert_eq!(cfg.font_root, r"D:\字体\根路径");
        assert!(!cfg.avoid_system_fonts);

        assert!(
            parse_config_toml("avoid_system_fonts = true\navoid_system_fonts = false\n").is_err()
        );
        assert!(parse_config_toml("font_root = \"a\"\n\"font_root\" = \"b\"\n").is_err());
        Ok(())
    }

    #[test]
    fn rejects_malformed_config_lines() {
        assert!(parse_config_toml("font_root = unquoted").is_err());
        assert!(parse_config_toml("font_root = \"unterminated").is_err());
        assert!(parse_config_toml("font_root = \"ok\" garbage").is_err());
        assert!(parse_config_toml("avoid_system_fonts = yes").is_err());
    }
}
