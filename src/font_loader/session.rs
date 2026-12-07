use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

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
}

impl FontSession {
    pub fn new() -> Self {
        Self { loaded: Vec::new() }
    }

    pub fn load_fonts<I>(&mut self, paths: I) -> Result<LoadSummary>
    where
        I: IntoIterator<Item = PathBuf>,
    {
        self.load_fonts_with_progress(paths, |_, _| {})
    }

    pub fn load_fonts_with_progress<I, F>(
        &mut self,
        paths: I,
        mut on_progress: F,
    ) -> Result<LoadSummary>
    where
        I: IntoIterator<Item = PathBuf>,
        F: FnMut(usize, usize),
    {
        let paths: Vec<PathBuf> = paths.into_iter().collect();
        let total = paths.len();
        let mut summary = LoadSummary::default();

        on_progress(0, total);

        for (idx, path) in paths.into_iter().enumerate() {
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
            on_progress(idx + 1, total);
        }

        if !summary.loaded.is_empty() {
            windows::broadcast_font_change()
                .context("failed to broadcast font-change notification after loading fonts")?;
        }

        Ok(summary)
    }

    pub fn unload_all(&mut self) -> Result<UnloadSummary> {
        self.unload_all_with_progress(|_, _| {})
    }

    pub fn unload_all_with_progress<F>(&mut self, on_progress: F) -> Result<UnloadSummary>
    where
        F: FnMut(usize, usize),
    {
        let summary = self.unload_each_with_progress(windows::remove_font_resource, on_progress);

        if !summary.unloaded.is_empty() || !summary.failed.is_empty() {
            windows::broadcast_font_change()
                .context("failed to broadcast font-change notification after unloading fonts")?;
        }

        Ok(summary)
    }

    fn unload_each_with_progress<F, P>(
        &mut self,
        mut remove: F,
        mut on_progress: P,
    ) -> UnloadSummary
    where
        F: FnMut(&Path) -> Result<()>,
        P: FnMut(usize, usize),
    {
        let loaded = std::mem::take(&mut self.loaded);
        let total = loaded.len();
        let mut remaining = total;
        let mut summary = UnloadSummary::default();
        let mut retained = Vec::with_capacity(total);

        on_progress(remaining, total);

        for font in loaded.into_iter().rev() {
            match remove(&font.path) {
                Ok(()) => {
                    remaining = remaining.saturating_sub(1);
                    summary.unloaded.push(font);
                }
                Err(error) => {
                    summary.failed.push(FailedFont {
                        path: font.path.clone(),
                        error: format!("{error:#}"),
                    });
                    retained.push(font);
                }
            }
            on_progress(remaining, total);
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

    impl FontSession {
        fn unload_each<F>(&mut self, remove: F) -> UnloadSummary
        where
            F: FnMut(&Path) -> Result<()>,
        {
            self.unload_each_with_progress(remove, |_, _| {})
        }
    }

    fn session_with(paths: &[&str]) -> FontSession {
        FontSession {
            loaded: paths
                .iter()
                .map(|path| LoadedFont {
                    path: PathBuf::from(path),
                })
                .collect(),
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

    #[test]
    fn unload_progress_retracts_from_total_to_remaining() {
        let mut session = session_with(&["a.ttf", "b.ttf", "c.ttf"]);
        let mut events = Vec::new();

        session.unload_each_with_progress(
            |path| {
                if path == Path::new("a.ttf") {
                    anyhow::bail!("in use");
                }
                Ok(())
            },
            |remaining, total| events.push((remaining, total)),
        );

        assert_eq!(events, vec![(3, 3), (2, 3), (1, 3), (1, 3)]);
    }

    #[test]
    fn load_progress_reports_each_attempt() -> Result<()> {
        let mut session = FontSession::new();
        let mut events = Vec::new();

        let summary = session.load_fonts_with_progress(
            vec![
                PathBuf::from("missing_a.ttf"),
                PathBuf::from("missing_b.ttf"),
            ],
            |processed, total| events.push((processed, total)),
        )?;

        assert_eq!(summary.failed.len(), 2);
        assert_eq!(events, vec![(0, 2), (1, 2), (2, 2)]);
        Ok(())
    }
}
