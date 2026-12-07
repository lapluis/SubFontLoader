use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    path::PathBuf,
    sync::{Arc, RwLock},
};

use crate::{
    font::{
        analyze_font_file, is_family_name_id, is_gdi_family_name_id,
        style_match::{
            SpecMatchCandidate, StyleCandidate, StyleMatchQuality, format_style_fallback_warning,
            resolve_spec_with_fallbacks, select_style_candidates,
        },
    },
    model::{FontSpecRequest, WeightRequest, normalize_font_name},
};

static SYSTEM_FONT_LIBRARY: RwLock<Option<Arc<SystemFontLibrary>>> = RwLock::new(None);

#[derive(Debug, Clone)]
pub struct SystemFontFace {
    pub path: PathBuf,
    pub face_index: u32,
    pub primary_family_norm: String,
    pub display_name: String,
    pub weight_class: u16,
    pub width_class: u16,
    pub is_bold: bool,
    pub is_italic: bool,
    pub num_glyphs: u16,
    pub font_revision: u32,
    pub has_cjk_name: bool,
}

#[derive(Debug, Clone)]
pub struct SystemStyleMatch {
    pub face: SystemFontFace,
    pub quality: StyleMatchQuality,
    pub faux_bold_ineffective: bool,
    pub style_warning: Option<String>,
}

impl SpecMatchCandidate for SystemStyleMatch {
    fn quality(&self) -> StyleMatchQuality {
        self.quality
    }

    fn weight_class(&self) -> u16 {
        self.face.weight_class
    }

    fn is_italic(&self) -> bool {
        self.face.is_italic
    }

    fn matched_name(&self) -> &str {
        &self.face.display_name
    }

    fn set_quality_and_warning(&mut self, quality: StyleMatchQuality, warning: Option<String>) {
        self.quality = quality;
        if warning.is_none() {
            self.faux_bold_ineffective = false;
        }
        self.style_warning = warning;
    }
}

#[derive(Debug, Clone, Copy)]
struct AliasFaceBinding {
    face_idx: usize,
    is_family_match: bool,
    is_gdi_family_match: bool,
}

#[derive(Debug, Default)]
pub struct SystemFontLibrary {
    pub aliases: HashSet<String>,
    pub faces: Vec<SystemFontFace>,
    alias_to_faces: HashMap<String, Vec<AliasFaceBinding>>,
    family_face_counts: HashMap<String, usize>,
    real_bold_families: HashSet<String>,
    real_italic_families: HashSet<String>,
    real_bold_italic_families: HashSet<String>,
}

impl SystemFontLibrary {
    pub fn contains_alias(&self, normalized_alias: &str) -> bool {
        self.aliases.contains(normalized_alias)
    }

    pub fn has_real_bold_face(&self, base_family_norm: &str) -> bool {
        self.real_bold_families.contains(base_family_norm)
    }

    pub fn has_real_italic_face(&self, base_family_norm: &str) -> bool {
        self.real_italic_families.contains(base_family_norm)
    }

    pub fn has_real_bold_italic_face(&self, base_family_norm: &str) -> bool {
        self.real_bold_italic_families.contains(base_family_norm)
    }

    pub fn match_spec(
        &self,
        font_name: &str,
        weight_req: WeightRequest,
        italic_req: bool,
    ) -> Option<SystemStyleMatch> {
        if normalize_font_name(font_name).is_empty() {
            return None;
        }
        let req = FontSpecRequest {
            font_name: font_name.to_owned(),
            weight: weight_req,
            is_italic: italic_req,
        };
        let Ok(matched) =
            resolve_spec_with_fallbacks::<_, Infallible, _>(&req, |lookup_name, r| {
                Ok(self.match_exact_name(lookup_name, r))
            });
        matched
    }

    fn match_exact_name(
        &self,
        lookup_name: &str,
        req: &FontSpecRequest,
    ) -> Option<SystemStyleMatch> {
        let norm = normalize_font_name(lookup_name);
        if norm.is_empty() {
            return None;
        }
        let entries = self.alias_to_faces.get(&norm)?;
        if entries.is_empty() {
            return None;
        }

        let mut candidates = Vec::with_capacity(entries.len());
        let mut max_family_faces = 1usize;

        for binding in entries {
            let face = &self.faces[binding.face_idx];
            let fam_count = self
                .family_face_counts
                .get(&face.primary_family_norm)
                .copied()
                .unwrap_or(1);
            max_family_faces = max_family_faces.max(fam_count);
            candidates.push(StyleCandidate {
                index: binding.face_idx,
                is_family_match: binding.is_family_match,
                is_gdi_family_match: binding.is_gdi_family_match,
                weight_class: face.weight_class,
                width_class: face.width_class,
                is_bold: face.is_bold,
                is_italic: face.is_italic,
                num_glyphs: face.num_glyphs,
                has_cjk_name: face.has_cjk_name,
            });
        }

        let outcome =
            select_style_candidates(&candidates, max_family_faces, req.weight, req.is_italic)?;
        let best_idx = *outcome
            .selected_indices
            .iter()
            .max_by_key(|&&idx| self.faces[idx].font_revision)?;
        let face = self.faces[best_idx].clone();
        let style_warning = format_style_fallback_warning(
            req,
            &outcome,
            &face.display_name,
            face.weight_class,
            face.is_italic,
        );

        Some(SystemStyleMatch {
            face,
            quality: outcome.quality,
            faux_bold_ineffective: outcome.faux_bold_ineffective,
            style_warning,
        })
    }

