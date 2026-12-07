use std::{path::PathBuf, sync::atomic::AtomicBool};

use anyhow::Result;

use crate::{
    archive::ArchiveExtraction,
    font_loader::{FontSession, LoadSummary, UnloadSummary},
};

/// Coordinates GDI font loading/unloading alongside temporary archive extractions.
///
/// Field declaration order is load-bearing: Rust drops fields in declaration order,
/// so `session` is always dropped (and GDI fonts are unloaded) BEFORE `extractions`
/// deletes the temporary directories holding those extracted font files.
#[derive(Debug, Default)]
pub struct ManagedFontSession {
    session: FontSession,
    extractions: Vec<ArchiveExtraction>,
}

impl ManagedFontSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn attach_extractions(&mut self, extractions: Vec<ArchiveExtraction>) {
        self.extractions.extend(extractions);
    }

    pub fn load_fonts<I>(&mut self, paths: I) -> Result<LoadSummary>
    where
        I: IntoIterator<Item = PathBuf>,
    {
        self.session.load_fonts(paths)
    }

    pub fn load_fonts_with_progress<I, F>(
        &mut self,
        paths: I,
        on_progress: F,
    ) -> Result<LoadSummary>
    where
        I: IntoIterator<Item = PathBuf>,
        F: FnMut(usize, usize),
    {
        self.session.load_fonts_with_progress(paths, on_progress)
    }

    pub fn load_fonts_with_progress_and_cancel<I, F>(
        &mut self,
        paths: I,
        on_progress: F,
        cancel: &AtomicBool,
    ) -> Result<LoadSummary>
    where
        I: IntoIterator<Item = PathBuf>,
        F: FnMut(usize, usize),
    {
        self.session
            .load_fonts_with_progress_and_cancel(paths, on_progress, cancel)
    }

    pub fn unload_all(&mut self) -> UnloadSummary {
        self.unload_all_with_progress(|_, _| {})
    }

    pub fn unload_all_with_progress<F>(&mut self, on_progress: F) -> UnloadSummary
    where
        F: FnMut(usize, usize),
    {
        let summary = self.session.unload_all_with_progress(on_progress);
        if self.session.loaded_count() == 0 {
            self.extractions.clear();
        }
        summary
    }

    pub fn loaded_count(&self) -> usize {
        self.session.loaded_count()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs::{self, File},
        io::Write,
        path::PathBuf,
    };

    use super::*;
    use crate::scanner;

    fn first_system_ttf() -> Option<PathBuf> {
        let fonts_dir = PathBuf::from(std::env::var_os("WINDIR")?).join("Fonts");
        fs::read_dir(fonts_dir)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                path.is_file()
                    && path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("ttf"))
            })
    }

    fn create_sample_font_archive(
        dir: &std::path::Path,
        font_bytes: &[u8],
    ) -> anyhow::Result<PathBuf> {
        let zip_path = dir.join("Sample [Fonts].zip");
        let file = File::create(&zip_path)?;
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("Sample.ttf", options)?;
        writer.write_all(font_bytes)?;
        writer.finish()?;
        Ok(zip_path)
    }

    #[test]
    fn unload_all_clears_attached_extractions_after_unloading_fonts() -> anyhow::Result<()> {
        let Some(src_font) = first_system_ttf() else {
            return Ok(());
        };
        let font_bytes = fs::read(&src_font)?;
        let temp_dir = tempfile::tempdir()?;
        let zip_path = create_sample_font_archive(temp_dir.path(), &font_bytes)?;

        let prepared = scanner::prepare_direct_font_archive(&zip_path)?;
        let extracted_root = prepared.extractions[0].root().to_path_buf();
        assert!(extracted_root.is_dir());

        let mut managed = ManagedFontSession::new();
        let summary = managed.load_fonts(prepared.paths)?;
        assert_eq!(summary.loaded.len(), 1);
        managed.attach_extractions(prepared.extractions);

        assert_eq!(managed.loaded_count(), 1);
        assert!(extracted_root.is_dir());

        let unload = managed.unload_all();
        assert_eq!(unload.unloaded.len(), 1);
        assert_eq!(managed.loaded_count(), 0);
        assert!(
            !extracted_root.exists(),
            "temporary extraction directory should be removed after all fonts are unloaded"
        );
        Ok(())
    }

    #[test]
    fn drop_unloads_gdi_fonts_before_deleting_extraction_directory() -> anyhow::Result<()> {
        let Some(src_font) = first_system_ttf() else {
            return Ok(());
        };
        let font_bytes = fs::read(&src_font)?;
        let temp_dir = tempfile::tempdir()?;
        let zip_path = create_sample_font_archive(temp_dir.path(), &font_bytes)?;

        let prepared = scanner::prepare_direct_font_archive(&zip_path)?;
        let extracted_root = prepared.extractions[0].root().to_path_buf();
        let extracted_font = prepared.paths[0].clone();

        {
            let mut managed = ManagedFontSession::new();
            let summary = managed.load_fonts(vec![extracted_font.clone()])?;
            assert_eq!(summary.loaded.len(), 1);
            managed.attach_extractions(prepared.extractions);
            assert!(extracted_font.is_file());
            // Drop `managed` without calling `unload_all()` explicitly.
            // Because `session` is declared before `extractions`, GDI unloads the font first
            // so the temporary directory can be cleanly deleted without file-in-use conflicts.
        }

        assert!(
            !extracted_root.exists(),
            "temporary extraction directory should be deleted after ManagedFontSession drops"
        );
        Ok(())
    }
}
