pub mod index;
mod names;
pub mod system;

pub(crate) use names::INDEX_NAME_IDS;
pub use names::{
    FontAlias, FontFaceAnalysis, FontFileAnalysis, FontName, analyze_font_data, analyze_font_file,
    analyze_font_files,
};
