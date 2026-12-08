use std::{
    collections::{HashMap, HashSet},
    sync::OnceLock,
};

use crate::model::normalize_font_name;

use super::{
    contains_ci_ascii,
    diagnostics::{SubtitleWarning, SubtitleWarningKind},
};

pub trait RealStyleLookup {
    fn has_real_style(&self, base_family: &str, need_bold: bool, need_italic: bool) -> bool;
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FontUsageContext {
    pub font_name: String,
    pub is_vertical: bool,
    pub encoding: u16,
    pub is_from_style_or_reset: bool,
    pub first_line: usize,
}

const JAPANESE_FOUNDRY_PREFIXES: &[&str] = &["A-OTF", "FOT-", "G-OTF", "平成", "ヒラギノ", "小塚"];

const SIMPLIFIED_WIN_DEFAULT_FONTS: &[&str] =
    &["仿宋", "FangSong", "黑体", "SimHei", "楷体", "KaiTi"];

const SOURCE_HAN_REGION_TOKENS: &[&str] = &[" SC ", " TC ", " HC ", " CN ", " TW ", " HK "];

const ILLEGAL_EXPLICIT_REGULAR_FONTS: &[&str] = &[
    "Noto Sans CJK JP Regular",
    "Noto Sans CJK KR Regular",
    "Noto Sans CJK SC Regular",
    "Noto Sans CJK TC Regular",
    "Noto Sans JP Regular",
    "Noto Sans KR Regular",
    "Noto Sans SC Regular",
    "Noto Sans TC Regular",
    "Noto Sans Mono CJK JP Regular",
    "Noto Sans Mono CJK KR Regular",
    "Noto Sans Mono CJK SC Regular",
    "Noto Sans Mono CJK TC Regular",
    "Source Han Sans Regular",
    "Source Han Sans K Regular",
    "Source Han Sans SC Regular",
    "Source Han Sans TC Regular",
    "Source Han Sans HW Regular",
    "Source Han Sans HW K Regular",
    "Source Han Sans HW SC Regular",
    "Source Han Sans HW TC Regular",
    "Source Han Sans CN Regular",
    "Source Han Sans JP Regular",
    "Source Han Sans KR Regular",
    "Source Han Sans TW Regular",
    "思源黑体 Regular",
    "思源黑體 Regular",
    "源ノ角ゴシック Regular",
    "본고딕 Regular",
    "思源黑体 HW Regular",
    "思源黑體 HW Regular",
    "源ノ角ゴシック HW Regular",
    "본고딕 HW Regular",
    "思源黑体 CN Regular",
    "思源黑體 TW Regular",
    "源ノ角ゴシック JP Regular",
    "본고딕 KR Regular",
];

const BUILTIN_REAL_BOLD_ITALIC_FAMILIES: &[&str] = &[
    "Adobe Devanagari",
    "Neue Haas Grotesk Text Pro",
    "Source Code Pro",
    "Source Han Code JP R",
    "Source Han Mono",
    "Source Han Mono HC",
    "Source Han Mono K",
    "Source Han Mono SC",
    "Source Han Mono TC",
    "Source Sans Pro",
    "Source Serif Pro",
    "メイリオ",
    "思源等宽",
    "思源等寬",
    "思源等寬 香港",
    "源ノ角ゴシック Code JP R",
    "源ノ等幅",
    "본모노",
];

const BUILTIN_REAL_BOLD_FAMILIES: &[&str] = &[
    "Adobe Devanagari",
    "Bahnschrift Condensed",
    "Bahnschrift SemiCondensed",
    "BIZ UDPゴシック",
    "BIZ UDゴシック",
    "H-ShinYaLan",
    "H-新雅蘭",
    "LXGW WenKai",
    "LXGW WenKai Mono",
    "LXGW WenKai Mono TC",
    "LXGW WenKai TC",
    "Microsoft JhengHei",
    "Noto Sans CJK HK",
    "Noto Sans CJK JP",
    "Noto Sans CJK KR",
    "Noto Sans CJK SC",
    "Noto Sans CJK TC",
    "Noto Sans HK",
    "Noto Sans JP",
    "Noto Sans KR",
    "Noto Sans Mono CJK HK",
    "Noto Sans Mono CJK JP",
    "Noto Sans Mono CJK KR",
    "Noto Sans Mono CJK SC",
    "Noto Sans Mono CJK TC",
    "Noto Sans SC",
    "Noto Sans TC",
    "Noto Serif CJK HK",
    "Noto Serif CJK JP",
    "Noto Serif CJK KR",
    "Noto Serif CJK SC",
    "Noto Serif CJK TC",
    "Noto Serif HK",
    "Noto Serif JP",
    "Noto Serif KR",
    "Noto Serif SC",
    "Noto Serif TC",
    "Source Code Pro",
    "Source Han Code JP R",
    "Source Han Mono",
    "Source Han Mono HC",
    "Source Han Mono K",
    "Source Han Mono SC",
    "Source Han Mono TC",
    "Source Han Sans",
    "Source Han Sans CN",
    "Source Han Sans HC",
    "Source Han Sans HK",
    "Source Han Sans HW",
    "Source Han Sans HW HC",
    "Source Han Sans HW K",
    "Source Han Sans HW SC",
    "Source Han Sans HW TC",
    "Source Han Sans JP",
    "Source Han Sans K",
    "Source Han Sans KR",
    "Source Han Sans SC",
    "Source Han Sans TC",
    "Source Han Sans TW",
    "Source Han Serif",
    "Source Han Serif CN",
    "Source Han Serif HC",
    "Source Han Serif HK",
    "Source Han Serif JP",
    "Source Han Serif K",
    "Source Han Serif KR",
    "Source Han Serif SC",
    "Source Han Serif TC",
    "Source Han Serif TW",
    "Source Sans Pro",
    "Source Serif Pro",
    "SubSerif",
    "メイリオ",
    "方正兰亭黑Pro Global",
    "思源宋体",
    "思源宋体 CN",
    "思源宋體",
    "思源宋體 HK",
    "思源宋體 TW",
    "思源宋體 香港",
    "思源等宽",
    "思源等寬",
    "思源等寬 香港",
    "思源黑体",
    "思源黑体 CN",
    "思源黑体 HW",
    "思源黑體",
    "思源黑體 HK",
    "思源黑體 HW",
    "思源黑體 TW",
    "思源黑體 香港",
    "思源黑體 香港 HW",
    "游ゴシック",
    "等线",
    "微软雅黑",
    "源ノ角ゴシック",
    "源ノ角ゴシック Code JP R",
    "源ノ角ゴシック HW",
    "源ノ角ゴシック JP",
    "源ノ明朝",
    "源ノ明朝 JP",
    "源ノ等幅",
    "맑은 고딕",
    "霞鹜文楷",
    "霞鹜文楷等宽",
    "霞鶩文楷 TC",
    "霞鶩文楷等寬 TC",
    "본고딕",
    "본고딕 HW",
    "본고딕 KR",
    "본명조",
    "본명조 KR",
    "본모노",
];

const BUILTIN_REAL_ITALIC_FAMILIES: &[&str] = &[
    "Adobe Devanagari",
    "Neue Haas Grotesk Text Pro Medium",
    "Source Code Pro",
    "Source Code Pro Black",
    "Source Code Pro ExtraLight",
    "Source Code Pro Light",
    "Source Code Pro Medium",
    "Source Code Pro Semibold",
    "Source Han Code JP EL",
    "Source Han Code JP H",
    "Source Han Code JP L",
    "Source Han Code JP M",
    "Source Han Code JP N",
    "Source Han Code JP R",
    "Source Han Mono",
    "Source Han Mono EL",
    "Source Han Mono H",
    "Source Han Mono HC",
    "Source Han Mono HC EL",
    "Source Han Mono HC H",
    "Source Han Mono HC L",
    "Source Han Mono HC M",
    "Source Han Mono HC N",
    "Source Han Mono K",
    "Source Han Mono K EL",
    "Source Han Mono K H",
    "Source Han Mono K L",
    "Source Han Mono K M",
    "Source Han Mono K N",
    "Source Han Mono L",
    "Source Han Mono M",
    "Source Han Mono N",
    "Source Han Mono SC",
    "Source Han Mono SC EL",
    "Source Han Mono SC H",
    "Source Han Mono SC L",
    "Source Han Mono SC M",
    "Source Han Mono SC N",
    "Source Han Mono TC",
    "Source Han Mono TC EL",
    "Source Han Mono TC H",
    "Source Han Mono TC L",
    "Source Han Mono TC M",
    "Source Han Mono TC N",
    "Source Sans Pro",
    "Source Sans Pro Black",
    "Source Sans Pro ExtraLight",
    "Source Sans Pro Light",
    "Source Sans Pro Semibold",
    "Source Serif Pro",
    "Source Serif Pro Black",
    "Source Serif Pro ExtraLight",
    "Source Serif Pro Light",
    "Source Serif Pro Semibold",
    "メイリオ",
    "思源等宽",
    "思源等宽 EL",
    "思源等宽 H",
    "思源等宽 L",
    "思源等宽 M",
    "思源等宽 N",
    "思源等寬",
    "思源等寬 EL",
    "思源等寬 H",
    "思源等寬 L",
    "思源等寬 M",
    "思源等寬 N",
    "思源等寬 香港",
    "思源等寬 香港 EL",
    "思源等寬 香港 H",
    "思源等寬 香港 L",
    "思源等寬 香港 M",
    "思源等寬 香港 N",
    "源ノ角ゴシック Code JP EL",
    "源ノ角ゴシック Code JP H",
    "源ノ角ゴシック Code JP L",
    "源ノ角ゴシック Code JP M",
    "源ノ角ゴシック Code JP N",
    "源ノ角ゴシック Code JP R",
    "源ノ等幅",
    "源ノ等幅 EL",
    "源ノ等幅 H",
    "源ノ等幅 L",
    "源ノ等幅 M",
    "源ノ等幅 N",
    "본모노",
    "본모노 EL",
    "본모노 H",
    "본모노 L",
    "본모노 M",
    "본모노 N",
];

pub fn evaluate_font_compatibility(
    ctx: &FontUsageContext,
    dynamic_lookup: Option<&dyn RealStyleLookup>,
) -> Vec<SubtitleWarning> {
    let mut warnings = Vec::new();
    let name = ctx.font_name.trim();
    if name.is_empty() {
        return warnings;
    }

    // 1. Suffix anti-patterns (ListAssFonts codes -4, -1, -2, -3)
    if let Some(suggested) = illegal_explicit_regular_base(name) {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::FontSuffixAntiPattern,
            line: Some(ctx.first_line),
            item: name.to_owned(),
            message: format!(
                "Explicit 'Regular' suffix is not a valid GDI family name; use '{suggested}' instead"
            ),
        });
    } else if let Some((suffix, base, tag_hint)) =
        check_hardcoded_style_suffix(name, dynamic_lookup)
    {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::FontSuffixAntiPattern,
            line: Some(ctx.first_line),
            item: name.to_owned(),
            message: format!(
                "Hardcoded '{suffix}' suffix on family with real style face; prefer '{base}' with {tag_hint}"
            ),
        });
    }

    // 2. Eight CJK / Vertical / Encoding compatibility rules (decoupled from host OS locale)
    let is_jp_foundry = JAPANESE_FOUNDRY_PREFIXES
        .iter()
        .any(|prefix| starts_with_ci_utf8(name, prefix));

    if is_jp_foundry {
        if ctx.is_vertical && !name.is_ascii() {
            warnings.push(compat_warning(
                ctx,
                "Vertical (@) layout with non-ASCII Japanese foundry font name may fail to rotate glyphs in GDI",
            ));
        }
    } else if name.starts_with("華康")
        || name.starts_with("华康")
        || starts_with_ci_utf8(name, "DF")
    {
        if !ctx.is_from_style_or_reset && contains_ci_ascii(name, "(P)") {
            warnings.push(compat_warning(
                ctx,
                "Inline \\fn uses proportional DynaFont '(P)' variant, which may cause spacing issues",
            ));
        }
        if is_simplified_dynafont(name) && ctx.encoding == 136 {
            warnings.push(compat_warning(
                ctx,
                "Simplified DynaFont used with Traditional Big5 Encoding=136",
            ));
        } else if is_traditional_dynafont(name) && ctx.encoding == 134 {
            warnings.push(compat_warning(
                ctx,
                "Traditional DynaFont used with Simplified GB2312 Encoding=134",
            ));
        }
    } else if starts_with_ci_utf8(name, "Noto ") {
        warnings.push(compat_warning(
            ctx,
            "'Noto' font family may exhibit GDI naming or vertical metric issues in ASS renderers; 'Source Han' is recommended",
        ));
    } else if starts_with_ci_utf8(name, "Source Han ")
        || name.starts_with("思源")
        || name.starts_with("源ノ")
    {
        if is_simplified_source_han(name) && ctx.encoding == 136 {
            warnings.push(compat_warning(
                ctx,
                "Simplified Source Han / 思源 font used with Traditional Big5 Encoding=136",
            ));
        } else if is_traditional_source_han(name) && ctx.encoding == 134 {
            warnings.push(compat_warning(
                ctx,
                "Traditional Source Han / 思源 font used with Simplified GB2312 Encoding=134",
            ));
        }

        if ctx.is_vertical
            && (name.starts_with("源ノ")
                || (starts_with_ci_utf8(name, "Source Han ")
                    && SOURCE_HAN_REGION_TOKENS
                        .iter()
                        .any(|tok| contains_ci_ascii(name, tok))))
        {
            warnings.push(compat_warning(
                ctx,
                "Vertical (@) layout on regional 'Source Han' / '源ノ' font may fail vertical substitution in GDI",
            ));
        }
    } else if starts_with_ci_utf8(name, "HY") {
        if ctx.is_vertical {
            warnings.push(compat_warning(
                ctx,
                "Vertical (@) layout with Hanyi (HY*) font may exhibit broken vertical metrics",
            ));
        }
    } else if SIMPLIFIED_WIN_DEFAULT_FONTS
        .iter()
        .any(|f| eq_ci_utf8(name, f))
    {
        if ctx.encoding == 136 {
            warnings.push(compat_warning(
                ctx,
                "Simplified Chinese built-in font used with Traditional Big5 Encoding=136",
            ));
        }
    } else if starts_with_ci_utf8(name, "Hiragino Sans TC")
        || starts_with_ci_utf8(name, "Hiragino Sans GB")
    {
        if ctx.is_vertical {
            warnings.push(compat_warning(
                ctx,
                "Vertical (@) layout with Hiragino Sans TC/GB may fail in GDI",
            ));
        }
    } else if name.starts_with("冬青") {
        if ctx.is_vertical {
            warnings.push(compat_warning(
                ctx,
                "Vertical (@) layout with '冬青' font may fail in GDI",
            ));
        }
        if (name.contains('体') || contains_ci_ascii(name, "GB")) && ctx.encoding == 136 {
            warnings.push(compat_warning(
                ctx,
                "Simplified '冬青' font name used with Traditional Big5 Encoding=136",
            ));
        } else if (name.contains('體') || contains_ci_ascii(name, "TC")) && ctx.encoding == 134 {
            warnings.push(compat_warning(
                ctx,
                "Traditional '冬青' font name used with Simplified GB2312 Encoding=134",
            ));
        }
    } else if (name.starts_with("方正") || starts_with_ci_utf8(name, "FZ"))
        && ctx.encoding != 1
        && ctx.encoding != 134
    {
        warnings.push(SubtitleWarning {
            kind: SubtitleWarningKind::FontCompatibility,
            line: Some(ctx.first_line),
            item: display_font_item(ctx),
            message: format!(
                "Founder (方正/FZ) font used with Encoding={} (expected 1 or 134)",
                ctx.encoding
            ),
        });
    }

    warnings
}

