use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use walkdir::WalkDir;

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
    _extractions: Vec<crate::archive::ArchiveExtraction>,
}

pub fn discover_subtitle_paths<I, P>(inputs: I) -> Result<Vec<PathBuf>>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    Ok(prepare_subtitle_inputs_inner(inputs, false)?.paths)
}

pub fn prepare_subtitle_inputs<I, P>(inputs: I) -> Result<PreparedSubtitleInputs>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    prepare_subtitle_inputs_inner(inputs, true)
}

fn prepare_subtitle_inputs_inner<I, P>(
    inputs: I,
    extract_archives: bool,
) -> Result<PreparedSubtitleInputs>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let mut subtitles = BTreeSet::new();
    let mut extractions = Vec::new();

    for input in inputs {
        let input = input.as_ref();

        if !input.exists() {
            eprintln!(
                "Warning: subtitle input does not exist: {}",
                input.display()
            );
            continue;
        }

        if input.is_file() {
            if is_supported_subtitle(input) {
                subtitles.insert(input.to_path_buf());
            } else if extract_archives && crate::archive::is_supported_archive(input) {
                let extraction = crate::archive::extract_to_temp(input).with_context(|| {
                    format!("failed to extract subtitle archive {}", input.display())
                })?;
                discover_subtitles_in_dir(extraction.root(), &mut subtitles)?;
                extractions.push(extraction);
            } else {
                eprintln!(
                    "Warning: unsupported subtitle input ignored: {}",
                    input.display()
                );
            }
            continue;
        }

        if input.is_dir() {
            discover_subtitles_in_dir(input, &mut subtitles)?;
        } else {
            eprintln!(
                "Warning: subtitle input is not a file or directory: {}",
                input.display()
            );
        }
    }

    Ok(PreparedSubtitleInputs {
        paths: subtitles.into_iter().collect(),
        _extractions: extractions,
    })
}

pub fn is_supported_subtitle(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
        return false;
    };

    matches!(extension.to_ascii_lowercase().as_str(), "ass" | "ssa")
}

fn discover_subtitles_in_dir(root: &Path, subtitles: &mut BTreeSet<PathBuf>) -> Result<()> {
    for entry in WalkDir::new(root) {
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
        let content = std::fs::read_to_string(&prepared.paths[0])?;
        assert!(content.contains("Style: Default,Arial"));
        Ok(())
    }
}
