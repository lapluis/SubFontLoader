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
#[cfg(test)]
pub use fonts::{analyze_ass_text, analyze_subtitle_font_report};
