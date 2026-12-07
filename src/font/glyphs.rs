use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
};

use ttf_parser::Face;

const DEFAULT_MAX_CACHE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaceGlyphCheck {
    Supported { missing: BTreeSet<char> },
    NoCharacterInfo,
    ReadFailed(String),
}

pub struct GlyphCoverageChecker {
    file_cache: HashMap<PathBuf, Result<Vec<u8>, String>>,
    fifo_order: VecDeque<PathBuf>,
    cached_bytes: usize,
    max_cache_bytes: usize,
}

impl Default for GlyphCoverageChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl GlyphCoverageChecker {
    pub fn new() -> Self {
        Self::with_max_cache_bytes(DEFAULT_MAX_CACHE_BYTES)
    }

    fn with_max_cache_bytes(max_cache_bytes: usize) -> Self {
        Self {
            file_cache: HashMap::new(),
            fifo_order: VecDeque::new(),
            cached_bytes: 0,
            max_cache_bytes,
        }
    }

    pub fn cache_font_bytes(&mut self, path: PathBuf, bytes: Vec<u8>) {
        if bytes.len() > self.max_cache_bytes {
            return;
        }
        if matches!(self.file_cache.get(&path), Some(Ok(_))) {
            return;
        }

        self.evict_until_fits(bytes.len());
        self.cached_bytes += bytes.len();
        self.file_cache.insert(path.clone(), Ok(bytes));
        self.fifo_order.push_back(path);
    }

    pub fn check_chars<'a, I>(&mut self, path: &Path, face_index: u32, chars: I) -> FaceGlyphCheck
    where
        I: IntoIterator<Item = &'a char>,
    {
        if let Some(existing) = self.file_cache.get(path) {
            return match existing {
                Ok(bytes) => check_face_chars(bytes, path, face_index, chars),
                Err(err) => FaceGlyphCheck::ReadFailed(err.clone()),
            };
        }

        match fs::read(path) {
            Ok(bytes) => {
                if bytes.len() > self.max_cache_bytes {
                    return check_face_chars(&bytes, path, face_index, chars);
                }
                let key = path.to_path_buf();
                self.cache_font_bytes(key.clone(), bytes);
                let data = self
                    .file_cache
                    .get(&key)
                    .and_then(|res| res.as_deref().ok())
                    .expect("just inserted within cache budget");
                check_face_chars(data, path, face_index, chars)
            }
            Err(err) => {
                let msg = err.to_string();
                self.file_cache.insert(path.to_path_buf(), Err(msg.clone()));
                FaceGlyphCheck::ReadFailed(msg)
            }
        }
    }

    fn evict_until_fits(&mut self, incoming_bytes: usize) {
        while self.cached_bytes.saturating_add(incoming_bytes) > self.max_cache_bytes {
            let Some(oldest) = self.fifo_order.pop_front() else {
                self.cached_bytes = 0;
                break;
            };
            if let Some(Ok(removed)) = self.file_cache.remove(&oldest) {
                self.cached_bytes = self.cached_bytes.saturating_sub(removed.len());
            }
        }
    }
}

fn check_face_chars<'a, I>(data: &[u8], path: &Path, face_index: u32, chars: I) -> FaceGlyphCheck
where
    I: IntoIterator<Item = &'a char>,
{
    let Ok(face) = Face::parse(data, face_index) else {
        return FaceGlyphCheck::ReadFailed(format!(
            "failed to parse face #{face_index} in {}",
            path.display()
        ));
    };

    let has_unicode_cmap = face
        .tables()
        .cmap
        .is_some_and(|cmap| cmap.subtables.into_iter().any(|sub| sub.is_unicode()));

    if !has_unicode_cmap {
        return FaceGlyphCheck::NoCharacterInfo;
    }

    let mut missing = BTreeSet::new();
    for &ch in chars {
        if ch.is_whitespace() {
            continue;
        }
        if face.glyph_index(ch).is_none() {
            missing.insert(ch);
        }
    }

    FaceGlyphCheck::Supported { missing }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_cache_evicts_oldest_entries_and_skips_oversized_buffers() {
        let mut checker = GlyphCoverageChecker::with_max_cache_bytes(10);
        checker.cache_font_bytes(PathBuf::from("a.ttf"), vec![1; 6]);
        assert_eq!(checker.cached_bytes, 6);

        // Oversized buffer (> 10 bytes) is ignored without evicting `a.ttf`.
        checker.cache_font_bytes(PathBuf::from("huge.ttc"), vec![9; 20]);
        assert_eq!(checker.cached_bytes, 6);
        assert!(checker.file_cache.contains_key(Path::new("a.ttf")));

        // Inserting `b.ttf` (6 bytes) evicts `a.ttf` via FIFO to stay <= 10 bytes.
        checker.cache_font_bytes(PathBuf::from("b.ttf"), vec![2; 6]);
        assert_eq!(checker.cached_bytes, 6);
        assert!(!checker.file_cache.contains_key(Path::new("a.ttf")));
        assert!(checker.file_cache.contains_key(Path::new("b.ttf")));
    }
}
