use std::path::{Path, PathBuf};

use anyhow::Result;
use argh::FromArgs;
use sub_font_loader::font::index::export_raw_tables_from_path;

/// export the three redb font index tables beside the database
#[derive(Debug, FromArgs)]
struct Cli {
    /// redb database path to export
    #[argh(positional)]
    db_path: PathBuf,
}

fn main() -> Result<()> {
    let cli: Cli = argh::from_env();
    let output_dir = cli
        .db_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let summary = export_raw_tables_from_path(&cli.db_path, output_dir)?;

    println!("Exported redb font index tables:");
    println!("  {}", summary.meta_path.display());
    println!(
        "  {} ({} row(s))",
        summary.forward_index_path.display(),
        summary.forward_rows
    );
    println!(
        "  {} ({} row(s))",
        summary.reverse_index_path.display(),
        summary.reverse_rows
    );

    Ok(())
}
