use std::{
    collections::{BTreeMap, HashSet},
    fmt, fs,
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use redb::{
    Database, DatabaseError, ReadOnlyDatabase, ReadableDatabase, ReadableTable, StorageError,
    TableError, TransactionError,
};

use crate::font::analyze_font_file;

use super::schema::{
    FORWARD_INDEX_TABLE, FontExtension, FontFileIndexRecord, META_KEY, META_TABLE, MetaRecord,
    REVERSE_INDEX_TABLE, SCHEMA_VERSION, build_empty_meta_record, build_meta_record,
    build_reverse_index_records, collect_face_records, collect_name_records, decode, encode,
    index_record_matches_file, is_corrupt_index_error, reverse_index_keys,
};

pub struct FontIndex {
    pub(super) db: Database,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexCancelledError;

impl fmt::Display for IndexCancelledError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("index operation cancelled")
    }
}

impl std::error::Error for IndexCancelledError {}

pub fn is_index_cancelled(error: &anyhow::Error) -> bool {
    error.downcast_ref::<IndexCancelledError>().is_some()
}

fn is_recoverable_storage_error(error: &StorageError) -> bool {
    match error {
        StorageError::Corrupted(_) => true,
        StorageError::Io(io_err) => matches!(
            io_err.kind(),
            std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof
        ),
        _ => false,
    }
}

fn is_recoverable_db_error(error: &DatabaseError) -> bool {
    match error {
        DatabaseError::RepairAborted | DatabaseError::UpgradeRequired(_) => true,
        DatabaseError::Storage(storage_err) => is_recoverable_storage_error(storage_err),
        _ => false,
    }
}

