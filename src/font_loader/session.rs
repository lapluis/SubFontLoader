use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::archive::ArchiveExtraction;

use super::windows;

#[derive(Debug, Clone)]
pub struct LoadedFont {
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct FailedFont {
    pub path: PathBuf,
    pub error: String,
}

#[derive(Debug, Clone, Default)]
pub struct LoadSummary {
    pub loaded: Vec<LoadedFont>,
    pub failed: Vec<FailedFont>,
}

#[derive(Debug, Clone, Default)]
pub struct UnloadSummary {
    pub unloaded: Vec<LoadedFont>,
    pub failed: Vec<FailedFont>,
}

#[derive(Debug, Default)]
pub struct FontSession {
    loaded: Vec<LoadedFont>,
    extractions: Vec<ArchiveExtraction>,
}

impl FontSession {
    pub fn new() -> Self {
        Self {
            loaded: Vec::new(),
            extractions: Vec::new(),
        }
    }

    pub fn attach_extractions(&mut self, extractions: Vec<ArchiveExtraction>) {
        self.extractions.extend(extractions);
    }

    pub fn load_fonts<I>(&mut self, paths: I) -> Result<LoadSummary>
    where
        I: IntoIterator<Item = PathBuf>,
    {
        let mut summary = LoadSummary::default();

        for path in paths {
            match windows::add_font_resource(&path) {
                Ok(_) => {
                    let loaded = LoadedFont { path };
                    self.loaded.push(loaded.clone());
                    summary.loaded.push(loaded);
                }
                Err(error) => summary.failed.push(FailedFont {
                    path,
                    error: format!("{error:#}"),
                }),
            }
        }

        if !summary.loaded.is_empty() {
            windows::broadcast_font_change()
                .context("failed to broadcast font-change notification after loading fonts")?;
        }

        Ok(summary)
    }

    pub fn unload_all(&mut self) -> Result<UnloadSummary> {
        let summary = self.unload_each(windows::remove_font_resource);

        if !summary.unloaded.is_empty() || !summary.failed.is_empty() {
            windows::broadcast_font_change()
                .context("failed to broadcast font-change notification after unloading fonts")?;
        }

        if self.loaded.is_empty() {
            self.extractions.clear();
        }

        Ok(summary)
    }

    fn unload_each<F>(&mut self, mut remove: F) -> UnloadSummary
    where
        F: FnMut(&Path) -> Result<()>,
    {
        let loaded = std::mem::take(&mut self.loaded);
        let mut summary = UnloadSummary::default();
        let mut retained = Vec::with_capacity(loaded.len());

        for font in loaded.into_iter().rev() {
            match remove(&font.path) {
                Ok(()) => summary.unloaded.push(font),
                Err(error) => {
                    summary.failed.push(FailedFont {
                        path: font.path.clone(),
                        error: format!("{error:#}"),
                    });
                    retained.push(font);
                }
            }
        }

        retained.reverse();
        self.loaded = retained;

        summary
    }

    pub fn loaded_count(&self) -> usize {
        self.loaded.len()
    }
}

impl Drop for FontSession {
    fn drop(&mut self) {
        match self.unload_all() {
            Ok(summary) => {
                for failure in summary.failed {
                    eprintln!(
                        "Failed to unload {}: {}",
                        failure.path.display(),
                        failure.error
                    );
                }
            }
            Err(error) => eprintln!("{error:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn session_with(paths: &[&str]) -> FontSession {
        FontSession {
            loaded: paths
                .iter()
                .map(|path| LoadedFont {
                    path: PathBuf::from(path),
                })
                .collect(),
            extractions: Vec::new(),
        }
    }

    #[test]
    fn failed_unloads_stay_in_session_and_can_be_retried() -> Result<()> {
        let mut session = session_with(&["a.ttf", "b.ttf"]);

        let summary = session.unload_each(|path| {
            if path == Path::new("a.ttf") {
                anyhow::bail!("file is in use");
            }
            Ok(())
        });

        assert_eq!(summary.unloaded.len(), 1);
        assert_eq!(summary.failed.len(), 1);
        assert_eq!(session.loaded_count(), 1);
        assert_eq!(session.loaded[0].path, PathBuf::from("a.ttf"));

        let retried = session.unload_each(|_| Ok(()));

        assert_eq!(retried.unloaded.len(), 1);
        assert!(retried.failed.is_empty());
        assert_eq!(session.loaded_count(), 0);
        Ok(())
    }

    #[test]
    fn unload_attempts_fonts_in_reverse_load_order() -> Result<()> {
        let mut session = session_with(&["a.ttf", "b.ttf", "c.ttf"]);
        let attempted = RefCell::new(Vec::new());

        session.unload_each(|path| {
            attempted.borrow_mut().push(path.to_path_buf());
            Ok(())
        });

        assert_eq!(
            *attempted.borrow(),
            vec![
                PathBuf::from("c.ttf"),
                PathBuf::from("b.ttf"),
                PathBuf::from("a.ttf"),
            ]
        );
        Ok(())
    }

    #[test]
    fn retained_fonts_keep_their_load_order() {
        let mut session = session_with(&["a.ttf", "b.ttf", "c.ttf"]);

        let summary = session.unload_each(|_| anyhow::bail!("still in use"));

        assert_eq!(summary.failed.len(), 3);
        let paths: Vec<_> = session.loaded.iter().map(|font| &font.path).collect();
        assert_eq!(
            paths,
            vec![
                &PathBuf::from("a.ttf"),
                &PathBuf::from("b.ttf"),
                &PathBuf::from("c.ttf"),
            ]
        );
    }
}
