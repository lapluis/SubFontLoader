use std::collections::HashSet;

use crate::{
    font::format_font_revision,
    model::{FontSpecRequest, WeightRequest, normalize_font_name},
};

pub const NORMAL_WIDTH_CLASS: u16 = 5;

#[derive(Debug, Default)]
pub struct RealStyleIndex {
    bold_families: HashSet<String>,
    italic_families: HashSet<String>,
    bold_italic_families: HashSet<String>,
}

impl RealStyleIndex {
    pub fn record_family(&mut self, family_norm: String, is_bold_face: bool, is_italic: bool) {
        if is_bold_face && is_italic {
            self.bold_italic_families.insert(family_norm);
        } else if is_bold_face {
            self.bold_families.insert(family_norm);
        } else if is_italic {
            self.italic_families.insert(family_norm);
        }
    }

    pub fn has_real_bold(&self, base_family_norm: &str) -> bool {
        self.bold_families.contains(base_family_norm)
    }

    pub fn has_real_italic(&self, base_family_norm: &str) -> bool {
        self.italic_families.contains(base_family_norm)
    }

    pub fn has_real_bold_italic(&self, base_family_norm: &str) -> bool {
        self.bold_italic_families.contains(base_family_norm)
    }

    pub fn has_real_style(
        &self,
        base_family_norm: &str,
        need_bold: bool,
        need_italic: bool,
    ) -> bool {
        match (need_bold, need_italic) {
            (true, true) => self.has_real_bold_italic(base_family_norm),
            (true, false) => self.has_real_bold(base_family_norm),
            (false, true) => self.has_real_italic(base_family_norm),
            (false, false) => false,
        }
    }
}