fn illegal_explicit_regular_base(font_name: &str) -> Option<&'static str> {
    static EXPLICIT_REGULAR_BASES: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    let map = EXPLICIT_REGULAR_BASES.get_or_init(|| {
        ILLEGAL_EXPLICIT_REGULAR_FONTS
            .iter()
            .map(|&entry| {
                let base = entry
                    .strip_suffix(" Regular")
                    .expect("ILLEGAL_EXPLICIT_REGULAR_FONTS entry must end with ' Regular'")
                    .trim_end();
                (normalize_font_name(entry), base)
            })
            .collect()
    });
    map.get(&normalize_font_name(font_name)).copied()
}

fn builtin_real_style_set(need_bold: bool, need_italic: bool) -> &'static HashSet<String> {
    static BOLD_ITALIC: OnceLock<HashSet<String>> = OnceLock::new();
    static BOLD: OnceLock<HashSet<String>> = OnceLock::new();
    static ITALIC: OnceLock<HashSet<String>> = OnceLock::new();

    match (need_bold, need_italic) {
        (true, true) => BOLD_ITALIC.get_or_init(|| {
            BUILTIN_REAL_BOLD_ITALIC_FAMILIES
                .iter()
                .map(|item| normalize_font_name(item))
                .collect()
        }),
        (true, false) => BOLD.get_or_init(|| {
            BUILTIN_REAL_BOLD_FAMILIES
                .iter()
                .map(|item| normalize_font_name(item))
                .collect()
        }),
        _ => ITALIC.get_or_init(|| {
            BUILTIN_REAL_ITALIC_FAMILIES
                .iter()
                .map(|item| normalize_font_name(item))
                .collect()
        }),
    }
}

