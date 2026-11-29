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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyleCandidate {
    pub index: usize,
    pub is_family_match: bool,
    pub weight_class: u16,
    pub is_bold: bool,
    pub is_italic: bool,
    pub num_glyphs: u16,
    pub has_cjk_name: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StyleMatchQuality {
    ClosestFallback,
    FauxOrSingleFallback,
    ExactFace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleMatchOutcome {
    pub selected_indices: Vec<usize>,
    pub quality: StyleMatchQuality,
    pub faux_bold_ineffective: bool,
}

pub fn select_style_candidates(
    candidates: &[StyleCandidate],
    total_family_faces: usize,
    weight_req: WeightRequest,
    italic_req: bool,
) -> Option<StyleMatchOutcome> {
    if candidates.is_empty() {
        return None;
    }

    let any_family_match = candidates.iter().any(|c| c.is_family_match);
    let distinct_styles = count_distinct_styles(candidates);

    // AssFontSubset direct-binding rule: a non-family (Full / PostScript) name that uniquely
    // identifies one face style within a multi-face family binds directly regardless of OS/2 flags.
    if !any_family_match && distinct_styles == 1 && total_family_faces > 1 {
        let target_style = (candidates[0].weight_class, candidates[0].is_italic);
        let selected_indices = candidates
            .iter()
            .filter(|c| (c.weight_class, c.is_italic) == target_style)
            .map(|c| c.index)
            .collect();
        return Some(StyleMatchOutcome {
            selected_indices,
            quality: StyleMatchQuality::ExactFace,
            faux_bold_ineffective: false,
        });
    }

    let single = distinct_styles == 1;
    let min_weight = candidates
        .iter()
        .map(|c| c.weight_class)
        .min()
        .unwrap_or(400);
    let max_weight = candidates
        .iter()
        .map(|c| c.weight_class)
        .max()
        .unwrap_or(400);
    let had_italic = candidates.iter().any(|c| c.is_italic);
    let had_true_bold = candidates.iter().any(|c| c.is_bold);

    let target_weight = weight_req.target_weight();
    let mut ordered = candidates.to_vec();
    ordered.sort_by_key(|c| {
        (
            if c.is_italic == italic_req { 0u8 } else { 1u8 },
            c.weight_class.abs_diff(target_weight),
        )
    });

    for candidate in &ordered {
        let mut faux_bold_ineffective = false;
        if is_style_match(
            candidate,
            weight_req,
            italic_req,
            single,
            min_weight,
            max_weight,
            had_italic,
            had_true_bold,
            &mut faux_bold_ineffective,
        ) {
            let winning_face = (candidate.weight_class, candidate.is_italic);
            let selected_indices = candidates
                .iter()
                .filter(|c| (c.weight_class, c.is_italic) == winning_face)
                .map(|c| c.index)
                .collect();
            let quality = classify_quality(candidate, weight_req, italic_req);
            return Some(StyleMatchOutcome {
                selected_indices,
                quality,
                faux_bold_ineffective,
            });
        }
    }

    // Loader fallback: no face passed strict IsMatch (e.g. \b550 when family only has 400 & 700,
    // or \i0 when family only has an Italic face). Select closest face so GDI still has the font.
    let fallback = ordered[0];
    let winning_face = (fallback.weight_class, fallback.is_italic);
    let selected_indices = candidates
        .iter()
        .filter(|c| (c.weight_class, c.is_italic) == winning_face)
        .map(|c| c.index)
        .collect();
    Some(StyleMatchOutcome {
        selected_indices,
        quality: StyleMatchQuality::ClosestFallback,
        faux_bold_ineffective: false,
    })
}

#[allow(clippy::too_many_arguments)]
fn is_style_match(
    candidate: &StyleCandidate,
    weight_req: WeightRequest,
    italic_req: bool,
    single: bool,
    min_weight: u16,
    max_weight: u16,
    had_italic: bool,
    had_true_bold: bool,
    faux_bold_ineffective: &mut bool,
) -> bool {
    let bold_match = match weight_req {
        WeightRequest::Regular => {
            if single {
                true
            } else if had_true_bold {
                !candidate.is_bold
            } else if min_weight < 550 {
                candidate.weight_class < 550
            } else {
                true
            }
        }
        WeightRequest::Bold => {
            if single {
                if candidate.weight_class >= 550 && !candidate.is_bold {
                    *faux_bold_ineffective = true;
                }
                true
            } else if had_true_bold {
                candidate.is_bold
            } else if max_weight >= 550 {
                candidate.weight_class >= 550
            } else {
                true
            }
        }
        WeightRequest::Numeric(requested) => candidate.weight_class == requested,
    };

    let italic_match = if italic_req {
        if candidate.is_italic || single || !had_italic {
            true
        } else {
            candidate.num_glyphs >= 6000 || candidate.has_cjk_name
        }
    } else {
        !candidate.is_italic
    };

    bold_match && italic_match
}

fn classify_quality(
    candidate: &StyleCandidate,
    weight_req: WeightRequest,
    italic_req: bool,
) -> StyleMatchQuality {
    let exact_bold = match weight_req {
        WeightRequest::Regular => !candidate.is_bold && candidate.weight_class < 550,
        WeightRequest::Bold => candidate.is_bold || candidate.weight_class >= 550,
        WeightRequest::Numeric(w) => candidate.weight_class == w,
    };
    let exact_italic = candidate.is_italic == italic_req;

    if exact_bold && exact_italic {
        StyleMatchQuality::ExactFace
    } else {
        StyleMatchQuality::FauxOrSingleFallback
    }
}

fn count_distinct_styles(candidates: &[StyleCandidate]) -> usize {
    let mut styles = Vec::<(u16, bool, bool)>::new();
    for c in candidates {
        let key = (c.weight_class, c.is_bold, c.is_italic);
        if !styles.contains(&key) {
            styles.push(key);
        }
    }
    styles.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_binds_unique_full_name_ignoring_broken_bold_flag() {
        let candidates = vec![StyleCandidate {
            index: 1,
            is_family_match: false,
            weight_class: 400,
            is_bold: false,
            is_italic: false,
            num_glyphs: 8000,
            has_cjk_name: true,
        }];
        let outcome =
            select_style_candidates(&candidates, 2, WeightRequest::Regular, false).unwrap();
        assert_eq!(outcome.selected_indices, vec![1]);
        assert_eq!(outcome.quality, StyleMatchQuality::ExactFace);
    }

    #[test]
    fn selects_bold_face_from_family_and_distinguishes_faux_fallback() {
        let regular = StyleCandidate {
            index: 0,
            is_family_match: true,
            weight_class: 400,
            is_bold: false,
            is_italic: false,
            num_glyphs: 1000,
            has_cjk_name: false,
        };
        let bold = StyleCandidate {
            index: 1,
            is_family_match: true,
            weight_class: 700,
            is_bold: true,
            is_italic: false,
            num_glyphs: 1000,
            has_cjk_name: false,
        };

        let multi =
            select_style_candidates(&[regular, bold], 2, WeightRequest::Bold, false).unwrap();
        assert_eq!(multi.selected_indices, vec![1]);
        assert_eq!(multi.quality, StyleMatchQuality::ExactFace);

        let single_faux =
            select_style_candidates(&[regular], 1, WeightRequest::Bold, false).unwrap();
        assert_eq!(single_faux.selected_indices, vec![0]);
        assert_eq!(single_faux.quality, StyleMatchQuality::FauxOrSingleFallback);
    }
}