pub fn format_duplicate_conflict_detail(
    selected_label: &str,
    selected_revision: u32,
    skipped: &[(String, u32)],
) -> String {
    let skipped_text = skipped
        .iter()
        .map(|(label, rev)| format!("{label} ({})", format_font_revision(*rev)))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Selected {selected_label} ({}) by higher version / newer timestamp; skipped duplicate(s): {skipped_text}",
        format_font_revision(selected_revision),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyleCandidate {
    pub index: usize,
    pub is_family_match: bool,
    pub is_gdi_family_match: bool,
    pub weight_class: u16,
    pub width_class: u16,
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

pub trait SpecMatchCandidate {
    fn quality(&self) -> StyleMatchQuality;
    fn weight_class(&self) -> u16;
    fn is_italic(&self) -> bool;
    fn matched_name(&self) -> &str;
    fn set_quality_and_warning(&mut self, quality: StyleMatchQuality, warning: Option<String>);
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
        let best = candidates
            .iter()
            .min_by_key(|c| {
                (
                    c.width_class.abs_diff(NORMAL_WIDTH_CLASS),
                    u8::from(!c.is_gdi_family_match),
                )
            })
            .expect("candidates is non-empty");
        let target_style = (
            best.weight_class,
            best.is_bold,
            best.is_italic,
            best.width_class,
        );
        let selected_indices = candidates
            .iter()
            .filter(|c| (c.weight_class, c.is_bold, c.is_italic, c.width_class) == target_style)
            .map(|c| c.index)
            .collect();
        return Some(StyleMatchOutcome {
            selected_indices,
            quality: StyleMatchQuality::ExactFace,
            faux_bold_ineffective: false,
        });
    }

    let stats = FamilyStats {
        single: distinct_styles == 1,
        min_weight: candidates
            .iter()
            .map(|c| c.weight_class)
            .min()
            .unwrap_or(400),
        max_weight: candidates
            .iter()
            .map(|c| c.weight_class)
            .max()
            .unwrap_or(400),
        had_italic: candidates.iter().any(|c| c.is_italic),
        had_true_bold: candidates.iter().any(|c| c.is_bold),
    };

    let target_weight = weight_req.target_weight();
    let mut ordered = candidates.to_vec();
    ordered.sort_by_key(|c| {
        (
            u8::from(c.is_italic != italic_req),
            c.weight_class.abs_diff(target_weight),
            u8::from(!c.is_gdi_family_match),
            c.width_class.abs_diff(NORMAL_WIDTH_CLASS),
        )
    });

    for candidate in &ordered {
        let mut faux_bold_ineffective = false;
        if is_style_match(
            candidate,
            weight_req,
            italic_req,
            stats,
            &mut faux_bold_ineffective,
        ) {
            let winning_face = winning_face_key(candidate);
            let selected_indices = candidates
                .iter()
                .filter(|c| winning_face_key(c) == winning_face)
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
    let winning_face = winning_face_key(&fallback);
    let selected_indices = candidates
        .iter()
        .filter(|c| winning_face_key(c) == winning_face)
        .map(|c| c.index)
        .collect();
    Some(StyleMatchOutcome {
        selected_indices,
        quality: StyleMatchQuality::ClosestFallback,
        faux_bold_ineffective: false,
    })
}

pub fn resolve_spec_with_fallbacks<T, E, F>(
    req: &FontSpecRequest,
    mut lookup: F,
) -> Result<Option<T>, E>
where
    T: SpecMatchCandidate,
    F: FnMut(&str, &FontSpecRequest) -> Result<Option<T>, E>,
{
    let direct = lookup(&req.font_name, req)?;
    if direct
        .as_ref()
        .is_some_and(|res| res.quality() == StyleMatchQuality::ExactFace)
    {
        return Ok(direct);
    }

    // ListAssFonts style-suffix redirect (e.g. "Family" + \b1 -> "Family Bold")
    let mut redirected_fallback = None;
    if let Some(suffix) = style_redirect_suffix(req.weight, req.is_italic) {
        let suffixed = format!("{}{suffix}", req.font_name);
        if let Some(mut redirected) = lookup(&suffixed, req)? {
            if let WeightRequest::Numeric(requested) = req.weight
                && redirected.weight_class() != requested
            {
                let warn = format_closest_fallback_warning(
                    &req.font_name,
                    req.weight,
                    req.is_italic,
                    redirected.matched_name(),
                    redirected.weight_class(),
                    redirected.is_italic(),
                );
                redirected.set_quality_and_warning(StyleMatchQuality::ClosestFallback, Some(warn));
            } else if redirected.quality() == StyleMatchQuality::ExactFace {
                redirected.set_quality_and_warning(StyleMatchQuality::ExactFace, None);
            }

            if redirected.quality() == StyleMatchQuality::ExactFace {
                return Ok(Some(redirected));
            }
            redirected_fallback = Some(redirected);
        }
    }

    if direct.is_some() {
        return Ok(direct);
    }
    if redirected_fallback.is_some() {
        return Ok(redirected_fallback);
    }

    // Fallback for explicit " Regular" anti-pattern (e.g. "Noto Sans CJK SC Regular" -> "Noto Sans CJK SC")
    if let Some(stripped) = strip_explicit_regular_suffix(&req.font_name) {
        return lookup(&stripped, req);
    }

    Ok(None)
}

pub fn style_redirect_suffix(weight_req: WeightRequest, italic_req: bool) -> Option<&'static str> {
    let bold = weight_req.is_bold_flag();
    match (bold, italic_req) {
        (true, true) => Some(" Bold Italic"),
        (true, false) => Some(" Bold"),
        (false, true) => Some(" Italic"),
        (false, false) => None,
    }
}

pub fn strip_explicit_regular_suffix(name: &str) -> Option<String> {
    let trimmed = name.trim();
    let (base, last_token) = trimmed.rsplit_once(char::is_whitespace)?;
    let base = base.trim_end();
    if base.is_empty() || last_token.starts_with('@') || last_token.starts_with('＠') {
        return None;
    }
    (normalize_font_name(last_token) == "regular").then(|| base.to_owned())
}

pub fn format_style_fallback_warning(
    req: &FontSpecRequest,
    outcome: &StyleMatchOutcome,
    matched_name: &str,
    weight_class: u16,
    is_italic: bool,
) -> Option<String> {
    if outcome.faux_bold_ineffective {
        Some(format!(
            "Font '{}' uses \\b1 on single heavy face '{}' (weight {}), which cannot synthesize faux bold",
            req.font_name, matched_name, weight_class
        ))
    } else if outcome.quality == StyleMatchQuality::ClosestFallback {
        Some(format_closest_fallback_warning(
            &req.font_name,
            req.weight,
            req.is_italic,
            matched_name,
            weight_class,
            is_italic,
        ))
    } else {
        None
    }
}

pub fn format_closest_fallback_warning(
    requested_name: &str,
    weight_req: WeightRequest,
    italic_req: bool,
    matched_name: &str,
    matched_weight: u16,
    matched_italic: bool,
) -> String {
    format!(
        "Font '{}' requested ({}, italic={}) had no exact style match; fell back to '{}' (weight {}, italic={})",
        requested_name,
        weight_req.label(),
        italic_req,
        matched_name,
        matched_weight,
        matched_italic
    )
}

fn winning_face_key(candidate: &StyleCandidate) -> (u16, bool, bool, bool, u16) {
    (
        candidate.weight_class,
        candidate.is_bold,
        candidate.is_italic,
        candidate.is_gdi_family_match,
        candidate.width_class,
    )
}

#[derive(Clone, Copy)]
struct FamilyStats {
    single: bool,
    min_weight: u16,
    max_weight: u16,
    had_italic: bool,
    had_true_bold: bool,
}

fn is_style_match(
    candidate: &StyleCandidate,
    weight_req: WeightRequest,
    italic_req: bool,
    stats: FamilyStats,
    faux_bold_ineffective: &mut bool,
) -> bool {
    let bold_match = match weight_req {
        WeightRequest::Regular => {
            if stats.single {
                true
            } else if stats.had_true_bold {
                !candidate.is_bold
            } else if stats.min_weight < 550 {
                candidate.weight_class < 550
            } else {
                true
            }
        }
        WeightRequest::Bold => {
            if stats.single {
                if candidate.weight_class >= 550 && !candidate.is_bold {
                    *faux_bold_ineffective = true;
                }
                true
            } else if stats.had_true_bold {
                candidate.is_bold
            } else if stats.max_weight >= 550 {
                candidate.weight_class >= 550
            } else {
                true
            }
        }
        WeightRequest::Numeric(requested) => candidate.weight_class == requested,
    };

    let italic_match = if italic_req {
        if candidate.is_italic || stats.single || !stats.had_italic {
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
    let mut styles = Vec::<(u16, bool, bool, u16)>::new();
    for c in candidates {
        let key = (c.weight_class, c.is_bold, c.is_italic, c.width_class);
        if !styles.contains(&key) {
            styles.push(key);
        }
    }
    styles.len()
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use super::*;

    #[derive(Debug, Clone)]
    struct DummyMatch {
        matched_name: String,
        weight_class: u16,
        is_italic: bool,
        quality: StyleMatchQuality,
        warning: Option<String>,
    }

    impl SpecMatchCandidate for DummyMatch {
        fn quality(&self) -> StyleMatchQuality {
            self.quality
        }

        fn weight_class(&self) -> u16 {
            self.weight_class
        }

        fn is_italic(&self) -> bool {
            self.is_italic
        }

        fn matched_name(&self) -> &str {
            &self.matched_name
        }

        fn set_quality_and_warning(&mut self, quality: StyleMatchQuality, warning: Option<String>) {
            self.quality = quality;
            self.warning = warning;
        }
    }

    #[test]
    fn direct_binds_unique_full_name_ignoring_broken_bold_flag() {
        let candidates = vec![StyleCandidate {
            index: 1,
            is_family_match: false,
            is_gdi_family_match: false,
            weight_class: 400,
            width_class: NORMAL_WIDTH_CLASS,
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
            is_gdi_family_match: true,
            weight_class: 400,
            width_class: NORMAL_WIDTH_CLASS,
            is_bold: false,
            is_italic: false,
            num_glyphs: 1000,
            has_cjk_name: false,
        };
        let bold = StyleCandidate {
            index: 1,
            is_family_match: true,
            is_gdi_family_match: true,
            weight_class: 700,
            width_class: NORMAL_WIDTH_CLASS,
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

    #[test]
    fn prefers_gdi_family_and_normal_width_without_merging_narrow_into_duplicates() {
        // Simulates Arial Narrow (TYPOGRAPHIC_FAMILY="Arial", FAMILY="Arial Narrow", width=3)
        // competing with Arial Regular (FAMILY="Arial", width=5).
        let narrow = StyleCandidate {
            index: 0,
            is_family_match: true,
            is_gdi_family_match: false,
            weight_class: 400,
            width_class: 3,
            is_bold: false,
            is_italic: false,
            num_glyphs: 1200,
            has_cjk_name: false,
        };
        let regular = StyleCandidate {
            index: 1,
            is_family_match: true,
            is_gdi_family_match: true,
            weight_class: 400,
            width_class: 5,
            is_bold: false,
            is_italic: false,
            num_glyphs: 1200,
            has_cjk_name: false,
        };

        let outcome =
            select_style_candidates(&[narrow, regular], 2, WeightRequest::Regular, false).unwrap();
        assert_eq!(outcome.selected_indices, vec![1]);
        assert_eq!(outcome.quality, StyleMatchQuality::ExactFace);
    }

    #[test]
    fn resolve_spec_with_fallbacks_preserves_true_quality_and_handles_fullwidth_regular() {
        // 1. Suffixed lookup that only yields ClosestFallback must NOT be promoted to ExactFace,
        //    but is still kept if direct lookup found nothing.
        let req = FontSpecRequest {
            font_name: "OnlyBoldItalic".to_owned(),
            weight: WeightRequest::Bold,
            is_italic: false,
        };
        let res = resolve_spec_with_fallbacks::<_, Infallible, _>(&req, |name, _| {
            if name == "OnlyBoldItalic Bold" {
                Ok(Some(DummyMatch {
                    matched_name: "OnlyBoldItalic Bold".to_owned(),
                    weight_class: 700,
                    is_italic: true,
                    quality: StyleMatchQuality::ClosestFallback,
                    warning: Some("fallback".to_owned()),
                }))
            } else {
                Ok(None)
            }
        })
        .unwrap()
        .expect("fallback kept when direct is None");
        assert_eq!(res.quality, StyleMatchQuality::ClosestFallback);
        assert!(res.warning.is_some());

        // 2. Numeric(\b750) must not be falsely promoted to ExactFace by a weight-700 " Bold" redirect.
        let num_req = FontSpecRequest {
            font_name: "TestSans".to_owned(),
            weight: WeightRequest::Numeric(750),
            is_italic: false,
        };
        let num_res = resolve_spec_with_fallbacks::<_, Infallible, _>(&num_req, |name, _| {
            if name == "TestSans Bold" {
                Ok(Some(DummyMatch {
                    matched_name: "TestSans Bold".to_owned(),
                    weight_class: 700,
                    is_italic: false,
                    quality: StyleMatchQuality::ExactFace,
                    warning: None,
                }))
            } else {
                Ok(None)
            }
        })
        .unwrap()
        .expect("numeric fallback kept");
        assert_eq!(num_res.quality, StyleMatchQuality::ClosestFallback);
        assert!(num_res.warning.is_some());

        // 3. Fullwidth " Ｒｅｇｕｌａｒ" suffix strips cleanly.
        assert_eq!(
            strip_explicit_regular_suffix("Noto Sans CJK SC Ｒｅｇｕｌａｒ"),
            Some("Noto Sans CJK SC".to_owned())
        );
    }
}
