use std::{env, fs, path::PathBuf, process::Command};

use sub_font_loader::font;

fn first_system_ttf() -> Option<PathBuf> {
    let fonts_dir = PathBuf::from(env::var_os("WINDIR")?).join("Fonts");
    fs::read_dir(fonts_dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ttf"))
        })
}

#[test]
fn subtitle_fonts_cli_reports_required_and_unused_fonts() -> anyhow::Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let ass_path = temp_dir.path().join("episode.ass");
    fs::write(
        &ass_path,
        concat!(
            "[V4+ Styles]\n",
            "Format: Name, Fontname\n",
            "Style: Default,Arial\n",
            "Style: Alt,Times New Roman\n",
            "Style: Unused,Comic Sans MS\n",
            "[Events]\n",
            "Format: Style, Text\n",
            "Dialogue: Default,{\\t(0,500,\\fnFancy Sans)\\rAlt}Hello\n",
        ),
    )?;

    let output = Command::new(env!("CARGO_BIN_EXE_subtitle_fonts"))
        .arg(&ass_path)
        .output()?;

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Arial"));
    assert!(stdout.contains("Fancy Sans"));
    assert!(stdout.contains("Times New Roman"));
    assert!(stdout.contains("Declared but unused:\n  Comic Sans MS"));
    Ok(())
}

#[test]
fn font_analysis_font_index_and_export_clis_work_end_to_end() -> anyhow::Result<()> {
    let Some(system_font) = first_system_ttf() else {
        return Ok(());
    };

    let temp_dir = tempfile::tempdir()?;
    let font_dir = temp_dir.path().join("fonts");
    fs::create_dir(&font_dir)?;
    let copied_font = font_dir.join("Sample.ttf");
    fs::copy(&system_font, &copied_font)?;

    let analysis = font::analyze_font_file(&copied_font)?;
    let Some(family_name) = analysis
        .faces
        .first()
        .and_then(|face| face.family_name.clone())
    else {
        return Ok(());
    };

    let aliases_csv = temp_dir.path().join("aliases.csv");
    let analysis_out = Command::new(env!("CARGO_BIN_EXE_font_analysis"))
        .args(["-o"])
        .arg(&aliases_csv)
        .arg(&font_dir)
        .output()?;
    assert!(
        analysis_out.status.success(),
        "font_analysis stderr: {}",
        String::from_utf8_lossy(&analysis_out.stderr)
    );
    assert!(fs::read_to_string(&aliases_csv)?.contains(&family_name));

    let db_path = temp_dir.path().join("font_index.redb");
    let scan_out = Command::new(env!("CARGO_BIN_EXE_font_index"))
        .arg("scan")
        .arg("--db")
        .arg(&db_path)
        .arg(&font_dir)
        .output()?;
    assert!(
        scan_out.status.success(),
        "font_index scan stderr: {}",
        String::from_utf8_lossy(&scan_out.stderr)
    );
    assert!(String::from_utf8_lossy(&scan_out.stdout).contains("Indexed files: 1"));

    let query_out = Command::new(env!("CARGO_BIN_EXE_font_index"))
        .arg("query")
        .arg("--db")
        .arg(&db_path)
        .arg(&family_name)
        .output()?;
    assert!(
        query_out.status.success(),
        "font_index query stderr: {}",
        String::from_utf8_lossy(&query_out.stderr)
    );
    assert!(String::from_utf8_lossy(&query_out.stdout).contains("Sample.ttf"));

    let sub_path = temp_dir.path().join("sub.ass");
    fs::write(
        &sub_path,
        format!(
            "[V4+ Styles]\nFormat: Name, Fontname\nStyle: Default,{family_name}\n[Events]\nFormat: Style, Text\nDialogue: Default,Hi\n"
        ),
    )?;
    let resolve_out = Command::new(env!("CARGO_BIN_EXE_font_index"))
        .arg("resolve-subtitles")
        .arg("--db")
        .arg(&db_path)
        .arg(&sub_path)
        .output()?;
    assert!(
        resolve_out.status.success(),
        "font_index resolve-subtitles stderr: {}",
        String::from_utf8_lossy(&resolve_out.stderr)
    );
    assert!(String::from_utf8_lossy(&resolve_out.stdout).contains("Sample.ttf"));

    let names_csv = temp_dir.path().join("names.csv");
    let csv_out = Command::new(env!("CARGO_BIN_EXE_font_index"))
        .arg("export-csv")
        .arg("--db")
        .arg(&db_path)
        .arg(&names_csv)
        .output()?;
    assert!(
        csv_out.status.success(),
        "font_index export-csv stderr: {}",
        String::from_utf8_lossy(&csv_out.stderr)
    );
    assert!(fs::read_to_string(&names_csv)?.contains("Sample.ttf"));

    let export_out = Command::new(env!("CARGO_BIN_EXE_font_index_export"))
        .arg(&db_path)
        .output()?;
    assert!(
        export_out.status.success(),
        "font_index_export stderr: {}",
        String::from_utf8_lossy(&export_out.stderr)
    );
    assert!(!fs::read_to_string(temp_dir.path().join("meta.json"))?.is_empty());
    assert!(fs::read_to_string(temp_dir.path().join("forward_index.csv"))?.contains("Sample.ttf"));
    assert!(fs::read_to_string(temp_dir.path().join("reverse_index.csv"))?.contains("Sample.ttf"));

    Ok(())
}
