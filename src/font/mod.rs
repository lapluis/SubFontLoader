pub mod glyphs;
mod names;
pub mod style_match;

pub use names::{
    FontAlias, FontFaceAnalysis, FontFileAnalysis, FontName, analyze_font_data, analyze_font_file,
    format_font_revision, is_family_name_id, is_gdi_family_name_id,
};