pub fn is_recoverable_index_error(error: &anyhow::Error) -> bool {
    if is_corrupt_index_error(error) {
        return true;
    }
    if let Some(db_err) = error.downcast_ref::<DatabaseError>() {
        return is_recoverable_db_error(db_err);
    }
    if let Some(storage_err) = error.downcast_ref::<StorageError>() {
        return is_recoverable_storage_error(storage_err);
    }
    if let Some(txn_err) = error.downcast_ref::<TransactionError>() {
        return matches!(txn_err, TransactionError::Storage(s) if is_recoverable_storage_error(s));
    }
    if let Some(table_err) = error.downcast_ref::<TableError>() {
        return match table_err {
            TableError::TableTypeMismatch { .. }
            | TableError::TableIsMultimap(_)
            | TableError::TableIsNotMultimap(_)
            | TableError::TypeDefinitionChanged { .. } => true,
            TableError::Storage(s) => is_recoverable_storage_error(s),
            _ => false,
        };
    }
    false
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanSummary {
    pub root: PathBuf,
    pub scanned_files: usize,
    pub indexed_files: usize,
    pub skipped_unchanged_files: usize,
    pub failed_files: usize,
    pub unavailable_files: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexProgress {
    pub processed_files: usize,
    pub total_files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontIndexInspection {
    Ready(ScanSummary),
    MissingMetadata,
    OutdatedSchema {
        schema_version: u32,
    },
    RootMismatch {
        indexed_root: PathBuf,
        configured_root: PathBuf,
    },
}

#[derive(Debug, Clone)]
struct DiscoveredFontPath {
    path: PathBuf,
    relative_path: String,
}

struct IncrementalUpsert {
    relative_path: String,
    old_record: Option<FontFileIndexRecord>,
    new_record: FontFileIndexRecord,
}

struct IncrementalPlan {
    to_analyze: Vec<(DiscoveredFontPath, Option<FontFileIndexRecord>)>,
    removals: Vec<(String, FontFileIndexRecord)>,
    processed_so_far: usize,
}

impl FontIndex {
    pub fn open(db_path: &Path) -> Result<Self> {
        let needs_create = match fs::metadata(db_path) {
            Ok(metadata) => metadata.len() == 0,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("failed to inspect redb font index {}", db_path.display())
                });
            }
        };

        let db = if needs_create {
            let db = Database::create(db_path)
                .with_context(|| format!("failed to open redb font index {}", db_path.display()))?;
            initialize_store(&db)?;
            db
        } else {
            match Database::open(db_path) {
                Ok(db) => db,
                Err(error) if is_recoverable_db_error(&error) => {
                    fs::remove_file(db_path).with_context(|| {
                        format!(
                            "failed to remove corrupted redb font index {}",
                            db_path.display()
                        )
                    })?;
                    let db = Database::create(db_path).with_context(|| {
                        format!("failed to recreate redb font index {}", db_path.display())
                    })?;
                    initialize_store(&db)?;
                    db
                }
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!("failed to open redb font index {}", db_path.display())
                    });
                }
            }
        };

        Ok(Self { db })
    }

    pub fn scan_root(
        &mut self,
        root: &Path,
        font_paths: &[PathBuf],
        scan_warnings: &[String],
    ) -> Result<ScanSummary> {
        self.scan_root_with_progress(root, font_paths, scan_warnings, |_| {})
    }

    pub fn scan_root_with_progress<F>(
        &mut self,
        root: &Path,
        font_paths: &[PathBuf],
        scan_warnings: &[String],
        on_progress: F,
    ) -> Result<ScanSummary>
    where
        F: FnMut(IndexProgress),
    {
        self.scan_root_with_cancel(
            root,
            font_paths,
            scan_warnings,
            on_progress,
            &AtomicBool::new(false),
        )
    }

    pub fn scan_root_with_cancel<F>(
        &mut self,
        root: &Path,
        font_paths: &[PathBuf],
        scan_warnings: &[String],
        mut on_progress: F,
        cancel: &AtomicBool,
    ) -> Result<ScanSummary>
    where
        F: FnMut(IndexProgress),
    {
        check_cancelled(cancel)?;
        let root_path = canonicalize_font_root(root)?;
        let mut summary = ScanSummary {
            root: root_path.clone(),
            ..ScanSummary::default()
        };

        let font_paths =
            prepare_font_paths(&root_path, root, font_paths, scan_warnings, &mut summary)?;
        check_cancelled(cancel)?;
        let total_files = font_paths.len();
        summary.scanned_files = total_files;
        on_progress(IndexProgress {
            processed_files: 0,
            total_files,
        });

        let (forward_records, failed_files, warnings) =
            parallel_analyze_fonts(&font_paths, cancel, &mut on_progress)?;
        summary.indexed_files = forward_records.len();
        summary.failed_files += failed_files;
        summary.warnings.extend(warnings);

        check_cancelled(cancel)?;
        let meta = build_meta_record(
            &root_path,
            unix_timestamp_now(),
            forward_records.len() as u64,
        );
        self.write_rebuilt_index(&meta, &forward_records)?;
        Ok(summary)
    }

    pub fn rebuild_root_with_progress<F>(
        &mut self,
        root: &Path,
        font_paths: &[PathBuf],
        scan_warnings: &[String],
        on_progress: F,
    ) -> Result<ScanSummary>
    where
        F: FnMut(IndexProgress),
    {
        self.rebuild_root_with_cancel(
            root,
            font_paths,
            scan_warnings,
            on_progress,
            &AtomicBool::new(false),
        )
    }

    pub fn rebuild_root_with_cancel<F>(
        &mut self,
        root: &Path,
        font_paths: &[PathBuf],
        scan_warnings: &[String],
        on_progress: F,
        cancel: &AtomicBool,
    ) -> Result<ScanSummary>
    where
        F: FnMut(IndexProgress),
    {
        let summary =
            self.scan_root_with_cancel(root, font_paths, scan_warnings, on_progress, cancel)?;
        self.set_active_font_root(&summary.root)?;
        Ok(summary)
    }

    pub fn update_bound_root_with_progress<F>(
        &mut self,
        root: &Path,
        font_paths: &[PathBuf],
        inaccessible_dirs: &[PathBuf],
        scan_warnings: &[String],
        on_progress: F,
    ) -> Result<ScanSummary>
    where
        F: FnMut(IndexProgress),
    {
        self.update_bound_root_with_cancel(
            root,
            font_paths,
            inaccessible_dirs,
            scan_warnings,
            on_progress,
            &AtomicBool::new(false),
        )
    }

    pub fn update_bound_root_with_cancel<F>(
        &mut self,
        root: &Path,
        raw_font_paths: &[PathBuf],
        inaccessible_dirs: &[PathBuf],
        scan_warnings: &[String],
        mut on_progress: F,
        cancel: &AtomicBool,
    ) -> Result<ScanSummary>
    where
        F: FnMut(IndexProgress),
    {
        check_cancelled(cancel)?;
        let root_path = canonicalize_font_root(root)?;
        let root_text = path_to_db_text(&root_path);

        let meta = match self.read_meta_record() {
            Ok(Some(meta))
                if meta.schema_version == SCHEMA_VERSION
                    && paths_equal_text(&meta.root_path, &root_text) =>
            {
                meta
            }
            Ok(_) => {
                return self.rebuild_root_with_cancel(
                    root,
                    raw_font_paths,
                    scan_warnings,
                    on_progress,
                    cancel,
                );
            }
            Err(error) if is_recoverable_index_error(&error) => {
                return self.rebuild_root_with_cancel(
                    root,
                    raw_font_paths,
                    scan_warnings,
                    on_progress,
                    cancel,
                );
            }
            Err(error) => return Err(error),
        };

        let mut summary = ScanSummary {
            root: root_path.clone(),
            ..ScanSummary::default()
        };
        let font_paths = prepare_font_paths(
            &root_path,
            root,
            raw_font_paths,
            scan_warnings,
            &mut summary,
        )?;
        check_cancelled(cancel)?;
        let total_files = font_paths.len();
        summary.scanned_files = total_files;
        on_progress(IndexProgress {
            processed_files: 0,
            total_files,
        });

        let protected_prefixes = collect_inaccessible_prefixes(&root_path, root, inaccessible_dirs);

        let IncrementalPlan {
            to_analyze,
            mut removals,
            processed_so_far,
        } = match self.collect_incremental_plan(
            font_paths,
            &protected_prefixes,
            total_files,
            &mut summary,
            &mut on_progress,
            cancel,
        ) {
            Ok(plan) => plan,
            Err(error) if is_recoverable_index_error(&error) => {
                return self.rebuild_root_with_cancel(
                    root,
                    raw_font_paths,
                    scan_warnings,
                    on_progress,
                    cancel,
                );
            }
            Err(error) => return Err(error),
        };

        let mut upserts = Vec::<IncrementalUpsert>::new();
        if !to_analyze.is_empty() {
            let analyze_paths: Vec<DiscoveredFontPath> =
                to_analyze.iter().map(|(fp, _)| fp.clone()).collect();
            let (mut analyzed_records, failed_files, warnings) =
                parallel_analyze_fonts(&analyze_paths, cancel, &mut |progress| {
                    on_progress(IndexProgress {
                        processed_files: processed_so_far + progress.processed_files,
                        total_files,
                    });
                })?;
            summary.failed_files += failed_files;
            summary.warnings.extend(warnings);

            for (font_path, existing) in to_analyze {
                if let Some(new_record) = analyzed_records.remove(&font_path.relative_path) {
                    summary.indexed_files += 1;
                    upserts.push(IncrementalUpsert {
                        relative_path: font_path.relative_path,
                        old_record: existing,
                        new_record,
                    });
                } else if let Some(old_record) = existing {
                    if !font_path.path.exists() {
                        removals.push((font_path.relative_path, old_record));
                    } else {
                        summary.indexed_files += 1;
                    }
                }
            }
        }

        check_cancelled(cancel)?;
        summary.unavailable_files = removals.len();
        let records_changed = !upserts.is_empty()
            || !removals.is_empty()
            || meta.root_path != root_text
            || meta.total_font_files != summary.indexed_files as u64;

        if records_changed {
            let next_meta = build_meta_record(
                &root_path,
                unix_timestamp_now(),
                summary.indexed_files as u64,
            );
            self.apply_incremental_changes(&next_meta, &upserts, &removals)?;
            if !removals.is_empty() && removals.len() * 4 >= summary.indexed_files.max(1) {
                let _ = self.db.compact();
            }
        }
        Ok(summary)
    }

    fn collect_incremental_plan<F>(
        &self,
        font_paths: Vec<DiscoveredFontPath>,
        protected_prefixes: &[Vec<String>],
        total_files: usize,
        summary: &mut ScanSummary,
        on_progress: &mut F,
        cancel: &AtomicBool,
    ) -> Result<IncrementalPlan>
    where
        F: FnMut(IndexProgress),
    {
        let read_txn = self
            .db
            .begin_read()
            .context("failed to start redb font index read transaction")?;
        let forward_table = read_txn
            .open_table(FORWARD_INDEX_TABLE)
            .context("failed to open redb font index forward table")?;

        let mut remaining_paths = HashSet::<String>::new();
        for entry in forward_table
            .iter()
            .context("failed to iterate redb font index forward table")?
        {
            let (key, _) = entry.context("failed to read redb font index forward key")?;
            remaining_paths.insert(key.value().to_owned());
        }

        let mut to_analyze = Vec::new();
        let mut removals = Vec::new();
        let mut processed_so_far = 0usize;

        for font_path in font_paths {
            check_cancelled(cancel)?;
            let existed = remaining_paths.remove(&font_path.relative_path);
            let advanced = inspect_discovered_font(
                font_path,
                existed,
                &forward_table,
                summary,
                &mut to_analyze,
                &mut removals,
            )?;
            if advanced {
                processed_so_far += 1;
                on_progress(IndexProgress {
                    processed_files: processed_so_far,
                    total_files,
                });
            }
        }

        for removed_path in remaining_paths {
            if is_under_inaccessible_dir(&removed_path, protected_prefixes) {
                summary.indexed_files += 1;
                continue;
            }
            if let Some(record) = forward_table
                .get(removed_path.as_str())
                .context("failed to read removed redb font index record")?
                .map(|value| decode::<FontFileIndexRecord>(value.value()))
                .transpose()?
            {
                removals.push((removed_path, record));
            }
        }

        Ok(IncrementalPlan {
            to_analyze,
            removals,
            processed_so_far,
        })
    }

    pub fn active_font_root(&self) -> Result<Option<PathBuf>> {
        Ok(self
            .read_meta_record()?
            .map(|meta| PathBuf::from(meta.root_path)))
    }

    pub fn set_active_font_root(&self, root: &Path) -> Result<()> {
        let root_path = canonicalize_font_root(root)?;
        let root_text = path_to_db_text(&root_path);

        if let Some(meta) = self.read_meta_record()? {
            if paths_equal_text(&meta.root_path, &root_text) {
                return Ok(());
            }

            bail!(
                "cannot set active font root without rebuilding index: {}",
                root_path.display()
            );
        }

        let meta = build_empty_meta_record(&root_path);
        self.write_meta_record(&meta)
    }

    pub(super) fn read_meta_record(&self) -> Result<Option<MetaRecord>> {
        let read_txn = self
            .db
            .begin_read()
            .context("failed to start redb font index read transaction")?;
        read_meta_record_from_txn(&read_txn)
    }

    fn write_meta_record(&self, meta: &MetaRecord) -> Result<()> {
        let data = encode(meta)?;
        let write_txn = self
            .db
            .begin_write()
            .context("failed to start redb font index meta transaction")?;
        {
            let mut meta_table = write_txn
                .open_table(META_TABLE)
                .context("failed to open redb font index meta table")?;
            meta_table
                .insert(META_KEY, data.as_slice())
                .context("failed to write redb font index metadata")?;
        }
        write_txn
            .commit()
            .context("failed to commit redb font index meta transaction")
    }

    fn apply_incremental_changes(
        &self,
        meta: &MetaRecord,
        upserts: &[IncrementalUpsert],
        removals: &[(String, FontFileIndexRecord)],
    ) -> Result<()> {
        let write_txn = self
            .db
            .begin_write()
            .context("failed to start redb incremental write transaction")?;

        {
            let mut forward_table = write_txn
                .open_table(FORWARD_INDEX_TABLE)
                .context("failed to open redb font index forward table")?;
            let mut reverse_table = write_txn
                .open_multimap_table(REVERSE_INDEX_TABLE)
                .context("failed to open redb font index reverse table")?;

            for (relative_path, old_record) in removals {
                forward_table
                    .remove(relative_path.as_str())
                    .with_context(|| {
                        format!("failed to remove forward index record {relative_path}")
                    })?;
                for name_norm in reverse_index_keys(old_record) {
                    reverse_table
                        .remove(name_norm.as_str(), relative_path.as_str())
                        .with_context(|| {
                            format!(
                                "failed to remove reverse index entry {name_norm} -> {relative_path}"
                            )
                        })?;
                }
            }

            for upsert in upserts {
                let new_keys = reverse_index_keys(&upsert.new_record);
                if let Some(old_record) = &upsert.old_record {
                    let old_keys = reverse_index_keys(old_record);
                    for stale_key in old_keys.difference(&new_keys) {
                        reverse_table
                            .remove(stale_key.as_str(), upsert.relative_path.as_str())
                            .with_context(|| {
                                format!(
                                    "failed to remove stale reverse index entry {stale_key} -> {}",
                                    upsert.relative_path
                                )
                            })?;
                    }
                    for added_key in new_keys.difference(&old_keys) {
                        reverse_table
                            .insert(added_key.as_str(), upsert.relative_path.as_str())
                            .with_context(|| {
                                format!(
                                    "failed to insert reverse index entry {added_key} -> {}",
                                    upsert.relative_path
                                )
                            })?;
                    }
                } else {
                    for added_key in &new_keys {
                        reverse_table
                            .insert(added_key.as_str(), upsert.relative_path.as_str())
                            .with_context(|| {
                                format!(
                                    "failed to insert reverse index entry {added_key} -> {}",
                                    upsert.relative_path
                                )
                            })?;
                    }
                }

                let data = encode(&upsert.new_record)?;
                forward_table
                    .insert(upsert.relative_path.as_str(), data.as_slice())
                    .with_context(|| {
                        format!(
                            "failed to write forward index record {}",
                            upsert.relative_path
                        )
                    })?;
            }
        }

        {
            let mut meta_table = write_txn
                .open_table(META_TABLE)
                .context("failed to open redb font index meta table")?;
            let data = encode(meta)?;
            meta_table
                .insert(META_KEY, data.as_slice())
                .context("failed to write redb font index metadata")?;
        }

        write_txn
            .commit()
            .context("failed to commit redb incremental write transaction")
    }

    pub(super) fn write_rebuilt_index(
        &mut self,
        meta: &MetaRecord,
        forward_records: &BTreeMap<String, FontFileIndexRecord>,
    ) -> Result<()> {
        let write_txn = self
            .db
            .begin_write()
            .context("failed to start redb font index write transaction")?;

        write_txn
            .delete_table(META_TABLE)
            .context("failed to delete redb font index meta table")?;
        write_txn
            .delete_table(FORWARD_INDEX_TABLE)
            .context("failed to delete redb font index forward table")?;
        write_txn
            .delete_multimap_table(REVERSE_INDEX_TABLE)
            .context("failed to delete redb font index reverse table")?;

        {
            let mut forward_table = write_txn
                .open_table(FORWARD_INDEX_TABLE)
                .context("failed to open redb font index forward table")?;

            for (relative_path, record) in forward_records {
                let data = encode(record)?;
                forward_table
                    .insert(relative_path.as_str(), data.as_slice())
                    .with_context(|| {
                        format!("failed to write forward index record {relative_path}")
                    })?;
            }
        }

        {
            let mut reverse_table = write_txn
                .open_multimap_table(REVERSE_INDEX_TABLE)
                .context("failed to open redb font index reverse table")?;

            for (name_norm, paths) in build_reverse_index_records(forward_records) {
                for relative_path in paths {
                    reverse_table
                        .insert(name_norm.as_str(), relative_path.as_str())
                        .with_context(|| {
                            format!("failed to write reverse index name {name_norm}")
                        })?;
                }
            }
        }

        {
            let mut meta_table = write_txn
                .open_table(META_TABLE)
                .context("failed to open redb font index meta table")?;
            let data = encode(meta)?;
            meta_table
                .insert(META_KEY, data.as_slice())
                .context("failed to write redb font index metadata")?;
        }

        write_txn
            .commit()
            .context("failed to commit redb font index write transaction")?;
        let _ = self.db.compact();
        Ok(())
    }
}

