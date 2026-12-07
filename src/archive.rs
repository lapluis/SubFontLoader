use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use tempfile::{Builder, TempDir};
use zip::ZipArchive;

const MAX_ARCHIVE_ENTRIES: usize = 20_000;
const MAX_ENTRY_UNPACKED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TOTAL_EXTRACTED_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveType {
    Zip,
    SevenZip,
    Rar,
}

struct ExtractionBudget {
    entries: usize,
    total_bytes: u64,
    max_entries: usize,
    max_entry_bytes: u64,
    max_total_bytes: u64,
}

impl ExtractionBudget {
    fn new() -> Self {
        Self {
            entries: 0,
            total_bytes: 0,
            max_entries: MAX_ARCHIVE_ENTRIES,
            max_entry_bytes: MAX_ENTRY_UNPACKED_BYTES,
            max_total_bytes: MAX_TOTAL_EXTRACTED_BYTES,
        }
    }

    fn check_entry(&mut self, entry_name: &str, unpacked_size: u64) -> Result<()> {
        self.entries += 1;

        if self.entries > self.max_entries {
            bail!("archive contains more than {} entries", self.max_entries);
        }

        if unpacked_size > self.max_entry_bytes {
            bail!(
                "archive entry {entry_name} exceeds the {}-byte size limit",
                self.max_entry_bytes
            );
        }

        if self.total_bytes.saturating_add(unpacked_size) > self.max_total_bytes {
            bail!(
                "archive exceeds the {}-byte extracted size limit",
                self.max_total_bytes
            );
        }

        Ok(())
    }

    fn add_written(&mut self, written: u64) -> Result<()> {
        self.total_bytes = self.total_bytes.saturating_add(written);

        if self.total_bytes > self.max_total_bytes {
            bail!(
                "archive exceeds the {}-byte extracted size limit",
                self.max_total_bytes
            );
        }

        Ok(())
    }

    fn remaining(&self) -> u64 {
        self.max_total_bytes.saturating_sub(self.total_bytes)
    }
}

fn copy_entry<R: Read + ?Sized, W: Write + ?Sized>(
    entry_name: &str,
    reader: &mut R,
    writer: &mut W,
    budget: &mut ExtractionBudget,
) -> Result<u64> {
    let max_allowed = budget.remaining().min(budget.max_entry_bytes);
    let written = io::copy(&mut reader.take(max_allowed.saturating_add(1)), writer)?;

    if written > budget.max_entry_bytes {
        bail!(
            "archive entry {entry_name} exceeds the {}-byte size limit",
            budget.max_entry_bytes
        );
    }

    if written > budget.remaining() {
        bail!(
            "archive exceeds the {}-byte extracted size limit",
            budget.max_total_bytes
        );
    }

    budget.add_written(written)?;
    Ok(written)
}

pub struct ArchiveExtraction {
    root: PathBuf,
    temp_dir: Option<TempDir>,
}

impl std::fmt::Debug for ArchiveExtraction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArchiveExtraction")
            .field("root", &self.root)
            .field("managed_temp_dir", &self.temp_dir.is_some())
            .finish()
    }
}

impl ArchiveExtraction {
    pub fn root(&self) -> &Path {
        &self.root
    }
}

pub fn is_supported_archive(path: &Path) -> bool {
    detect_archive_type(path).is_ok()
}

pub fn detect_archive_type(path: &Path) -> Result<ArchiveType> {
    let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
        bail!("unsupported archive type for {}", path.display());
    };

    match extension.to_ascii_lowercase().as_str() {
        "zip" => Ok(ArchiveType::Zip),
        "7z" => Ok(ArchiveType::SevenZip),
        "rar" => Ok(ArchiveType::Rar),
        _ => bail!(
            "unsupported archive type for {}; only .zip, .7z, and .rar are supported",
            path.display()
        ),
    }
}

pub fn extract_archive_to_temp(archive: &Path) -> Result<TempDir> {
    let archive_type = detect_archive_type(archive)?;
    let temp_dir = Builder::new()
        .prefix("SubFontLoader-")
        .tempdir()
        .context("failed to create temporary extraction directory")?;

    match archive_type {
        ArchiveType::Zip => extract_zip(archive, temp_dir.path())?,
        ArchiveType::SevenZip => extract_7z(archive, temp_dir.path())?,
        ArchiveType::Rar => extract_rar(archive, temp_dir.path())?,
    }

    Ok(temp_dir)
}

pub fn extract_to_temp(archive: &Path) -> Result<ArchiveExtraction> {
    let temp_dir = extract_archive_to_temp(archive)?;

    Ok(ArchiveExtraction {
        root: temp_dir.path().to_path_buf(),
        temp_dir: Some(temp_dir),
    })
}

