use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::OnceLock,
};

use crate::{
    font::{
        analyze_font_file, is_family_name_id,
        style_match::{StyleCandidate, StyleMatchQuality, select_style_candidates},
    },
    model::{WeightRequest, normalize_font_name},
};

static SYSTEM_FONT_LIBRARY: OnceLock<SystemFontLibrary> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct SystemFontFace {
    pub path: PathBuf,
    pub face_index: u32,
    pub primary_family_norm: String,
    pub display_name: String,
    pub weight_class: u16,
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
}

#[derive(Debug, Default)]
pub struct SystemFontLibrary {
    pub aliases: HashSet<String>,
    pub faces: Vec<SystemFontFace>,
    alias_to_faces: HashMap<String, Vec<(usize, bool)>>,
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
        let norm = normalize_font_name(font_name);
        if norm.is_empty() {
            return None;
        }

        let direct = self.match_norm(&norm, weight_req, italic_req);
        if direct
            .as_ref()
            .is_some_and(|m| m.quality == StyleMatchQuality::ExactFace)
        {
            return direct;
        }

        // ListAssFonts style-suffix redirect fallback (e.g. family "Arial" + \b1 -> "Arial Bold")
        if let Some(suffixed) = style_redirect_suffix(weight_req, italic_req) {
            let suffixed_norm = normalize_font_name(&format!("{font_name}{suffixed}"));
            if let Some(redirected) = self.match_norm(&suffixed_norm, WeightRequest::Regular, false)
            {
                return Some(SystemStyleMatch {
                    face: redirected.face,
                    quality: StyleMatchQuality::ExactFace,
                    faux_bold_ineffective: false,
                });
            }
        }

        direct
    }

    fn match_norm(
        &self,
        norm: &str,
        weight_req: WeightRequest,
        italic_req: bool,
    ) -> Option<SystemStyleMatch> {
        let entries = self.alias_to_faces.get(norm)?;
        if entries.is_empty() {
            return None;
        }

        let mut candidates = Vec::with_capacity(entries.len());
        let mut max_family_faces = 1usize;

        for &(face_idx, is_family_match) in entries {
            let face = &self.faces[face_idx];
            let fam_count = self
                .family_face_counts
                .get(&face.primary_family_norm)
                .copied()
                .unwrap_or(1);
            max_family_faces = max_family_faces.max(fam_count);
            candidates.push(StyleCandidate {
                index: face_idx,
                is_family_match,
                weight_class: face.weight_class,
                is_bold: face.is_bold,
                is_italic: face.is_italic,
                num_glyphs: face.num_glyphs,
                has_cjk_name: face.has_cjk_name,
            });
        }

        let outcome =
            select_style_candidates(&candidates, max_family_faces, weight_req, italic_req)?;
        let best_idx = *outcome
            .selected_indices
            .iter()
            .max_by_key(|&&idx| self.faces[idx].font_revision)?;

        Some(SystemStyleMatch {
            face: self.faces[best_idx].clone(),
            quality: outcome.quality,
            faux_bold_ineffective: outcome.faux_bold_ineffective,
        })
    }
}

pub fn cached_system_font_library_with<F>(discover_paths: F) -> &'static SystemFontLibrary
where
    F: FnOnce() -> Vec<PathBuf>,
{
    SYSTEM_FONT_LIBRARY.get_or_init(|| SystemFontLibrary::from_paths(&discover_paths()))
}

fn style_redirect_suffix(weight_req: WeightRequest, italic_req: bool) -> Option<&'static str> {
    let bold = weight_req.is_bold_flag();
    match (bold, italic_req) {
        (true, true) => Some(" Bold Italic"),
        (true, false) => Some(" Bold"),
        (false, true) => Some(" Italic"),
        (false, false) => None,
    }
}

impl SystemFontLibrary {
    pub fn from_paths(candidate_paths: &[PathBuf]) -> Self {
        let mut lib = SystemFontLibrary::default();
        let mut family_distinct_styles: HashMap<String, HashSet<(u16, bool)>> = HashMap::new();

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
                        .insert((weight_class, face.is_italic));
                }

                let mut face_family_norms = Vec::new();
                let mut seen_face_alias = HashSet::new();
                for alias in face.aliases {
                    let normalized = normalize_font_name(&alias.value);
                    if normalized.is_empty() {
                        continue;
                    }
                    lib.aliases.insert(normalized.clone());
                    let is_fam = is_family_name_id(alias.name_id);
                    if is_fam {
                        face_family_norms.push(normalized.clone());
                    }
                    if seen_face_alias.insert((normalized.clone(), is_fam)) {
                        lib.alias_to_faces
                            .entry(normalized)
                            .or_default()
                            .push((face_idx, is_fam));
                    }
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
