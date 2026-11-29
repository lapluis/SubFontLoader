mod query;
mod schema;
mod store;

pub use query::{DuplicateFontConflict, FontMatch, IndexQuerySession, ResolveReport, ResolvedFont};
pub use schema::{
    FontExtension, FontFaceIndexRecord, FontFileIndexRecord, FontNameRecord, MetaRecord,
    SCHEMA_VERSION,
};
pub use store::{
    FontIndex, FontIndexInspection, IndexCancelledError, IndexProgress, ScanSummary,
    canonicalize_font_root, inspect_existing_index, is_index_cancelled,
};