pub fn inspect_existing_index(db_path: &Path, root: &Path) -> Result<FontIndexInspection> {
    let metadata = match fs::metadata(db_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(FontIndexInspection::MissingMetadata);
        }
        Err(error) => {
            return Err(error).with_context(|| {
                format!("failed to inspect redb font index {}", db_path.display())
            });
        }
    };

    if metadata.len() == 0 {
        return Ok(FontIndexInspection::MissingMetadata);
    }

    let root_path = canonicalize_font_root(root)?;

    let meta_result = (|| -> Result<Option<MetaRecord>> {
        let db = ReadOnlyDatabase::open(db_path)
            .with_context(|| format!("failed to open redb font index {}", db_path.display()))?;
        let read_txn = db
            .begin_read()
            .context("failed to start redb font index read transaction")?;
        read_meta_record_from_txn(&read_txn)
    })();

    let meta = match meta_result {
        Ok(Some(meta)) => meta,
        Ok(None) => return Ok(FontIndexInspection::MissingMetadata),
        Err(error) if is_recoverable_index_error(&error) => {
            return Ok(FontIndexInspection::MissingMetadata);
        }
        Err(error) => return Err(error),
    };

    if !paths_equal_text(&meta.root_path, &path_to_db_text(&root_path)) {
        return Ok(FontIndexInspection::RootMismatch {
            indexed_root: PathBuf::from(meta.root_path),
            configured_root: root_path,
        });
    }

    if meta.schema_version != SCHEMA_VERSION {
        return Ok(FontIndexInspection::OutdatedSchema {
            schema_version: meta.schema_version,
        });
    }

    Ok(FontIndexInspection::Ready(summary_from_meta_for_root(
        &meta, root_path,
    )))
}