pub fn extract_zip(archive: &Path, destination: &Path) -> Result<()> {
    let source = File::open(archive)
        .with_context(|| format!("failed to open ZIP archive {}", archive.display()))?;
    let mut archive_reader = ZipArchive::new(source)
        .with_context(|| format!("failed to read ZIP archive {}", archive.display()))?;
    let mut budget = ExtractionBudget::new();

    for index in 0..archive_reader.len() {
        let mut entry = archive_reader
            .by_index(index)
            .with_context(|| format!("failed to read ZIP entry #{index}"))?;
        let entry_name = entry.name().to_string();
        if entry.is_symlink() {
            budget.check_entry(&entry_name, entry.size())?;
            continue;
        }
        let Some(enclosed_path) = entry.enclosed_name() else {
            bail!("ZIP entry has an unsafe path: {entry_name}");
        };
        let output_path = safe_destination(destination, &enclosed_path)?;
        budget.check_entry(&entry_name, entry.size())?;

        if entry.is_dir() {
            fs::create_dir_all(&output_path).with_context(|| {
                format!("failed to create ZIP directory {}", output_path.display())
            })?;
            continue;
        }

        create_parent_dirs(&output_path)
            .with_context(|| format!("failed to prepare ZIP entry {}", output_path.display()))?;
        let extract_result = (|| -> Result<()> {
            let mut output = File::create(&output_path).with_context(|| {
                format!(
                    "failed to create extracted ZIP file {}",
                    output_path.display()
                )
            })?;
            copy_entry(&entry_name, &mut entry, &mut output, &mut budget).with_context(|| {
                format!(
                    "failed to extract ZIP entry {entry_name} to {}",
                    output_path.display()
                )
            })?;
            Ok(())
        })();
        if let Err(error) = extract_result {
            let _ = fs::remove_file(&output_path);
            return Err(error);
        }
    }

    Ok(())
}

pub fn extract_7z(archive: &Path, destination: &Path) -> Result<()> {
    let mut budget = ExtractionBudget::new();

    sevenz_rust2::decompress_file_with_extract_fn(archive, destination, |entry, reader, _| {
        if entry.is_anti_item() || is_7z_symlink_or_reparse(entry) {
            budget
                .check_entry(entry.name(), entry.size())
                .map_err(anyhow_to_io)?;
            if entry.has_stream() && entry.size() > 0 {
                copy_entry(entry.name(), reader, &mut io::sink(), &mut budget).map_err(
                    |error| {
                        io_error_with_context(
                            anyhow_to_io(error),
                            format!("failed to drain skipped 7z entry {}", entry.name()),
                        )
                    },
                )?;
            }
            return Ok(true);
        }

        let output_path = safe_destination_io(destination, Path::new(entry.name()))?;
        budget
            .check_entry(entry.name(), entry.size())
            .map_err(anyhow_to_io)?;

        if entry.is_directory() {
            fs::create_dir_all(&output_path).map_err(|error| {
                io_error_with_context(
                    error,
                    format!("failed to create 7z directory {}", output_path.display()),
                )
            })?;
            return Ok(true);
        }

        create_parent_dirs_io(&output_path)?;
        let extract_result = (|| -> io::Result<()> {
            let output = File::create(&output_path).map_err(|error| {
                io_error_with_context(
                    error,
                    format!(
                        "failed to create extracted 7z file {}",
                        output_path.display()
                    ),
                )
            })?;
            let mut output = BufWriter::new(output);
            copy_entry(entry.name(), reader, &mut output, &mut budget).map_err(|error| {
                io_error_with_context(
                    anyhow_to_io(error),
                    format!(
                        "failed to extract 7z entry {} to {}",
                        entry.name(),
                        output_path.display()
                    ),
                )
            })?;
            output.flush().map_err(|error| {
                io_error_with_context(
                    error,
                    format!(
                        "failed to finish extracted 7z file {}",
                        output_path.display()
                    ),
                )
            })
        })();
        if let Err(error) = extract_result {
            let _ = fs::remove_file(&output_path);
            return Err(error.into());
        }

        Ok(true)
    })
    .with_context(|| format!("failed to extract 7z archive {}", archive.display()))
}