    pub fn from_paths(candidate_paths: &[PathBuf]) -> Self {
        let mut lib = SystemFontLibrary::default();
        let mut family_distinct_styles: HashMap<String, HashSet<(u16, bool, u16)>> = HashMap::new();

        for font_path in candidate_paths {
            let Ok(analysis) = analyze_font_file(font_path) else {
                continue;
            };

            for face in analysis.faces {
                let primary_family_norm = face
                    .family_name
                    .as_deref()
                    .or(face.full_name.as_deref())
                    .or(face.postscript_name.as_deref())
                    .map(normalize_font_name)
                    .unwrap_or_default();
                let display_name = face
                    .full_name
                    .clone()
                    .or_else(|| face.family_name.clone())
                    .or_else(|| face.postscript_name.clone())
                    .unwrap_or_else(|| font_path.display().to_string());
                let weight_class = face.weight_class.unwrap_or(400);
                let is_bold_face = face.is_bold || weight_class >= 600;

                let face_idx = lib.faces.len();
                lib.faces.push(SystemFontFace {
                    path: font_path.clone(),
                    face_index: face.face_index,
                    primary_family_norm: primary_family_norm.clone(),
                    display_name,
                    weight_class,
                    width_class: face.width_class,
                    is_bold: face.is_bold,
                    is_italic: face.is_italic,
                    num_glyphs: face.num_glyphs,
                    font_revision: face.font_revision,
                    has_cjk_name: face.has_cjk_name,
                });

                if !primary_family_norm.is_empty() {
                    family_distinct_styles
                        .entry(primary_family_norm)
                        .or_default()
                        .insert((weight_class, face.is_italic, face.width_class));
                }

                let mut face_family_norms = Vec::new();
                // Fold all aliases of this single face by normalized name so each face_idx
                // appears at most once per normalized alias key.
                let mut folded_face_aliases: HashMap<String, (bool, bool)> = HashMap::new();
                for alias in face.aliases {
                    let normalized = normalize_font_name(&alias.value);
                    if normalized.is_empty() {
                        continue;
                    }
                    lib.aliases.insert(normalized.clone());
                    let is_fam = is_family_name_id(alias.name_id);
                    let is_gdi_fam = is_gdi_family_name_id(alias.name_id);
                    if is_fam {
                        face_family_norms.push(normalized.clone());
                    }
                    let flags = folded_face_aliases.entry(normalized).or_default();
                    flags.0 |= is_fam;
                    flags.1 |= is_gdi_fam;
                }

                for (normalized, (is_family_match, is_gdi_family_match)) in folded_face_aliases {
                    lib.alias_to_faces
                        .entry(normalized)
                        .or_default()
                        .push(AliasFaceBinding {
                            face_idx,
                            is_family_match,
                            is_gdi_family_match,
                        });
                }

                for fam_norm in face_family_norms {
                    if is_bold_face && face.is_italic {
                        lib.real_bold_italic_families.insert(fam_norm);
                    } else if is_bold_face {
                        lib.real_bold_families.insert(fam_norm);
                    } else if face.is_italic {
                        lib.real_italic_families.insert(fam_norm);
                    }
                }
            }
        }

        for (fam, styles) in family_distinct_styles {
            lib.family_face_counts.insert(fam, styles.len());
        }

        lib
    }
}

pub fn cached_system_font_library_with<F>(discover_paths: F) -> Arc<SystemFontLibrary>
where
    F: FnOnce() -> Vec<PathBuf>,
{
    if let Ok(guard) = SYSTEM_FONT_LIBRARY.read()
        && let Some(lib) = guard.as_ref()
    {
        return Arc::clone(lib);
    }

    let built = Arc::new(SystemFontLibrary::from_paths(&discover_paths()));
    if let Ok(mut guard) = SYSTEM_FONT_LIBRARY.write() {
        if let Some(existing) = guard.as_ref() {
            return Arc::clone(existing);
        }
        *guard = Some(Arc::clone(&built));
    }
    built
}

pub fn invalidate_system_font_library() {
    if let Ok(mut guard) = SYSTEM_FONT_LIBRARY.write() {
        *guard = None;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn system_font_library_cache_reloads_after_invalidation() {
        invalidate_system_font_library();
        let calls = AtomicUsize::new(0);

        let first = cached_system_font_library_with(|| {
            calls.fetch_add(1, Ordering::SeqCst);
            Vec::new()
        });
        let second = cached_system_font_library_with(|| {
            calls.fetch_add(1, Ordering::SeqCst);
            Vec::new()
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(Arc::ptr_eq(&first, &second));

        invalidate_system_font_library();
        let third = cached_system_font_library_with(|| {
            calls.fetch_add(1, Ordering::SeqCst);
            Vec::new()
        });
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(!Arc::ptr_eq(&first, &third));
        invalidate_system_font_library();
    }
}