pub fn canonicalize_font_root(root: &Path) -> Result<PathBuf> {
    if !root.is_dir() {
        bail!("font root is not a directory: {}", root.display());
    }

    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    Ok(PathBuf::from(
        crate::model::strip_windows_verbatim_prefix(&root.to_string_lossy()).into_owned(),
    ))
}

pub(super) fn read_meta_record_from_txn(
    read_txn: &redb::ReadTransaction,
) -> Result<Option<MetaRecord>> {
    let meta_table = match read_txn.open_table(META_TABLE) {
        Ok(table) => table,
        Err(TableError::TableDoesNotExist(_)) => return Ok(None),
        Err(error) => return Err(error).context("failed to open redb font index meta table"),
    };
    meta_table
        .get(META_KEY)
        .context("failed to read redb font index metadata")?
        .map(|value| decode(value.value()))
        .transpose()
}

pub(super) fn read_current_meta_record(read_txn: &redb::ReadTransaction) -> Result<MetaRecord> {
    let meta =
        read_meta_record_from_txn(read_txn)?.context("redb font index metadata is missing")?;
    if meta.schema_version != SCHEMA_VERSION {
        bail!("redb font index schema is outdated; update the font index first");
    }
    Ok(meta)
}

fn initialize_store(db: &Database) -> Result<()> {
    let write_txn = db
        .begin_write()
        .context("failed to start redb font index initialization transaction")?;
    {
        write_txn
            .open_table(META_TABLE)
            .context("failed to initialize redb font index meta table")?;
        write_txn
            .open_table(FORWARD_INDEX_TABLE)
            .context("failed to initialize redb font index forward table")?;
        write_txn
            .open_multimap_table(REVERSE_INDEX_TABLE)
            .context("failed to initialize redb font index reverse table")?;
    }
    write_txn
        .commit()
        .context("failed to commit redb font index initialization transaction")
}

fn summary_from_meta_for_root(meta: &MetaRecord, root_path: PathBuf) -> ScanSummary {
    let total_font_files = usize::try_from(meta.total_font_files).unwrap_or(usize::MAX);
    ScanSummary {
        root: root_path,
        scanned_files: total_font_files,
        indexed_files: total_font_files,
        ..ScanSummary::default()
    }
}