pub fn check_hardcoded_style_suffix(
    font_name: &str,
    dynamic_lookup: Option<&dyn RealStyleLookup>,
) -> Option<(&'static str, String, &'static str)> {
    const SUFFIX_RULES: &[(&str, bool, bool, &str)] = &[
        (" Bold Italic", true, true, "\\b1\\i1"),
        (" Bold", true, false, "\\b1"),
        (" Italic", false, true, "\\i1"),
    ];

    let trimmed = font_name.trim();
    for &(suffix, need_bold, need_italic, tag_hint) in SUFFIX_RULES {
        let Some(prefix_len) = trimmed.len().checked_sub(suffix.len()) else {
            continue;
        };
        let Some(tail) = trimmed.get(prefix_len..) else {
            continue;
        };
        if !tail.eq_ignore_ascii_case(suffix) {
            continue;
        }

        let base = trimmed[..prefix_len].trim_end();
        if base.is_empty() {
            return None;
        }
        let base_norm = normalize_font_name(base);
        let in_builtin = builtin_real_style_set(need_bold, need_italic).contains(&base_norm);
        let in_dynamic = dynamic_lookup
            .is_some_and(|lookup| lookup.has_real_style(base, need_bold, need_italic));

        if in_builtin || in_dynamic {
            return Some((suffix.trim_start(), base.to_owned(), tag_hint));
        }
        return None;
    }

    None
}

