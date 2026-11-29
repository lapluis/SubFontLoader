mod query;
mod schema;
mod store;

pub use query::{
    DuplicateFontConflict, FontMatch, FontSpecRequest, IndexQuerySession, ResolveReport,
    ResolvedFont, normalize_font_name,
};
pub(crate) use schema::is_family_name_id;
pub use schema::{
    FontExtension, FontFaceIndexRecord, FontFileIndexRecord, FontNameRecord, MetaRecord,
    SCHEMA_VERSION,
};
pub use store::{
    FontIndex, FontIndexInspection, IndexCancelledError, IndexProgress, ScanSummary,
    canonicalize_font_root, inspect_existing_index, is_index_cancelled,
};