fn prepare_font_paths(
    canonical_root: &Path,
    raw_root: &Path,
    paths: &[PathBuf],
    scan_warnings: &[String],
    summary: &mut ScanSummary,
) -> Result<Vec<DiscoveredFontPath>> {
    summary.failed_files += scan_warnings.len();
    summary.warnings.extend(scan_warnings.iter().cloned());

    let mut font_paths = Vec::with_capacity(paths.len());
    for path in paths {
        let normalized_path = normalize_discovered_font_path(canonical_root, raw_root, path);
        let relative_path = relative_path_text(canonical_root, &normalized_path)?;
        font_paths.push(DiscoveredFontPath {
            path: normalized_path,
            relative_path,
        });
    }

    font_paths.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    Ok(font_paths)
}

fn normalize_discovered_font_path(canonical_root: &Path, raw_root: &Path, path: &Path) -> PathBuf {
    if path.strip_prefix(canonical_root).is_ok() {
        return path.to_path_buf();
    }
    if let Ok(relative) = path.strip_prefix(raw_root) {
        return canonical_root.join(relative);
    }
    if let Ok(canonical) = path.canonicalize() {
        return PathBuf::from(
            crate::model::strip_windows_verbatim_prefix(&canonical.to_string_lossy()).into_owned(),
        );
    }
    path.to_path_buf()
}

fn check_cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(IndexCancelledError.into());
    }
    Ok(())
}

fn analyze_single_font(path: &Path) -> (Option<FontFileIndexRecord>, Option<String>) {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => {
            return (
                None,
                Some(format!(
                    "failed to read metadata for {}: {error}",
                    path.display()
                )),
            );
        }
    };

    let file_size = metadata.len();
    let modified_at = metadata
        .modified()
        .map(system_time_to_unix_timestamp_nanos)
        .unwrap_or(0);
    let extension = FontExtension::from_ext(
        path.extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default(),
    );

    let analysis = match analyze_font_file(path) {
        Ok(analysis) => analysis,
        Err(error) => {
            return (
                None,
                Some(format!("failed to analyze {}: {error:#}", path.display())),
            );
        }
    };

    (
        Some(FontFileIndexRecord {
            file_size,
            modified_at,
            extension,
            faces: collect_face_records(&analysis),
            names: collect_name_records(&analysis),
        }),
        None,
    )
}

