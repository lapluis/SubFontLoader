use std::{
    collections::BTreeSet,
    fs,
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
        "ttf" | "otf" | "ttc" | "otc"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DroppedInputKind {
    FontFiles,
    FontArchive,
    Subtitles,
}

pub struct PreparedDirectFonts {
    pub paths: Vec<PathBuf>,
    pub extractions: Vec<ArchiveExtraction>,
}

pub fn is_font_archive_name(path: &Path) -> bool {
    if !archive::is_supported_archive(path) {
        return false;
    }

    path.file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| stem.ends_with("[Fonts]"))
}

pub fn classify_dropped_inputs(inputs: &[PathBuf]) -> DroppedInputKind {
    if !inputs.is_empty()
        && inputs
            .iter()
            .all(|path| path.is_file() && is_supported_font(path))
    {
        return DroppedInputKind::FontFiles;
    }

    if inputs.len() == 1 && inputs[0].is_file() && is_font_archive_name(&inputs[0]) {
        return DroppedInputKind::FontArchive;
    }

    DroppedInputKind::Subtitles
}

pub fn prepare_direct_font_archive(archive_path: &Path) -> Result<PreparedDirectFonts> {
    if !is_font_archive_name(archive_path) {
        bail!(
            "font archive name must end with [Fonts].<ext>: {}",
            archive_path.display()
        );
    }

    let extraction = archive::extract_to_temp(archive_path)
        .with_context(|| format!("failed to extract font archive {}", archive_path.display()))?;

    let mut paths = Vec::new();
    for entry in fs::read_dir(extraction.root()).with_context(|| {
        format!(
            "failed to inspect extracted font archive {}",
            archive_path.display()
        )
    })? {
        let entry = entry.with_context(|| {
            format!(
                "failed to read entry in extracted font archive {}",
                archive_path.display()
            )
        })?;
        let entry_path = entry.path();
        let file_type = entry.file_type().with_context(|| {
            format!(
                "failed to inspect entry {} in font archive {}",
                entry_path.display(),
                archive_path.display()
            )
        })?;

        if file_type.is_dir() {
            bail!(
                "font archive {} must contain font files directly at the root without subdirectories",
                archive_path.display()
            );
        }

        if !file_type.is_file() || !is_supported_font(&entry_path) {
            let name = entry.file_name();
            bail!(
                "font archive {} contains unsupported entry: {}",
                archive_path.display(),
                name.to_string_lossy()
            );
        }

        paths.push(entry_path);
    }

    if paths.is_empty() {
        bail!(
            "font archive {} contains no supported font files (.ttf, .otf, .ttc, .otc)",
            archive_path.display()
        );
    }

    paths.sort();
    Ok(PreparedDirectFonts {
        paths,
        extractions: vec![extraction],
    })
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

    #[test]
    fn classify_dropped_inputs_detects_font_files_and_font_archives() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_a = temp_dir.path().join("A.ttf");
        let font_b = temp_dir.path().join("B.otf");
        let font_c = temp_dir.path().join("C.otc");
        let font_archive = temp_dir.path().join("Show [Fonts].zip");
        let sub_archive = temp_dir.path().join("Show [Subs].zip");
        let sub_file = temp_dir.path().join("ep01.ass");

        for path in [
            &font_a,
            &font_b,
            &font_c,
            &font_archive,
            &sub_archive,
            &sub_file,
        ] {
            fs::write(path, b"dummy")?;
        }

        assert!(is_supported_font(&font_c));
        assert_eq!(
            classify_dropped_inputs(std::slice::from_ref(&font_a)),
            DroppedInputKind::FontFiles
        );
        assert_eq!(
            classify_dropped_inputs(&[font_a.clone(), font_b, font_c]),
            DroppedInputKind::FontFiles
        );
        assert_eq!(
            classify_dropped_inputs(&[font_archive]),
            DroppedInputKind::FontArchive
        );
        assert_eq!(
            classify_dropped_inputs(&[sub_archive]),
            DroppedInputKind::Subtitles
        );
        assert_eq!(
            classify_dropped_inputs(&[font_a, sub_file]),
            DroppedInputKind::Subtitles
        );
        Ok(())
    }

    #[test]
    fn prepare_direct_font_archive_accepts_flat_font_zip() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let zip_path = temp_dir.path().join("Anime [Fonts].zip");
        {
            let file = File::create(&zip_path)?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("Alpha.ttf", options)?;
            writer.write_all(b"dummy font a")?;
            writer.start_file("Beta.otf", options)?;
            writer.write_all(b"dummy font b")?;
            writer.finish()?;
        }

        let prepared = prepare_direct_font_archive(&zip_path)?;
        assert_eq!(prepared.paths.len(), 2);
        assert!(prepared.paths[0].ends_with("Alpha.ttf"));
        assert!(prepared.paths[1].ends_with("Beta.otf"));
        Ok(())
    }

    #[test]
    fn prepare_direct_font_archive_rejects_nested_directories_and_non_fonts() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;

        let nested_zip = temp_dir.path().join("Nested [Fonts].zip");
        {
            let file = File::create(&nested_zip)?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("Fonts/Alpha.ttf", options)?;
            writer.write_all(b"dummy font")?;
            writer.finish()?;
        }
        let nested_err = prepare_direct_font_archive(&nested_zip)
            .err()
            .expect("nested archive should fail");
        assert!(nested_err.to_string().contains("without subdirectories"));

        let mixed_zip = temp_dir.path().join("Mixed [Fonts].zip");
        {
            let file = File::create(&mixed_zip)?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("Alpha.ttf", options)?;
            writer.write_all(b"dummy font")?;
            writer.start_file("readme.txt", options)?;
            writer.write_all(b"not a font")?;
            writer.finish()?;
        }
        let mixed_err = prepare_direct_font_archive(&mixed_zip)
            .err()
            .expect("mixed archive should fail");
        assert!(mixed_err.to_string().contains("unsupported entry"));

        Ok(())
    }
}
