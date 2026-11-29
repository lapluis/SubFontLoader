use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use redb::{ReadOnlyDatabase, ReadableDatabase, ReadableTable};

use super::{
    schema::{
        FORWARD_INDEX_TABLE, FontFileIndexRecord, MetaRecord, REVERSE_INDEX_TABLE, decode,
        decode_reverse_paths,
    },
    store::{FontIndex, read_current_meta_record},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawTableExportSummary {
    pub meta_path: PathBuf,
    pub forward_index_path: PathBuf,
    pub reverse_index_path: PathBuf,
    pub forward_rows: usize,
    pub reverse_rows: usize,
}

impl FontIndex {
    pub fn export_names_csv<W: Write>(&self, writer: W) -> Result<()> {
        let mut csv_writer = csv::Writer::from_writer(writer);
        csv_writer
            .write_record([
                "relative_path",
                "extension",
                "file_size",
                "modified_at",
                "name",
                "name_norm",
                "face_index",
                "weight_class",
                "is_italic",
                "name_id",
                "platform_id",
                "encoding_id",
                "language_id",
            ])
            .context("failed to write font name CSV header")?;

        let read_txn = self
            .db
            .begin_read()
            .context("failed to start redb font index read transaction")?;
        read_current_meta_record(&read_txn)?;

        let forward_table = read_txn
            .open_table(FORWARD_INDEX_TABLE)
            .context("failed to open redb font index forward table")?;

        for entry in forward_table
            .iter()
            .context("failed to iterate redb font index forward table")?
        {
            let (key, value) = entry.context("failed to read redb font index forward row")?;
            let relative_path = key.value().to_owned();
            let record = decode::<FontFileIndexRecord>(value.value())
                .with_context(|| format!("failed to decode font index record {relative_path}"))?;

            for name in record.names {
                csv_writer
                    .write_record([
                        relative_path.clone(),
                        record.extension.clone(),
                        record.file_size.to_string(),
                        record.modified_at.to_string(),
                        name.name,
                        name.name_norm,
                        name.face_index.to_string(),
                        name.weight_class
                            .map(|value| value.to_string())
                            .unwrap_or_default(),
                        name.is_italic.to_string(),
                        name.name_id.to_string(),
                        name.platform_id.to_string(),
                        name.encoding_id.to_string(),
                        name.language_id.to_string(),
                    ])
                    .context("failed to write font name CSV row")?;
            }
        }

        csv_writer
            .flush()
            .context("failed to flush font name CSV writer")?;
        Ok(())
    }

    pub fn export_raw_tables(&self, output_dir: &Path) -> Result<RawTableExportSummary> {
        let read_txn = self
            .db
            .begin_read()
            .context("failed to start redb font index read transaction")?;
        export_raw_tables_from_txn(&read_txn, output_dir)
    }
}

pub fn export_raw_tables_from_path(
    db_path: &Path,
    output_dir: &Path,
) -> Result<RawTableExportSummary> {
    if !db_path.is_file() {
        bail!("redb database path is not a file: {}", db_path.display());
    }

    let db = ReadOnlyDatabase::open(db_path)
        .with_context(|| format!("failed to open redb database {}", db_path.display()))?;
    let read_txn = db
        .begin_read()
        .context("failed to start redb font index read transaction")?;
    export_raw_tables_from_txn(&read_txn, output_dir)
}

fn export_raw_tables_from_txn(
    read_txn: &redb::ReadTransaction,
    output_dir: &Path,
) -> Result<RawTableExportSummary> {
    let meta = read_current_meta_record(read_txn)?;

    let meta_path = output_dir.join("meta.json");
    let forward_index_path = output_dir.join("forward_index.csv");
    let reverse_index_path = output_dir.join("reverse_index.csv");

    let meta_file = File::create(&meta_path)
        .with_context(|| format!("failed to create {}", meta_path.display()))?;
    export_meta_json(meta_file, &meta)
        .with_context(|| format!("failed to export {}", meta_path.display()))?;

    let forward_index_file = File::create(&forward_index_path)
        .with_context(|| format!("failed to create {}", forward_index_path.display()))?;
    let forward_rows = export_forward_index_csv(read_txn, forward_index_file)
        .with_context(|| format!("failed to export {}", forward_index_path.display()))?;

    let reverse_index_file = File::create(&reverse_index_path)
        .with_context(|| format!("failed to create {}", reverse_index_path.display()))?;
    let reverse_rows = export_reverse_index_csv(read_txn, reverse_index_file)
        .with_context(|| format!("failed to export {}", reverse_index_path.display()))?;

    Ok(RawTableExportSummary {
        meta_path,
        forward_index_path,
        reverse_index_path,
        forward_rows,
        reverse_rows,
    })
}

fn export_meta_json<W: Write>(mut writer: W, meta: &MetaRecord) -> Result<()> {
    serde_json::to_writer_pretty(&mut writer, meta)
        .context("failed to write redb font index metadata JSON")?;
    writer
        .write_all(b"\n")
        .context("failed to finish redb font index metadata JSON")?;
    Ok(())
}

fn export_forward_index_csv<W: Write>(
    read_txn: &redb::ReadTransaction,
    writer: W,
) -> Result<usize> {
    let mut csv_writer = csv::Writer::from_writer(writer);
    csv_writer
        .write_record([
            "relative_path",
            "extension",
            "file_size",
            "modified_at",
            "name_count",
            "names_json",
        ])
        .context("failed to write forward index CSV header")?;

    let forward_table = read_txn
        .open_table(FORWARD_INDEX_TABLE)
        .context("failed to open redb font index forward table")?;
    let mut row_count = 0usize;

    for entry in forward_table
        .iter()
        .context("failed to iterate redb font index forward table")?
    {
        let (key, value) = entry.context("failed to read redb font index forward row")?;
        let relative_path = key.value().to_owned();
        let record = decode::<FontFileIndexRecord>(value.value())
            .with_context(|| format!("failed to decode font index record {relative_path}"))?;
        let name_count = record.names.len();
        let names_json = serde_json::to_string(&record.names)
            .with_context(|| format!("failed to encode names for {relative_path}"))?;

        csv_writer
            .write_record([
                relative_path,
                record.extension,
                record.file_size.to_string(),
                record.modified_at.to_string(),
                name_count.to_string(),
                names_json,
            ])
            .context("failed to write forward index CSV row")?;
        row_count += 1;
    }

    csv_writer
        .flush()
        .context("failed to flush forward index CSV writer")?;
    Ok(row_count)
}

fn export_reverse_index_csv<W: Write>(
    read_txn: &redb::ReadTransaction,
    writer: W,
) -> Result<usize> {
    let mut csv_writer = csv::Writer::from_writer(writer);
    csv_writer
        .write_record(["name_norm", "relative_path"])
        .context("failed to write reverse index CSV header")?;

    let reverse_table = read_txn
        .open_table(REVERSE_INDEX_TABLE)
        .context("failed to open redb font index reverse table")?;
    let mut row_count = 0usize;

    for entry in reverse_table
        .iter()
        .context("failed to iterate redb font index reverse table")?
    {
        let (key, value) = entry.context("failed to read redb font index reverse row")?;
        let name_norm = key.value();

        for relative_path in decode_reverse_paths(value.value()) {
            csv_writer
                .write_record([name_norm, relative_path.as_str()])
                .context("failed to write reverse index CSV row")?;
            row_count += 1;
        }
    }

    csv_writer
        .flush()
        .context("failed to flush reverse index CSV writer")?;
    Ok(row_count)
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, fs};

    use super::*;
    use crate::font::index::{
        schema::{FontFileIndexRecord, FontNameRecord, build_meta_record},
        store::FontIndex,
    };

    #[test]
    fn export_preserves_surrounding_spaces_in_reverse_index_csv() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let db_path = temp_dir.path().join("font_index.redb");

        let mut records = BTreeMap::new();
        records.insert(
            " Spaced Font.ttf ".to_owned(),
            FontFileIndexRecord {
                file_size: 100,
                modified_at: 200,
                extension: "ttf".to_owned(),
                faces: Vec::new(),
                names: vec![FontNameRecord {
                    face_index: 0,
                    name_id: 1,
                    platform_id: 3,
                    encoding_id: 1,
                    language_id: 0x0409,
                    name: "Spaced Family".to_owned(),
                    name_norm: "spaced family".to_owned(),
                    weight_class: Some(400),
                    is_italic: false,
                }],
            },
        );
        let meta = build_meta_record(Path::new("D:\\Fonts"), 123, records.iter());
        let index = FontIndex::open(&db_path)?;
        index.write_rebuilt_index(&meta, &records)?;
        drop(index);

        let summary = export_raw_tables_from_path(&db_path, temp_dir.path())?;
        assert_eq!(summary.forward_rows, 1);
        assert_eq!(summary.reverse_rows, 1);
        assert!(fs::read_to_string(&summary.meta_path)?.contains("\"total_font_files\": 1"));
        assert!(fs::read_to_string(&summary.forward_index_path)?.contains(" Spaced Font.ttf "));
        assert!(
            fs::read_to_string(&summary.reverse_index_path)?
                .contains("spaced family, Spaced Font.ttf ")
        );
        Ok(())
    }
}