fn parallel_analyze_fonts<F>(
    font_paths: &[DiscoveredFontPath],
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<(BTreeMap<String, FontFileIndexRecord>, usize, Vec<String>)>
where
    F: FnMut(IndexProgress),
{
    let total_files = font_paths.len();
    if total_files == 0 {
        return Ok((BTreeMap::new(), 0, Vec::new()));
    }

    let worker_count = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 8)
        .min(total_files);

    let mut records = BTreeMap::new();
    let mut failed_files = 0usize;
    let mut warnings = Vec::new();

    if worker_count <= 1 {
        for (idx, font_path) in font_paths.iter().enumerate() {
            check_cancelled(cancel)?;
            let (record, warning) = analyze_single_font(&font_path.path);
            if let Some(rec) = record {
                records.insert(font_path.relative_path.clone(), rec);
            } else {
                failed_files += 1;
                if let Some(w) = warning {
                    warnings.push(w);
                }
            }
            on_progress(IndexProgress {
                processed_files: idx + 1,
                total_files,
            });
        }
        return Ok((records, failed_files, warnings));
    }

    let next_idx = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel::<(usize, Option<FontFileIndexRecord>, Option<String>)>();

    thread::scope(|scope| {
        for _ in 0..worker_count {
            let worker_tx = tx.clone();
            let next_idx_ref = &next_idx;
            scope.spawn(move || {
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let idx = next_idx_ref.fetch_add(1, Ordering::Relaxed);
                    if idx >= total_files {
                        break;
                    }
                    let (record, warning) = analyze_single_font(&font_paths[idx].path);
                    if worker_tx.send((idx, record, warning)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);

        for (processed, (idx, record, warning)) in rx.into_iter().enumerate() {
            if let Some(rec) = record {
                records.insert(font_paths[idx].relative_path.clone(), rec);
            } else {
                failed_files += 1;
                if let Some(w) = warning {
                    warnings.push(w);
                }
            }
            on_progress(IndexProgress {
                processed_files: processed + 1,
                total_files,
            });
        }
    });

    check_cancelled(cancel)?;
    Ok((records, failed_files, warnings))
}

fn normalized_path_components_lower(path: &Path) -> Vec<String> {
    let lossy = path.to_string_lossy();
    let text = crate::model::strip_windows_verbatim_prefix(&lossy);
    Path::new(text.as_ref())
        .components()
        .filter_map(|comp| match comp {
            Component::Prefix(p) => Some(p.as_os_str().to_string_lossy().to_lowercase()),
            Component::RootDir => Some("/".to_owned()),
            Component::Normal(v) => Some(v.to_string_lossy().to_lowercase()),
            Component::CurDir | Component::ParentDir => None,
        })
        .collect()
}

fn strip_component_prefix<'a>(path: &'a [String], prefix: &[String]) -> Option<&'a [String]> {
    if path.len() >= prefix.len() && path[..prefix.len()] == prefix[..] {
        Some(&path[prefix.len()..])
    } else {
        None
    }
}

fn collect_inaccessible_prefixes(
    canonical_root: &Path,
    raw_root: &Path,
    inaccessible_dirs: &[PathBuf],
) -> Vec<Vec<String>> {
    let canonical_root_comps = normalized_path_components_lower(canonical_root);
    let raw_root_comps = normalized_path_components_lower(raw_root);
    let mut prefixes = Vec::new();

    for dir in inaccessible_dirs {
        let dir_comps = normalized_path_components_lower(dir);
        if let Some(rel) = strip_component_prefix(&dir_comps, &canonical_root_comps)
            .or_else(|| strip_component_prefix(&dir_comps, &raw_root_comps))
        {
            prefixes.push(rel.to_vec());
            continue;
        }
        if let Ok(canonical_dir) = dir.canonicalize() {
            let canonical_dir_comps = normalized_path_components_lower(&canonical_dir);
            if let Some(rel) = strip_component_prefix(&canonical_dir_comps, &canonical_root_comps) {
                prefixes.push(rel.to_vec());
            }
        }
    }

    prefixes
}

fn is_under_inaccessible_dir(relative_path: &str, protected_prefixes: &[Vec<String>]) -> bool {
    if protected_prefixes.is_empty() {
        return false;
    }
    let rel_parts: Vec<String> = relative_path
        .split('/')
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .collect();

    protected_prefixes.iter().any(|prefix| {
        prefix.is_empty()
            || (rel_parts.len() > prefix.len() && rel_parts[..prefix.len()] == prefix[..])
    })
}

fn relative_path_text(root: &Path, path: &Path) -> Result<String> {
    let relative = path.strip_prefix(root).with_context(|| {
        format!(
            "failed to make font path {} relative to {}",
            path.display(),
            root.display()
        )
    })?;
    let mut parts = Vec::new();

    for component in relative.components() {
        match component {
            Component::Normal(value) => parts.push(value.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => bail!("font path is not relative: {}", relative.display()),
        }
    }

    if parts.is_empty() {
        bail!(
            "font path has no relative file name: {}",
            relative.display()
        );
    }

    Ok(parts.join("/"))
}

pub(super) fn relative_path_to_path_buf(relative_path: &str) -> PathBuf {
    let mut path = PathBuf::new();
    for part in relative_path.split('/') {
        if !part.is_empty() {
            path.push(part);
        }
    }
    path
}

pub(super) fn path_to_db_text(path: &Path) -> String {
    crate::model::strip_windows_verbatim_prefix(&path.to_string_lossy()).into_owned()
}

fn inspect_discovered_font(
    font_path: DiscoveredFontPath,
    existed: bool,
    forward_table: &redb::ReadOnlyTable<&str, &[u8]>,
    summary: &mut ScanSummary,
    to_analyze: &mut Vec<(DiscoveredFontPath, Option<FontFileIndexRecord>)>,
    removals: &mut Vec<(String, FontFileIndexRecord)>,
) -> Result<bool> {
    match fs::metadata(&font_path.path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if existed {
                if let Some(record) = forward_table
                    .get(font_path.relative_path.as_str())
                    .context("failed to read disappeared redb font index record")?
                    .map(|value| decode::<FontFileIndexRecord>(value.value()))
                    .transpose()?
                {
                    removals.push((font_path.relative_path, record));
                }
            } else {
                summary.failed_files += 1;
                summary.warnings.push(format!(
                    "failed to read metadata for {}: {error}",
                    font_path.path.display()
                ));
            }
            Ok(true)
        }
        Err(error) => {
            summary.failed_files += 1;
            summary.warnings.push(format!(
                "failed to read metadata for {}: {error}",
                font_path.path.display()
            ));
            if existed {
                summary.indexed_files += 1;
            }
            Ok(true)
        }
        Ok(metadata) => {
            let file_size = metadata.len();
            let modified_at = metadata
                .modified()
                .map(system_time_to_unix_timestamp_nanos)
                .unwrap_or(0);
            let extension = FontExtension::from_ext(
                font_path
                    .path
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or_default(),
            );

            let existing = if existed {
                forward_table
                    .get(font_path.relative_path.as_str())
                    .context("failed to read redb font index forward record")?
                    .map(|value| decode::<FontFileIndexRecord>(value.value()))
                    .transpose()?
            } else {
                None
            };

            match existing {
                Some(existing)
                    if index_record_matches_file(&existing, file_size, modified_at, extension) =>
                {
                    summary.skipped_unchanged_files += 1;
                    summary.indexed_files += 1;
                    Ok(true)
                }
                existing => {
                    to_analyze.push((font_path, existing));
                    Ok(false)
                }
            }
        }
    }
}

fn paths_equal_text(left: &str, right: &str) -> bool {
    left == right || left.eq_ignore_ascii_case(right)
}

pub(super) fn unix_timestamp_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn system_time_to_unix_timestamp_nanos(value: SystemTime) -> i64 {
    value
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        fs,
        time::{Duration, UNIX_EPOCH},
    };

    use super::*;
    use crate::index::schema::FontNameRecord;

    impl FontIndex {
        fn update_bound_root(
            &mut self,
            root: &Path,
            font_paths: &[PathBuf],
            scan_warnings: &[String],
        ) -> Result<ScanSummary> {
            self.update_bound_root_with_progress(root, font_paths, &[], scan_warnings, |_| {})
        }

        fn read_forward_records(&self) -> Result<BTreeMap<String, FontFileIndexRecord>> {
            let read_txn = self
                .db
                .begin_read()
                .context("failed to start redb font index read transaction")?;
            let forward_table = read_txn
                .open_table(FORWARD_INDEX_TABLE)
                .context("failed to open redb font index forward table")?;
            let mut records = BTreeMap::new();

            for entry in forward_table
                .iter()
                .context("failed to iterate redb font index forward table")?
            {
                let (key, value) = entry.context("failed to read redb font index forward row")?;
                let relative_path = key.value().to_owned();
                let record = decode::<FontFileIndexRecord>(value.value()).with_context(|| {
                    format!("failed to decode font index record {relative_path}")
                })?;
                records.insert(relative_path, record);
            }

            Ok(records)
        }
    }

    fn sample_name(value: &str) -> FontNameRecord {
        FontNameRecord {
            face_index: 0,
            name_id: 1,
            name: value.to_owned(),
            name_norm: value.to_lowercase(),
        }
    }

    #[test]
    fn update_keeps_existing_record_when_reanalysis_fails() -> anyhow::Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;
        let broken_path = font_root.join("broken.ttf");
        fs::write(&broken_path, b"not a font")?;

        let mut index = FontIndex::open(&db_path)?;
        let root_path = canonicalize_font_root(&font_root)?;
        let mut records = BTreeMap::new();
        records.insert(
            "broken.ttf".to_owned(),
            FontFileIndexRecord {
                file_size: 1,
                modified_at: 1,
                extension: FontExtension::Ttf,
                faces: Vec::new(),
                names: vec![sample_name("Broken Family")],
            },
        );
        let meta = build_meta_record(&root_path, 0, records.len() as u64);
        index.write_rebuilt_index(&meta, &records)?;

        let summary = index.update_bound_root(&font_root, &[broken_path], &[])?;

        assert_eq!(summary.failed_files, 1);
        assert_eq!(summary.indexed_files, 1);
        let records = index.read_forward_records()?;
        assert_eq!(
            records
                .get("broken.ttf")
                .map(|record| record.names[0].name.as_str()),
            Some("Broken Family")
        );
        Ok(())
    }

    #[test]
    fn modified_timestamp_keeps_subsecond_precision() {
        let first = UNIX_EPOCH + Duration::new(1, 100);
        let second = UNIX_EPOCH + Duration::new(1, 200);

        assert_ne!(
            system_time_to_unix_timestamp_nanos(first),
            system_time_to_unix_timestamp_nanos(second)
        );
    }

    #[test]
    fn update_bound_root_skips_rewrite_when_files_are_unchanged() -> anyhow::Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;
        let font_path = font_root.join("unchanged.ttf");
        fs::write(&font_path, b"dummy font bytes")?;
        let metadata = fs::metadata(&font_path)?;
        let modified_at = system_time_to_unix_timestamp_nanos(metadata.modified()?);

        let root_path = canonicalize_font_root(&font_root)?;
        let mut records = BTreeMap::new();
        records.insert(
            "unchanged.ttf".to_owned(),
            FontFileIndexRecord {
                file_size: metadata.len(),
                modified_at,
                extension: FontExtension::Ttf,
                faces: Vec::new(),
                names: vec![sample_name("Unchanged Family")],
            },
        );
        let meta = build_meta_record(&root_path, 42, records.len() as u64);
        let mut index = FontIndex::open(&db_path)?;
        index.write_rebuilt_index(&meta, &records)?;

        let summary = index.update_bound_root(&font_root, &[font_path], &[])?;

        assert_eq!(summary.scanned_files, 1);
        assert_eq!(summary.skipped_unchanged_files, 1);
        assert_eq!(summary.indexed_files, 1);
        assert_eq!(summary.unavailable_files, 0);
        assert_eq!(
            index.read_meta_record()?.expect("meta exists").scanned_at,
            42
        );
        Ok(())
    }

    #[test]
    fn update_bound_root_with_progress_reports_all_steps() -> anyhow::Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;
        let mut records = BTreeMap::new();
        let mut font_paths = Vec::new();
        for file_name in ["a.ttf", "b.ttf"] {
            let font_path = font_root.join(file_name);
            fs::write(&font_path, b"dummy")?;
            let metadata = fs::metadata(&font_path)?;
            font_paths.push(font_path);
            records.insert(
                file_name.to_owned(),
                FontFileIndexRecord {
                    file_size: metadata.len(),
                    modified_at: system_time_to_unix_timestamp_nanos(metadata.modified()?),
                    extension: FontExtension::Ttf,
                    faces: Vec::new(),
                    names: vec![sample_name("Test Family")],
                },
            );
        }

        let root_path = canonicalize_font_root(&font_root)?;
        let meta = build_meta_record(&root_path, 42, records.len() as u64);
        let mut index = FontIndex::open(&db_path)?;
        index.write_rebuilt_index(&meta, &records)?;

        let mut events = Vec::new();
        let summary = index.update_bound_root_with_progress(
            &font_root,
            &font_paths,
            &[],
            &[],
            |progress| {
                events.push((progress.processed_files, progress.total_files));
            },
        )?;

        assert_eq!(summary.skipped_unchanged_files, 2);
        assert_eq!(events, vec![(0, 2), (1, 2), (2, 2)]);
        Ok(())
    }

    #[test]
    fn incremental_removal_cleans_both_forward_and_multimap_reverse_tables() -> anyhow::Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;
        let kept_path = font_root.join("kept.ttf");
        fs::write(&kept_path, b"dummy")?;
        let kept_meta = fs::metadata(&kept_path)?;

        let root_path = canonicalize_font_root(&font_root)?;
        let mut records = BTreeMap::new();
        records.insert(
            "kept.ttf".to_owned(),
            FontFileIndexRecord {
                file_size: kept_meta.len(),
                modified_at: system_time_to_unix_timestamp_nanos(kept_meta.modified()?),
                extension: FontExtension::Ttf,
                faces: Vec::new(),
                names: vec![sample_name("Shared Family")],
            },
        );
        records.insert(
            "deleted.ttf".to_owned(),
            FontFileIndexRecord {
                file_size: 10,
                modified_at: 100,
                extension: FontExtension::Ttf,
                faces: Vec::new(),
                names: vec![sample_name("Shared Family"), sample_name("Gone Only")],
            },
        );

        let meta = build_meta_record(&root_path, 1, records.len() as u64);
        let mut index = FontIndex::open(&db_path)?;
        index.write_rebuilt_index(&meta, &records)?;

        let summary = index.update_bound_root(&font_root, &[kept_path], &[])?;
        assert_eq!(summary.skipped_unchanged_files, 1);
        assert_eq!(summary.indexed_files, 1);
        assert_eq!(summary.unavailable_files, 1);

        let shared = index.query_name("Shared Family")?;
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].relative_path, "kept.ttf");
        assert!(index.query_name("Gone Only")?.is_empty());
        Ok(())
    }

    #[test]
    fn rebuild_root_with_cancel_aborts_without_overwriting_existing_index() -> anyhow::Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;
        let new_path = font_root.join("new.ttf");
        fs::write(&new_path, b"not a font")?;

        let root_path = canonicalize_font_root(&font_root)?;
        let mut existing = BTreeMap::new();
        existing.insert(
            "kept.ttf".to_owned(),
            FontFileIndexRecord {
                file_size: 1,
                modified_at: 1,
                extension: FontExtension::Ttf,
                faces: Vec::new(),
                names: vec![sample_name("Kept Family")],
            },
        );
        let meta = build_meta_record(&root_path, 99, existing.len() as u64);
        let mut index = FontIndex::open(&db_path)?;
        index.write_rebuilt_index(&meta, &existing)?;

        let cancel = AtomicBool::new(true);
        let err = index
            .rebuild_root_with_cancel(&font_root, &[new_path], &[], |_| {}, &cancel)
            .expect_err("pre-cancelled rebuild should fail");
        assert!(is_index_cancelled(&err));

        let stored = index.read_forward_records()?;
        assert_eq!(stored.len(), 1);
        assert!(stored.contains_key("kept.ttf"));
        assert_eq!(index.read_meta_record()?.expect("meta").scanned_at, 99);
        Ok(())
    }

    #[test]
    fn parallel_scan_indexes_multiple_files_and_reports_progress() -> anyhow::Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;

        let mut font_paths = Vec::new();
        // Mix invalid files (fast deterministic error reporting) and, if available, a real system font.
        for i in 0..4 {
            let path = font_root.join(format!("bad_{i}.ttf"));
            fs::write(&path, b"invalid")?;
            font_paths.push(path);
        }
        let system_font = std::env::var_os("WINDIR")
            .map(|w| PathBuf::from(w).join("Fonts").join("arial.ttf"))
            .unwrap_or_default();
        let has_real_font = system_font.is_file();
        if has_real_font {
            let arial_1 = font_root.join("arial_1.ttf");
            let arial_2 = font_root.join("arial_2.ttf");
            fs::copy(&system_font, &arial_1)?;
            fs::copy(&system_font, &arial_2)?;
            font_paths.push(arial_1);
            font_paths.push(arial_2);
        }

        let expected_total = if has_real_font { 6 } else { 4 };
        let expected_indexed = if has_real_font { 2 } else { 0 };

        let mut index = FontIndex::open(&db_path)?;
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let summary = index.rebuild_root_with_cancel(
            &font_root,
            &font_paths,
            &[],
            |progress| events.push((progress.processed_files, progress.total_files)),
            &cancel,
        )?;

        assert_eq!(summary.scanned_files, expected_total);
        assert_eq!(summary.indexed_files, expected_indexed);
        assert_eq!(summary.failed_files, 4);
        assert_eq!(events.first().copied(), Some((0, expected_total)));
        assert_eq!(
            events.last().copied(),
            Some((expected_total, expected_total))
        );
        Ok(())
    }

    #[test]
    fn open_and_inspect_recover_corrupted_db_without_deleting_locked_db() -> anyhow::Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir(&font_root)?;

        // 1. Corrupt non-empty bytes on disk: inspect reports MissingMetadata, open self-heals.
        fs::write(&db_path, b"definitely not a valid redb file header!!")?;
        assert_eq!(
            inspect_existing_index(&db_path, &font_root)?,
            FontIndexInspection::MissingMetadata
        );
        let index = FontIndex::open(&db_path)?;

        // 2. While `index` holds the exclusive lock, a second FontIndex::open must fail with
        //    DatabaseAlreadyOpen AND must NOT delete or overwrite `db_path`.
        let locked_err = match FontIndex::open(&db_path) {
            Ok(_) => panic!("opening an already-open redb database must fail"),
            Err(err) => err,
        };
        assert!(!is_recoverable_index_error(&locked_err));
        drop(index);
        assert!(db_path.is_file());
        Ok(())
    }

    #[test]
    fn incremental_update_protects_inaccessible_subdirs_and_removes_disappeared_files()
    -> anyhow::Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let font_root = temp_dir.path().join("fonts");
        let db_path = temp_dir.path().join("font_index.redb");
        fs::create_dir_all(font_root.join("Restricted"))?;

        let root_path = canonicalize_font_root(&font_root)?;
        let mut records = BTreeMap::new();
        records.insert(
            "Restricted/protected.ttf".to_owned(),
            FontFileIndexRecord {
                file_size: 10,
                modified_at: 100,
                extension: FontExtension::Ttf,
                faces: Vec::new(),
                names: vec![sample_name("Protected Family")],
            },
        );
        records.insert(
            "vanished.ttf".to_owned(),
            FontFileIndexRecord {
                file_size: 10,
                modified_at: 100,
                extension: FontExtension::Ttf,
                faces: Vec::new(),
                names: vec![sample_name("Vanished Family")],
            },
        );

        let meta = build_meta_record(&root_path, 1, records.len() as u64);
        let mut index = FontIndex::open(&db_path)?;
        index.write_rebuilt_index(&meta, &records)?;

        // Pass `vanished.ttf` in `font_paths` even though it is absent on disk (simulates race
        // where file disappears between directory walk and metadata read), and pass `restricted`
        // (different casing) in `inaccessible_dirs`.
        let summary = index.update_bound_root_with_progress(
            &font_root,
            &[font_root.join("vanished.ttf")],
            &[font_root.join("restricted")],
            &[],
            |_| {},
        )?;

        assert_eq!(summary.indexed_files, 1);
        assert_eq!(summary.unavailable_files, 1);
        assert_eq!(index.query_name("Protected Family")?.len(), 1);
        assert!(index.query_name("Vanished Family")?.is_empty());
        Ok(())
    }

    #[test]
    fn non_canonical_root_resolves_disappeared_fonts_and_inaccessible_dirs() -> anyhow::Result<()> {
        let canonical_root = Path::new(r"C:\Users\runneradmin\AppData\Local\Temp\fonts");
        let raw_root = Path::new(r"C:\Users\RUNNER~1\AppData\Local\Temp\fonts");

        let mut summary = ScanSummary::default();
        let prepared = prepare_font_paths(
            canonical_root,
            raw_root,
            &[raw_root.join("vanished.ttf")],
            &[],
            &mut summary,
        )?;
        assert_eq!(prepared.len(), 1);
        assert_eq!(prepared[0].relative_path, "vanished.ttf");
        assert_eq!(prepared[0].path, canonical_root.join("vanished.ttf"));

        let prefixes =
            collect_inaccessible_prefixes(canonical_root, raw_root, &[raw_root.join("restricted")]);
        assert_eq!(prefixes, vec![vec!["restricted".to_owned()]]);
        assert!(is_under_inaccessible_dir(
            "Restricted/protected.ttf",
            &prefixes
        ));
        Ok(())
    }
}