fn compat_warning(ctx: &FontUsageContext, message: &str) -> SubtitleWarning {
    SubtitleWarning {
        kind: SubtitleWarningKind::FontCompatibility,
        line: Some(ctx.first_line),
        item: display_font_item(ctx),
        message: message.to_owned(),
    }
}

fn display_font_item(ctx: &FontUsageContext) -> String {
    if ctx.is_vertical {
        format!("@{}", ctx.font_name)
    } else {
        ctx.font_name.clone()
    }
}

fn is_simplified_dynafont(name: &str) -> bool {
    name.starts_with("华康")
        || name.contains("简")
        || name.contains("簡") && contains_ci_ascii(name, "-GB") && !contains_ci_ascii(name, "GB5")
        || starts_with_ci_utf8(name, "DGB")
        || starts_with_ci_utf8(name, "DSC")
}

fn is_traditional_dynafont(name: &str) -> bool {
    (name.starts_with("華康") && !is_simplified_dynafont(name))
        || starts_with_ci_utf8(name, "DFT_")
        || starts_with_ci_utf8(name, "DFFN_")
}

fn is_simplified_source_han(name: &str) -> bool {
    name.starts_with("思源黑体")
        || name.starts_with("思源宋体")
        || name.starts_with("思源等宽")
        || ends_or_contains_token(name, "SC")
        || ends_or_contains_token(name, "CN")
}

