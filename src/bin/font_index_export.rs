use std::{fs::File, io::Write, path::PathBuf};

use anyhow::{Context, Result, bail};
use argh::FromArgs;
use redb::{Database, ReadableDatabase, ReadableTable};
use sub_font_loader::font::index::{
    FORWARD_INDEX_TABLE, FontFileIndexRecord, META_KEY, META_TABLE, MetaRecord,
    REVERSE_INDEX_TABLE, SCHEMA_VERSION, decode, decode_reverse_paths,
};

/// export the three redb font index tables beside the database
#[derive(Debug, FromArgs)]
struct Cli {
    /// redb database path to export
    #[argh(positional)]
    db_path: PathBuf,
}

fn main() -> Result<()> {
    let cli: Cli = argh::from_env();
    run(cli)
}

fn run(cli: Cli) -> Result<()> {
    if !cli.db_path.is_file() {
        bail!(
            "redb database path is not a file: {}",
            cli.db_path.display()
        );
    }

    let output_dir = cli
        .db_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let meta_path = output_dir.join("meta.json");
    let forward_index_path = output_dir.join("forward_index.csv");
    let reverse_index_path = output_dir.join("reverse_index.csv");

    let db = Database::open(&cli.db_path)
        .with_context(|| format!("failed to open redb database {}", cli.db_path.display()))?;
    let read_txn = db
        .begin_read()
        .context("failed to start redb font index read transaction")?;
    let meta = read_current_meta_record(&read_txn)?;

    let meta_file = File::create(&meta_path)
        .with_context(|| format!("failed to create {}", meta_path.display()))?;
    export_meta_json(meta_file, &meta)
        .with_context(|| format!("failed to export {}", meta_path.display()))?;

    let forward_index_file = File::create(&forward_index_path)
        .with_context(|| format!("failed to create {}", forward_index_path.display()))?;
    let forward_rows = export_forward_index_csv(&read_txn, forward_index_file)
        .with_context(|| format!("failed to export {}", forward_index_path.display()))?;

    let reverse_index_file = File::create(&reverse_index_path)
        .with_context(|| format!("failed to create {}", reverse_index_path.display()))?;
    let reverse_rows = export_reverse_index_csv(&read_txn, reverse_index_file)
        .with_context(|| format!("failed to export {}", reverse_index_path.display()))?;

    println!("Exported redb font index tables:");
    println!("  {}", meta_path.display());
    println!("  {} ({forward_rows} row(s))", forward_index_path.display());
    println!("  {} ({reverse_rows} row(s))", reverse_index_path.display());

    Ok(())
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

fn read_current_meta_record(read_txn: &redb::ReadTransaction) -> Result<MetaRecord> {
    let meta_table = read_txn
        .open_table(META_TABLE)
        .context("failed to open redb font index meta table")?;
    let meta = meta_table
        .get(META_KEY)
        .context("failed to read redb font index metadata")?
        .map(|value| decode::<MetaRecord>(value.value()))
        .transpose()?
        .context("redb font index metadata is missing")?;

    if meta.schema_version != SCHEMA_VERSION {
        bail!("redb font index schema is outdated; update the font index first");
    }

    Ok(meta)
}

#[cfg(test)]
mod tests {
    use super::*;
    use redb::Database;
    use sub_font_loader::font::index::FontNameRecord;

    fn write_sample_db(db_path: &std::path::Path) -> Result<()> {
        let db = Database::create(db_path)?;
        let write_txn = db.begin_write()?;

        let meta = MetaRecord {
            schema_version: SCHEMA_VERSION,
            root_path: "D:\\Fonts".to_owned(),
            scanned_at: 123,
            total_font_files: 1,
            ttf_count: 1,
            otf_count: 0,
            ttc_count: 0,
            total_names: 1,
            family_name_count: 1,
            subfamily_name_count: 0,
            full_name_count: 0,
            postscript_name_count: 0,
        };
        let meta_bytes = bincode::serde::encode_to_vec(&meta, bincode::config::standard())?;
        {
            let mut table = write_txn.open_table(META_TABLE)?;
            table.insert(META_KEY, meta_bytes.as_slice())?;
        }

        let record = FontFileIndexRecord {
            file_size: 100,
            modified_at: 200,
            extension: "ttf".to_owned(),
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
        };
        let record_bytes = bincode::serde::encode_to_vec(&record, bincode::config::standard())?;
        {
            let mut table = write_txn.open_table(FORWARD_INDEX_TABLE)?;
            table.insert(" Spaced Font.ttf ", record_bytes.as_slice())?;
        }
        {
            let mut table = write_txn.open_table(REVERSE_INDEX_TABLE)?;
            table.insert("spaced family", " Spaced Font.ttf ")?;
        }

        write_txn.commit()?;
        Ok(())
    }

    #[test]
    fn export_preserves_surrounding_spaces_in_reverse_index_csv() -> Result<()> {
        let temp_dir = tempfile::tempdir()?;
        let db_path = temp_dir.path().join("font_index.redb");
        write_sample_db(&db_path)?;

        let db = Database::open(&db_path)?;
        let read_txn = db.begin_read()?;
        let meta = read_current_meta_record(&read_txn)?;

        let mut meta_buf = Vec::new();
        export_meta_json(&mut meta_buf, &meta)?;
        let meta_json = String::from_utf8(meta_buf)?;
        assert!(meta_json.contains("\"total_font_files\": 1"));

        let mut forward_buf = Vec::new();
        let forward_rows = export_forward_index_csv(&read_txn, &mut forward_buf)?;
        assert_eq!(forward_rows, 1);
        assert!(String::from_utf8(forward_buf)?.contains(" Spaced Font.ttf "));

        let mut reverse_buf = Vec::new();
        let reverse_rows = export_reverse_index_csv(&read_txn, &mut reverse_buf)?;
        assert_eq!(reverse_rows, 1);
        let reverse_csv = String::from_utf8(reverse_buf)?;
        assert!(reverse_csv.contains("spaced family, Spaced Font.ttf "));
        Ok(())
    }
}
