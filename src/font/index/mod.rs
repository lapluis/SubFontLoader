mod export;
mod query;
mod schema;
mod store;

pub use export::{RawTableExportSummary, export_raw_tables_from_path};
pub use query::{
    DuplicateFontConflict, FontMatch, FontSpecRequest, ResolveReport, ResolvedFont,
    normalize_font_name,
};
pub(crate) use schema::is_family_name_id;
pub use schema::{
    FontFaceIndexRecord, FontFileIndexRecord, FontNameRecord, MetaRecord, SCHEMA_VERSION,
};
pub use store::{
    FontIndex, FontIndexInspection, IndexProgress, ScanSummary, canonicalize_font_root,
    inspect_existing_index,
};
