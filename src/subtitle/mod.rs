mod ass;
pub mod compat;
pub mod diagnostics;
mod encoding;
mod fonts;

pub use compat::{FontUsageContext, RealStyleLookup, check_hardcoded_style_suffix};
pub use diagnostics::{SubtitleWarning, SubtitleWarningKind};
pub use fonts::{
    SubtitleAnalyzeOptions, SubtitleFileError, SubtitleFontReport, SubtitleFontUsage,
    analyze_ass_text_with_options, analyze_subtitle_font_report_with_options,
    analyze_subtitle_fonts_with_options,
};

pub(super) fn strip_prefix_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let actual_prefix = value.get(..prefix.len())?;
    actual_prefix
        .eq_ignore_ascii_case(prefix)
        .then(|| &value[prefix.len()..])
}

pub(super) fn starts_with_ci(value: &str, prefix: &str) -> bool {
    value
        .get(..prefix.len())
        .is_some_and(|actual| actual.eq_ignore_ascii_case(prefix))
}

pub(super) fn contains_ci_ascii(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}