pub fn extract_rar(archive: &Path, destination: &Path) -> Result<()> {
    let mut cursor = unrar_ng::Archive::new(archive)
        .open_for_processing()
        .with_context(|| format!("failed to open RAR archive {}", archive.display()))?;
    let mut budget = ExtractionBudget::new();

    while let Some(entry_cursor) = cursor
        .read_header()
        .with_context(|| format!("failed to read RAR header from {}", archive.display()))?
    {
        let entry = entry_cursor.entry();
        let entry_name = entry.filename.clone();
        let is_directory = entry.is_directory();
        let file_attr = entry.file_attr;
        let unpacked_size = entry.unpacked_size;
        let entry_label = entry_name.to_string_lossy().into_owned();
        budget.check_entry(&entry_label, unpacked_size)?;

        if is_rar_symlink_or_reparse(file_attr) {
            cursor = entry_cursor.skip().with_context(|| {
                format!("failed to skip RAR special entry {}", entry_name.display())
            })?;
            continue;
        }

        let output_path = safe_destination(destination, &entry_name)?;

        if is_directory {
            fs::create_dir_all(&output_path).with_context(|| {
                format!("failed to create RAR directory {}", output_path.display())
            })?;
            cursor = entry_cursor.skip().with_context(|| {
                format!(
                    "failed to skip RAR directory entry {}",
                    entry_name.display()
                )
            })?;
            continue;
        }

        create_parent_dirs(&output_path)
            .with_context(|| format!("failed to prepare RAR entry {}", output_path.display()))?;
        cursor = match entry_cursor.extract_to(&output_path) {
            Ok(next) => next,
            Err(error) => {
                let _ = fs::remove_file(&output_path);
                return Err(error).with_context(|| {
                    format!(
                        "failed to extract RAR entry {} to {}",
                        entry_name.display(),
                        output_path.display()
                    )
                });
            }
        };
        let actual_written = fs::metadata(&output_path)
            .with_context(|| {
                format!(
                    "failed to inspect extracted RAR file {}",
                    output_path.display()
                )
            })?
            .len();
        if actual_written > budget.max_entry_bytes {
            let _ = fs::remove_file(&output_path);
            bail!(
                "archive entry {entry_label} exceeds the {}-byte size limit",
                budget.max_entry_bytes
            );
        }
        if let Err(error) = budget.add_written(actual_written) {
            let _ = fs::remove_file(&output_path);
            return Err(error);
        }
    }

    Ok(())
}

fn safe_destination(root: &Path, entry_path: &Path) -> Result<PathBuf> {
    let relative_path = safe_relative_path(entry_path)?;
    let output_path = root.join(relative_path);

    if !output_path.starts_with(root) {
        bail!(
            "archive entry would escape extraction directory: {}",
            entry_path.display()
        );
    }

    Ok(output_path)
}

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
const UNIX_S_IFMT: u32 = 0o170000;
const UNIX_S_IFLNK: u32 = 0o120000;

fn is_7z_symlink_or_reparse(entry: &sevenz_rust2::ArchiveEntry) -> bool {
    if !entry.has_windows_attributes {
        return false;
    }
    let attrs = entry.windows_attributes();
    (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 || ((attrs >> 16) & UNIX_S_IFMT) == UNIX_S_IFLNK
}

fn is_rar_symlink_or_reparse(file_attr: u32) -> bool {
    (file_attr & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || (file_attr & UNIX_S_IFMT) == UNIX_S_IFLNK
        || ((file_attr >> 16) & UNIX_S_IFMT) == UNIX_S_IFLNK
}

fn is_windows_reserved_device_name(component: &str) -> bool {
    let trimmed = component.trim_end_matches([' ', '.']);
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    if let Some(rest) = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
    {
        return matches!(
            rest,
            "1" | "2"
                | "3"
                | "4"
                | "5"
                | "6"
                | "7"
                | "8"
                | "9"
                | "\u{00B9}"
                | "\u{00B2}"
                | "\u{00B3}"
        );
    }
    false
}

fn safe_relative_path(path: &Path) -> Result<PathBuf> {
    let mut relative_path = PathBuf::new();

    for component in path.components() {
        match component {
            Component::Normal(value) => {
                let text = value.to_string_lossy();
                if text.contains(':')
                    || text.contains('\0')
                    || text.ends_with([' ', '.'])
                    || is_windows_reserved_device_name(&text)
                {
                    bail!(
                        "archive entry has an invalid or reserved Windows path component: {}",
                        path.display()
                    );
                }
                relative_path.push(value);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::Prefix(_) | Component::RootDir => {
                bail!("archive entry has an unsafe path: {}", path.display());
            }
        }
    }

    if relative_path.as_os_str().is_empty() {
        bail!("archive entry has an empty path");
    }

    Ok(relative_path)
}

fn safe_destination_io(root: &Path, entry_path: &Path) -> io::Result<PathBuf> {
    safe_destination(root, entry_path)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:#}")))
}

fn create_parent_dirs(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }

    Ok(())
}

fn create_parent_dirs_io(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            io_error_with_context(
                error,
                format!("failed to create directory {}", parent.display()),
            )
        })?;
    }

    Ok(())
}

fn io_error_with_context(error: io::Error, context: String) -> io::Error {
    io::Error::new(error.kind(), format!("{context}: {error}"))
}

