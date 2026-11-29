use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
};

use ttf_parser::Face;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaceGlyphCheck {
    Supported { missing: BTreeSet<char> },
    NoCharacterInfo,
    ReadFailed(String),
}

#[derive(Default)]
pub struct GlyphCoverageChecker {
    file_cache: HashMap<PathBuf, Result<Vec<u8>, String>>,
}

impl GlyphCoverageChecker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn check_chars<'a, I>(&mut self, path: &Path, face_index: u32, chars: I) -> FaceGlyphCheck
    where
        I: IntoIterator<Item = &'a char>,
    {
        let data = match self.load_bytes(path) {
            Ok(bytes) => bytes,
            Err(err) => return FaceGlyphCheck::ReadFailed(err),
        };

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

    fn load_bytes(&mut self, path: &Path) -> Result<&[u8], String> {
        let entry = self
            .file_cache
            .entry(path.to_path_buf())
            .or_insert_with(|| fs::read(path).map_err(|err| err.to_string()));
        match entry {
            Ok(bytes) => Ok(bytes.as_slice()),
            Err(err) => Err(err.clone()),
        }
    }
}
