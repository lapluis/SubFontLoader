mod export;
mod query;
mod schema;
mod store;

pub use export::{RawTableExportSummary, export_raw_tables_from_path};
pub use query::{FontMatch, ResolveReport, ResolvedFont, normalize_font_name};
pub use schema::{FontFileIndexRecord, FontNameRecord, MetaRecord, SCHEMA_VERSION};
pub use store::{
    FontIndex, FontIndexInspection, IndexProgress, ScanSummary, canonicalize_font_root,
    inspect_existing_index,
};
