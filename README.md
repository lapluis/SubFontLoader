# Sub Font Loader

Sub Font Loader is a Windows-focused Rust toolkit for working with fonts used by ASS/SSA subtitles. It can inspect subtitle files for required font families, analyze font name aliases, build a local redb index of fonts, and temporarily load font files so other Windows programs can see them.

Inspired by [yzwduck/FontLoaderSub](https://github.com/yzwduck/FontLoaderSub).

## Features

- Discover supported font files: `.ttf`, `.otf`, and `.ttc`
- Discover supported subtitle files: `.ass` and `.ssa`
- Extract font bundles from `.zip`, `.7z`, and `.rar` archives
- Temporarily register fonts with Windows and unload them on exit
- Parse ASS/SSA styles and override tags such as `\fn` and `\r`
- Analyze font family, full-name, and PostScript-name aliases
- Store searchable font names in a redb index
- Use a native Windows GUI to index a font directory, resolve subtitle fonts,
  and temporarily load only the local fonts that are needed
- Export font index name data to CSV

## Requirements

- Windows **ONLY**
- Rust toolchain with Cargo (Rust 1.88 or newer)

## Build

```powershell
git clone https://github.com/lapluis/sub_font_loader.git
cd sub_font_loader
cargo build --release --target x86_64-pc-windows-msvc
```

The compiled binaries are written under `target\x86_64-pc-windows-msvc\release\`.

## Binaries

### `font_loader`

Temporarily load fonts from a directory or archive. Loaded fonts stay visible to other programs until you press Enter, press Ctrl+C, or the process exits.

```powershell
cargo run --bin font_loader -- <directory-or-archive>
```

Examples:

```powershell
cargo run --bin font_loader -- .\fonts
cargo run --bin font_loader -- .\release-bundle.zip
cargo run --bin font_loader -- --no-recursive .\fonts
cargo run --bin font_loader -- --no-hold .\fonts
cargo run --bin font_loader -- --keep-extracted .\bundle.7z
```

Options:

- `--no-recursive`: scan only the top level of the input directory or extracted archive
- `--no-hold`: unload immediately after loading instead of waiting
- `--keep-extracted`: keep the temporary extraction directory for archive input; the kept path is printed

Archive inputs are limited to 20,000 entries, 512 MiB per extracted entry, and 4 GiB total extracted size.

### `system_font_families`

List font families currently visible through the Windows GDI font APIs. This is useful for confirming that temporarily loaded fonts are visible to other programs.

```powershell
cargo run --bin system_font_families
cargo run --bin system_font_families -- "Noto Sans"
cargo run --bin system_font_families -- --include-vertical
```

By default, GDI vertical aliases whose names start with `@` are skipped.

### `subtitle_fonts`

Analyze ASS/SSA subtitle files and print the fonts they require without loading anything.

```powershell
cargo run --bin subtitle_fonts -- <subtitle-file-or-directory>
```

Examples:

```powershell
cargo run --bin subtitle_fonts -- .\subs
cargo run --bin subtitle_fonts -- --no-recursive .\episode.ass
```

The report includes:

- Required fonts used by styles and inline tags
- Declared style fonts
- Declared style fonts that are not used by any dialogue
- Inline fonts from override tags
- Missing styles referenced by dialogue lines

### `font_analysis`

Analyze font files and print or export the aliases found in their name tables.

```powershell
cargo run --bin font_analysis -- <font-file-or-directory>
```

Examples:

```powershell
cargo run --bin font_analysis -- .\fonts
cargo run --bin font_analysis -- --no-recursive .\fonts
cargo run --bin font_analysis -- -o aliases.csv .\fonts
```

### `font_index`

Build and query a redb font name index. The default database path is `font_index.redb`.

Scan a font directory:

```powershell
cargo run --bin font_index -- scan --db font_index.redb .\fonts
```

Query one font name:

```powershell
cargo run --bin font_index -- query --db font_index.redb "Noto Sans CJK SC"
```

Resolve fonts required by subtitle files:

```powershell
cargo run --bin font_index -- resolve-subtitles --db font_index.redb .\subs
```

Export indexed names:

```powershell
cargo run --bin font_index -- export-csv --db font_index.redb names.csv
```

The index normalizes font names with Unicode NFKC normalization, whitespace collapse, case folding, and leading `@` removal. Index updates compare file path, size, and nanosecond modification time, skip unchanged files, remove files that disappeared from the scan root, and analyze only new or modified font files. Reverse lookup maps normalized family, full, and PostScript names to deduplicated font file paths; subfamily names are retained in the forward index for inspection.

### `font_index_export`

Export the raw redb index tables beside the database as `meta.json`, `forward_index.csv`, and `reverse_index.csv`.

```powershell
cargo run --bin font_index_export -- font_index.redb
```

### `sub_font_loader_gui`

Open the native Windows GUI:

```powershell
cargo run --bin sub_font_loader_gui
```

The GUI stores `sub_font_loader.toml` and `font_index.redb` next to the GUI executable. If `font_root` is empty in the config file, the executable directory is used as the default font directory. By default the GUI updates the index on startup, auto-loads subtitle inputs passed through argv, and skips local fonts whose names are already available from system-installed fonts. Switching the font directory rebuilds the index for the new root; the Update Index button performs incremental updates for the current root. The Load Subtitles button changes to Unload Fonts after a load completes, and additional loads or drag-and-drop inputs are ignored until the current load is unloaded. The window enforces a minimum size so controls stay visible when resized. Fonts that fail to unload stay in the session, and pressing Unload Fonts again retries them.

```toml
font_root = ""
auto_index_on_startup = true
auto_load_startup_subtitles = true
avoid_system_fonts = true
```

## Typical Workflow

1. Index your local font library:

   ```powershell
   cargo run --bin font_index -- scan D:\Fonts
   ```

2. Check which subtitle fonts are required and which are missing:

   ```powershell
   cargo run --bin font_index -- resolve-subtitles .\subs
   ```

3. Temporarily load a folder or release archive of fonts while muxing, previewing, or rendering:
   
   ```powershell
   cargo run --bin font_loader -- .\fonts
   ```

## Library Layout

- `archive`: safe extraction for ZIP, 7z, and RAR inputs
- `discover`: recursive and top-level font discovery
- `font`: font name-table analysis and redb indexing
- `font_loader`: Windows font registration wrappers
- `gui`: Windows-only native GUI and background worker orchestration
- `input`: directory/archive preparation
- `session`: load/unload lifecycle management
- `subtitle`: ASS/SSA parsing and font usage analysis
