use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WeightRequest {
    #[default]
    Regular,
    Bold,
    Numeric(u16),
}

impl WeightRequest {
    pub fn target_weight(self) -> u16 {
        match self {
            Self::Regular => 400,
            Self::Bold => 700,
            Self::Numeric(weight) => weight,
        }
    }

    pub fn is_bold_flag(self) -> bool {
        match self {
            Self::Regular => false,
            Self::Bold => true,
            Self::Numeric(weight) => weight >= 612,
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Regular => "Regular (\\b0)".to_owned(),
            Self::Bold => "Bold (\\b1)".to_owned(),
            Self::Numeric(weight) => format!("Weight {weight} (\\b{weight})"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FontSpecRequest {
    pub font_name: String,
    pub weight: WeightRequest,
    pub is_italic: bool,
}

pub fn normalize_font_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut pending_space = false;
    let mut has_non_ascii = false;

    for ch in name.chars().filter(|&ch| ch != '\0').nfkc() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        if ch.is_ascii() {
            out.push(ch.to_ascii_lowercase());
        } else {
            has_non_ascii = true;
            out.push(ch);
        }
    }

    let lowered = if has_non_ascii {
        out.to_lowercase()
    } else {
        out
    };
    if let Some(stripped) = lowered.strip_prefix('@') {
        stripped.trim_start().to_owned()
    } else {
        lowered
    }
}

#[derive(Debug, Clone, Default)]
pub struct NormalizedFontSet {
    by_norm: BTreeMap<String, String>,
}

impl NormalizedFontSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, value: String) {
        let norm = normalize_font_name(&value);
        if norm.is_empty() {
            return;
        }
        self.by_norm.entry(norm).or_insert(value);
    }

    pub fn intern(&mut self, value: &str) -> String {
        let norm = normalize_font_name(value);
        if norm.is_empty() {
            return value.to_owned();
        }
        self.by_norm
            .entry(norm)
            .or_insert_with(|| value.to_owned())
            .clone()
    }

    pub fn canonicalize(&self, candidate: &str) -> String {
        let norm = normalize_font_name(candidate);
        if norm.is_empty() {
            return candidate.to_owned();
        }
        self.by_norm
            .get(&norm)
            .cloned()
            .unwrap_or_else(|| candidate.to_owned())
    }

    pub fn contains_norm(&self, norm: &str) -> bool {
        !norm.is_empty() && self.by_norm.contains_key(norm)
    }

    pub fn contains(&self, value: &str) -> bool {
        let norm = normalize_font_name(value);
        self.contains_norm(&norm)
    }

    pub fn extend_from_iter<'a>(&mut self, values: impl IntoIterator<Item = &'a str>) {
        for value in values {
            self.insert(value.to_owned());
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.by_norm.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    pub fn to_btree_set(&self) -> BTreeSet<String> {
        self.by_norm.values().cloned().collect()
    }

    pub fn into_btree_set(self) -> BTreeSet<String> {
        self.by_norm.into_values().collect()
    }
}

pub fn strip_windows_verbatim_prefix(path: &str) -> Cow<'_, str> {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        Cow::Owned(format!(r"\\{unc}"))
    } else if let Some(stripped) = path.strip_prefix(r"\\?\") {
        Cow::Borrowed(stripped)
    } else {
        Cow::Borrowed(path)
    }
}

#[cfg(test)]
mod tests {
    use super::{NormalizedFontSet, normalize_font_name, strip_windows_verbatim_prefix};

    #[test]
    fn normalize_font_name_strips_embedded_nuls_and_fullwidth_at_prefix() {
        assert_eq!(normalize_font_name(" \0＠Ｆoo\0  Bar\0 "), "foo bar");
        assert_eq!(normalize_font_name("@\0SimHei\0"), "simhei");
        assert_eq!(normalize_font_name("@  SimHei  "), "simhei");
        // Preserve contextual Unicode lowercasing (Greek final sigma) matching str::to_lowercase.
        assert_eq!(normalize_font_name("ΟΣ"), "ος");
        assert_eq!(normalize_font_name("ΟΣ"), normalize_font_name("ος"));
    }

    #[test]
    fn normalized_font_set_preserves_first_canonical_spelling() {
        let mut set = NormalizedFontSet::new();
        assert_eq!(set.intern("Source Han Sans"), "Source Han Sans");
        assert_eq!(set.intern("ＳＯＵＲＣＥ  HAN SANS"), "Source Han Sans");
        assert!(set.contains("source han sans"));
        assert_eq!(set.canonicalize("source han sans"), "Source Han Sans");
        assert_eq!(set.into_btree_set().len(), 1);
    }

    #[test]
    fn strip_windows_verbatim_prefix_handles_drive_and_unc() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\Fonts\Test.ttf"),
            r"C:\Fonts\Test.ttf"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\server\share\Test.ttf"),
            r"\\server\share\Test.ttf"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"C:\Fonts\Test.ttf"),
            r"C:\Fonts\Test.ttf"
        );
    }
}