fn is_traditional_source_han(name: &str) -> bool {
    name.starts_with("思源黑體")
        || name.starts_with("思源宋體")
        || name.starts_with("思源等寬")
        || name.contains("香港")
        || ends_or_contains_token(name, "TC")
        || ends_or_contains_token(name, "TW")
        || ends_or_contains_token(name, "HK")
        || ends_or_contains_token(name, "HC")
}

fn ends_or_contains_token(name: &str, token: &str) -> bool {
    let space_tok = format!(" {token} ");
    let suffix_tok = format!(" {token}");
    contains_ci_ascii(name, &space_tok)
        || name
            .get(name.len().saturating_sub(suffix_tok.len())..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(&suffix_tok))
}

fn starts_with_ci_utf8(text: &str, prefix: &str) -> bool {
    if prefix.is_ascii() {
        text.get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    } else {
        text.to_lowercase().starts_with(&prefix.to_lowercase())
    }
}

fn eq_ci_utf8(left: &str, right: &str) -> bool {
    if left.is_ascii() && right.is_ascii() {
        left.eq_ignore_ascii_case(right)
    } else {
        left.to_lowercase() == right.to_lowercase()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_explicit_regular_and_hardcoded_bold_suffix() {
        let reg_ctx = FontUsageContext {
            font_name: "Noto Sans CJK SC Regular".to_owned(),
            is_vertical: false,
            encoding: 1,
            is_from_style_or_reset: true,
            first_line: 10,
        };
        let warnings = evaluate_font_compatibility(&reg_ctx, None);
        assert!(
            warnings
                .iter()
                .any(|w| w.kind == SubtitleWarningKind::FontSuffixAntiPattern)
        );

        let bold_ctx = FontUsageContext {
            font_name: "微软雅黑 Bold".to_owned(),
            is_vertical: false,
            encoding: 1,
            is_from_style_or_reset: true,
            first_line: 12,
        };
        let warnings = evaluate_font_compatibility(&bold_ctx, None);
        assert!(
            warnings
                .iter()
                .any(|w| w.kind == SubtitleWarningKind::FontSuffixAntiPattern)
        );
    }

    #[test]
    fn flags_locale_decoupled_cjk_and_vertical_compatibility_issues() {
        let fz_bad_enc = FontUsageContext {
            font_name: "方正准圆_GBK".to_owned(),
            is_vertical: false,
            encoding: 136,
            is_from_style_or_reset: true,
            first_line: 5,
        };
        assert_eq!(evaluate_font_compatibility(&fz_bad_enc, None).len(), 1);

        let sh_vert = FontUsageContext {
            font_name: "Source Han Sans SC Medium".to_owned(),
            is_vertical: true,
            encoding: 1,
            is_from_style_or_reset: true,
            first_line: 8,
        };
        assert_eq!(evaluate_font_compatibility(&sh_vert, None).len(), 1);

        let df_inline_p = FontUsageContext {
            font_name: "華康粗黑體(P)".to_owned(),
            is_vertical: false,
            encoding: 136,
            is_from_style_or_reset: false,
            first_line: 15,
        };
        assert_eq!(evaluate_font_compatibility(&df_inline_p, None).len(), 1);

        let dongqing_both = FontUsageContext {
            font_name: "冬青黑体简体中文".to_owned(),
            is_vertical: true,
            encoding: 136,
            is_from_style_or_reset: true,
            first_line: 20,
        };
        assert_eq!(evaluate_font_compatibility(&dongqing_both, None).len(), 2);
    }

    #[test]
    fn fullwidth_explicit_regular_names_do_not_panic_and_return_canonical_base() {
        for raw_name in [
            "思源黑体\u{3000}Regular",
            "Noto Sans CJK SC Ｒｅｇｕｌａｒ",
            "Ｓｏｕｒｃｅ Ｈａｎ Ｓａｎｓ Ｒｅｇｕｌａｒ",
        ] {
            let ctx = FontUsageContext {
                font_name: raw_name.to_owned(),
                is_vertical: false,
                encoding: 1,
                is_from_style_or_reset: true,
                first_line: 1,
            };
            let warnings = evaluate_font_compatibility(&ctx, None);
            let suffix_warnings: Vec<_> = warnings
                .iter()
                .filter(|w| w.kind == SubtitleWarningKind::FontSuffixAntiPattern)
                .collect();
            assert_eq!(suffix_warnings.len(), 1);
            assert!(
                suffix_warnings[0]
                    .message
                    .contains("use '思源黑体' instead")
                    || suffix_warnings[0]
                        .message
                        .contains("use 'Noto Sans CJK SC' instead")
                    || suffix_warnings[0]
                        .message
                        .contains("use 'Source Han Sans' instead"),
                "unexpected suggestion: {}",
                suffix_warnings[0].message
            );
        }
    }
}
