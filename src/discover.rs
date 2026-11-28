use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use walkdir::WalkDir;

use crate::archive::{self, ArchiveExtraction};

pub struct PreparedInput {
    scan_root: PathBuf,
    _extraction: Option<ArchiveExtraction>,
}

impl PreparedInput {
    pub fn scan_root(&self) -> &Path {
        &self.scan_root
    }
}

pub fn prepare_input(path: &Path, keep_extracted: bool) -> Result<PreparedInput> {
    if path.is_dir() {
        return Ok(PreparedInput {
            scan_root: path.to_path_buf(),
            _extraction: None,
        });
    }

    if path.is_file() {
        let mut extraction = archive::extract_to_temp(path)?;

        if keep_extracted {
            extraction.keep();
        }

        return Ok(PreparedInput {
            scan_root: extraction.root().to_path_buf(),
            _extraction: Some(extraction),
        });
    }

    bail!(
        "input must be a directory or archive file: {}",
        path.display()
    );
}

pub fn discover_fonts(root: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
    let walker = if recursive {
        WalkDir::new(root)
    } else {
        WalkDir::new(root).max_depth(1)
    };

    let mut fonts = Vec::new();

    for entry in walker {
        let entry = entry.with_context(|| format!("failed to scan {}", root.display()))?;

        if entry.file_type().is_file() && is_supported_font(entry.path()) {
            fonts.push(entry.path().to_path_buf());
        }
    }

    fonts.sort();
    Ok(fonts)
}

pub fn discover_fonts_lossy(root: &Path, recursive: bool) -> (Vec<PathBuf>, Vec<String>) {
    let walker = if recursive {
        WalkDir::new(root)
    } else {
        WalkDir::new(root).max_depth(1)
    };

    let mut fonts = Vec::new();
    let mut warnings = Vec::new();

    for entry in walker {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warnings.push(format!("failed to scan {}: {error}", root.display()));
                continue;
            }
        };

        if entry.file_type().is_file() && is_supported_font(entry.path()) {
            fonts.push(entry.path().to_path_buf());
        }
    }

    fonts.sort();
    (fonts, warnings)
}

pub fn is_supported_font(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
        return false;
    };

    matches!(
        extension.to_ascii_lowercase().as_str(),
        "ttf" | "otf" | "ttc"
    )
}

pub struct PreparedSubtitleInputs {
    pub paths: Vec<PathBuf>,
    pub warnings: Vec<String>,
    _extractions: Vec<ArchiveExtraction>,
}

pub fn discover_subtitle_paths<I, P>(inputs: I) -> Result<Vec<PathBuf>>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    Ok(prepare_subtitle_inputs_with_options(inputs, true, false)?.paths)
}

pub fn prepare_subtitle_inputs<I, P>(inputs: I) -> Result<PreparedSubtitleInputs>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    prepare_subtitle_inputs_with_options(inputs, true, true)
}

pub fn prepare_subtitle_inputs_with_options<I, P>(
    inputs: I,
    recursive: bool,
    extract_archives: bool,
) -> Result<PreparedSubtitleInputs>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let mut subtitles = BTreeSet::new();
    let mut warnings = Vec::new();
    let mut extractions = Vec::new();

    for input in inputs {
        let input = input.as_ref();

        if !input.exists() {
            warnings.push(format!(
                "subtitle input does not exist: {}",
                input.display()
            ));
            continue;
        }

        if input.is_file() {
            if is_supported_subtitle(input) {
                subtitles.insert(input.to_path_buf());
            } else if extract_archives && archive::is_supported_archive(input) {
                let extraction = archive::extract_to_temp(input).with_context(|| {
                    format!("failed to extract subtitle archive {}", input.display())
                })?;
                discover_subtitles_in_dir(extraction.root(), recursive, &mut subtitles)?;
                extractions.push(extraction);
            } else {
                warnings.push(format!(
                    "unsupported subtitle input ignored: {}",
                    input.display()
                ));
            }
            continue;
        }

        if input.is_dir() {
            discover_subtitles_in_dir(input, recursive, &mut subtitles)?;
        } else {
            warnings.push(format!(
                "subtitle input is not a file or directory: {}",
                input.display()
            ));
        }
    }

    Ok(PreparedSubtitleInputs {
        paths: subtitles.into_iter().collect(),
        warnings,
        _extractions: extractions,
    })
}

pub fn is_supported_subtitle(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
        return false;
    };

    matches!(extension.to_ascii_lowercase().as_str(), "ass" | "ssa")
}

pub fn paths_equal(left: &Path, right: &Path) -> bool {
    left == right
        || left
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
}

fn discover_subtitles_in_dir(
    root: &Path,
    recursive: bool,
    subtitles: &mut BTreeSet<PathBuf>,
) -> Result<()> {
    let walker = if recursive {
        WalkDir::new(root)
    } else {
        WalkDir::new(root).max_depth(1)
    };

    for entry in walker {
        let entry = entry.with_context(|| format!("failed to scan {}", root.display()))?;

        if entry.file_type().is_file() && is_supported_subtitle(entry.path()) {
            subtitles.insert(entry.path().to_path_buf());
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs::File, io::Write};

    use super::*;

    #[test]
    fn prepare_subtitle_inputs_extracts_zip_archives() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let zip_path = temp_dir.path().join("subs.zip");
        {
            let file = File::create(&zip_path)?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("ep01/dialog.ass", options)?;
            writer.write_all(b"[V4+ Styles]\nFormat: Name, Fontname\nStyle: Default,Arial\n")?;
            writer.start_file("readme.txt", options)?;
            writer.write_all(b"ignore me")?;
            writer.finish()?;
        }

        let prepared = prepare_subtitle_inputs([&zip_path])?;
        assert_eq!(prepared.paths.len(), 1);
        assert!(prepared.paths[0].ends_with("dialog.ass"));
        assert!(prepared.warnings.is_empty());
        let content = std::fs::read_to_string(&prepared.paths[0])?;
        assert!(content.contains("Style: Default,Arial"));
        Ok(())
    }

    #[test]
    fn prepare_subtitle_inputs_records_missing_input_as_warning() -> Result<()> {
        let prepared = prepare_subtitle_inputs(["definitely-does-not-exist.ass"])?;
        assert!(prepared.paths.is_empty());
        assert_eq!(prepared.warnings.len(), 1);
        assert!(prepared.warnings[0].contains("does not exist"));
        Ok(())
    }
}
