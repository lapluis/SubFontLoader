use std::{
    fmt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::Result;

use super::windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontLoadCancelledError;

impl fmt::Display for FontLoadCancelledError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("font load operation cancelled")
    }
}

impl std::error::Error for FontLoadCancelledError {}

pub fn is_font_load_cancelled(error: &anyhow::Error) -> bool {
    error.downcast_ref::<FontLoadCancelledError>().is_some()
}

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
    pub broadcast_warning: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UnloadSummary {
    pub unloaded: Vec<LoadedFont>,
    pub failed: Vec<FailedFont>,
    pub broadcast_warning: Option<String>,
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
        on_progress: F,
    ) -> Result<LoadSummary>
    where
        I: IntoIterator<Item = PathBuf>,
        F: FnMut(usize, usize),
    {
        self.load_fonts_with_progress_and_cancel(paths, on_progress, &AtomicBool::new(false))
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
        self.load_each_with_progress_and_cancel(
            paths,
            |path| windows::add_font_resource(path).map(|_| ()),
            windows::remove_font_resource,
            windows::broadcast_font_change,
            on_progress,
            cancel,
        )
    }

    fn load_each_with_progress_and_cancel<I, A, R, B, F>(
        &mut self,
        paths: I,
        mut add: A,
        mut remove: R,
        mut broadcast: B,
        mut on_progress: F,
        cancel: &AtomicBool,
    ) -> Result<LoadSummary>
    where
        I: IntoIterator<Item = PathBuf>,
        A: FnMut(&Path) -> Result<()>,
        R: FnMut(&Path) -> Result<()>,
        B: FnMut() -> Result<()>,
        F: FnMut(usize, usize),
    {
        let paths: Vec<PathBuf> = paths.into_iter().collect();
        let total = paths.len();
        let mut summary = LoadSummary::default();
        let mut newly_added = Vec::<LoadedFont>::new();

        on_progress(0, total);

        for (idx, path) in paths.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                self.rollback_batch(newly_added, &mut remove);
                return Err(FontLoadCancelledError.into());
            }

            match add(&path) {
                Ok(()) => {
                    let loaded = LoadedFont { path };
                    newly_added.push(loaded.clone());
                    summary.loaded.push(loaded);
                }
                Err(error) => summary.failed.push(FailedFont {
                    path,
                    error: format!("{error:#}"),
                }),
            }
            on_progress(idx + 1, total);
        }

        if cancel.load(Ordering::Relaxed) {
            self.rollback_batch(newly_added, &mut remove);
            return Err(FontLoadCancelledError.into());
        }

        self.loaded.extend(newly_added);

        if !summary.loaded.is_empty()
            && let Err(error) = broadcast()
        {
            summary.broadcast_warning = Some(format!(
                "failed to broadcast font-change notification after loading fonts: {error:#}"
            ));
        }

        Ok(summary)
    }

    fn rollback_batch<R>(&mut self, batch: Vec<LoadedFont>, remove: &mut R)
    where
        R: FnMut(&Path) -> Result<()>,
    {
        let mut retained = Vec::new();
        for font in batch.into_iter().rev() {
            if remove(&font.path).is_err() {
                retained.push(font);
            }
        }
        retained.reverse();
        self.loaded.extend(retained);
    }

    pub fn unload_all(&mut self) -> UnloadSummary {
        self.unload_all_with_progress(|_, _| {})
    }

    pub fn unload_all_with_progress<F>(&mut self, on_progress: F) -> UnloadSummary
    where
        F: FnMut(usize, usize),
    {
        let mut summary =
            self.unload_each_with_progress(windows::remove_font_resource, on_progress);

        if !summary.unloaded.is_empty()
            && let Err(error) = windows::broadcast_font_change()
        {
            summary.broadcast_warning = Some(format!(
                "failed to broadcast font-change notification after unloading fonts: {error:#}"
            ));
        }

        summary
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
        if self.loaded.is_empty() {
            return;
        }
        let summary = self.unload_all();
        for failure in summary.failed {
            eprintln!(
                "Failed to unload {}: {}",
                failure.path.display(),
                failure.error
            );
        }
        if let Some(warning) = summary.broadcast_warning {
            eprintln!("{warning}");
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

    #[test]
    fn cancelled_load_rolls_back_newly_added_fonts_in_reverse_and_retains_failed_rollbacks() {
        let mut session = session_with(&["preexisting.ttf"]);
        let cancel = AtomicBool::new(false);
        let removed_order = RefCell::new(Vec::new());
        let broadcasted = RefCell::new(false);

        let err = session
            .load_each_with_progress_and_cancel(
                vec![PathBuf::from("batch_1.ttf"), PathBuf::from("batch_2.ttf")],
                |path| {
                    if path == Path::new("batch_2.ttf") {
                        // Simulate cancellation occurring as the final font finishes adding
                        // (tests the post-loop pre-broadcast cancellation check!).
                        cancel.store(true, Ordering::Relaxed);
                    }
                    Ok(())
                },
                |path| {
                    removed_order.borrow_mut().push(path.to_path_buf());
                    if path == Path::new("batch_1.ttf") {
                        anyhow::bail!("locked by renderer");
                    }
                    Ok(())
                },
                || {
                    *broadcasted.borrow_mut() = true;
                    Ok(())
                },
                |_, _| {},
                &cancel,
            )
            .unwrap_err();

        assert!(is_font_load_cancelled(&err));
        assert!(!*broadcasted.borrow());
        assert_eq!(
            *removed_order.borrow(),
            vec![PathBuf::from("batch_2.ttf"), PathBuf::from("batch_1.ttf")]
        );
        // `preexisting.ttf` and `batch_1.ttf` (whose rollback removal failed) remain tracked.
        let tracked: Vec<_> = session.loaded.iter().map(|f| f.path.clone()).collect();
        assert_eq!(
            tracked,
            vec![
                PathBuf::from("preexisting.ttf"),
                PathBuf::from("batch_1.ttf")
            ]
        );
        // Prevent Drop from calling real Win32 RemoveFontResourceW on fake test paths.
        session.loaded.clear();
    }

    #[test]
    fn broadcast_failure_on_load_is_recorded_as_warning_instead_of_error() -> Result<()> {
        let mut session = FontSession::new();
        let cancel = AtomicBool::new(false);
        let summary = session.load_each_with_progress_and_cancel(
            vec![PathBuf::from("ok.ttf")],
            |_| Ok(()),
            |_| Ok(()),
            || anyhow::bail!("broadcast timed out"),
            |_, _| {},
            &cancel,
        )?;
        assert_eq!(summary.loaded.len(), 1);
        assert!(
            summary
                .broadcast_warning
                .as_deref()
                .is_some_and(|w| w.contains("broadcast timed out"))
        );
        session.loaded.clear();
        Ok(())
    }
}