fn anyhow_to_io(error: anyhow::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{error:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    impl ExtractionBudget {
        fn with_limits(max_entries: usize, max_entry_bytes: u64, max_total_bytes: u64) -> Self {
            Self {
                entries: 0,
                total_bytes: 0,
                max_entries,
                max_entry_bytes,
                max_total_bytes,
            }
        }
    }

    #[test]
    fn safe_relative_path_accepts_nested_paths() {
        let path = safe_relative_path(Path::new("fonts/Sub Font/A.ttf")).unwrap();

        assert_eq!(path, PathBuf::from("fonts").join("Sub Font").join("A.ttf"));
    }

    #[test]
    fn safe_relative_path_skips_current_dir_components() {
        let path = safe_relative_path(Path::new("./fonts/A.ttf")).unwrap();

        assert_eq!(path, PathBuf::from("fonts").join("A.ttf"));
    }

    #[test]
    fn safe_relative_path_rejects_parent_traversal() {
        assert!(safe_relative_path(Path::new("../evil.ttf")).is_err());
        assert!(safe_relative_path(Path::new("fonts/../../evil.ttf")).is_err());
    }

    #[test]
    fn safe_relative_path_rejects_absolute_paths() {
        assert!(safe_relative_path(Path::new("\\evil.ttf")).is_err());
        assert!(safe_relative_path(Path::new("C:\\evil.ttf")).is_err());
    }

    #[test]
    fn safe_relative_path_rejects_empty_paths() {
        assert!(safe_relative_path(Path::new("")).is_err());
        assert!(safe_relative_path(Path::new("./")).is_err());
    }

    #[test]
    fn budget_rejects_excessive_entry_count() {
        let mut budget = ExtractionBudget::with_limits(1, 100, 100);

        assert!(budget.check_entry("a.ttf", 1).is_ok());
        assert!(budget.check_entry("b.ttf", 1).is_err());
    }

    #[test]
    fn budget_rejects_oversized_entries() {
        let mut budget = ExtractionBudget::with_limits(10, 10, 100);

        assert!(budget.check_entry("big.ttf", 11).is_err());
    }

    #[test]
    fn budget_rejects_excessive_total_size() {
        let mut budget = ExtractionBudget::with_limits(10, 10, 15);

        assert!(budget.check_entry("a.ttf", 10).is_ok());
        budget.add_written(10).unwrap();
        assert!(budget.check_entry("b.ttf", 10).is_err());
        assert!(budget.add_written(10).is_err());
    }

    #[test]
    fn copy_entry_rejects_stream_exceeding_entry_limit_despite_remaining_total_budget() {
        let mut budget = ExtractionBudget::with_limits(10, 5, 100);
        let mut reader = io::Cursor::new(b"123456");
        let mut writer = Vec::new();

        let error = copy_entry("spoofed.ttf", &mut reader, &mut writer, &mut budget).unwrap_err();
        assert!(error.to_string().contains("exceeds the 5-byte size limit"));
    }

    #[test]
    fn extract_zip_round_trips_nested_files() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let zip_path = temp_dir.path().join("bundle.zip");
        {
            let file = File::create(&zip_path)?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("nested/sub.ass", options)?;
            writer.write_all(b"[Script Info]\nTitle: Test\n")?;
            writer.finish()?;
        }

        let extraction = extract_to_temp(&zip_path)?;
        let extracted = fs::read_to_string(extraction.root().join("nested").join("sub.ass"))?;
        assert!(extracted.contains("Title: Test"));
        Ok(())
    }

    #[test]
    fn safe_relative_path_rejects_windows_reserved_devices_and_skips_zip_symlinks() -> Result<()> {
        assert!(safe_relative_path(Path::new("NUL.ttf")).is_err());
        assert!(safe_relative_path(Path::new("fonts/com1.ass")).is_err());
        assert!(safe_relative_path(Path::new("fonts/font.ttf:ads")).is_err());
        assert!(safe_relative_path(Path::new("fonts/trailing.")).is_err());

        let temp_dir = tempfile::tempdir()?;
        let zip_path = temp_dir.path().join("with_symlink.zip");
        {
            let file = File::create(&zip_path)?;
            let mut writer = zip::ZipWriter::new(file);
            writer.add_symlink(
                "escape_link.ass",
                "../outside.ass",
                zip::write::SimpleFileOptions::default(),
            )?;
            writer.start_file("real.ass", zip::write::SimpleFileOptions::default())?;
            writer.write_all(b"[Script Info]\nTitle: Real\n")?;
            writer.finish()?;
        }

        let extraction = extract_to_temp(&zip_path)?;
        assert!(!extraction.root().join("escape_link.ass").exists());
        assert!(extraction.root().join("real.ass").is_file());
        Ok(())
    }
}
