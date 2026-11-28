# Sub Font Loader

Sub Font Loader is a Windows-only Rust toolkit for fonts used by ASS/SSA subtitles. It inspects subtitle files for the font families they need, analyzes font name aliases, builds a local redb index of fonts, and temporarily registers font files with Windows so other applications can see them. It ships both CLI tools and a native GUI.

## Contents

- [Features](#features)
- [Requirements](#requirements)
- [Build](#build)
- [Quick start](#quick-start)
- [Binaries](#binaries)
- [Library layout](#library-layout)
- [Development](#development)
- [License](#license)
- [Acknowledgements](#acknowledgements)

## Features

- Discover supported font files: `.ttf`, `.otf`, and `.ttc`
- Discover supported subtitle files: `.ass` and `.ssa`
- Extract font bundles from `.zip`, `.7z`, and `.rar` archives
- Parse ASS/SSA styles and override tags such as `\fn`, `\r`, and `\t(...)`
- Detect subtitle text encodings across UTF-8/UTF-16 (with or without BOM), ASS `Encoding` charset hints (`Shift-JIS`, `Big5`, `EUC-KR`, `GB18030`), and CJK fallbacks
- Analyze font family, full-name, and PostScript-name aliases
- Store searchable font names in a redb index
- Temporarily register fonts with Windows and unload them on exit
- Use a native Windows GUI to index a font directory (with live progress), resolve subtitle files/directories/archives, toggle settings in-window, and temporarily load only the local fonts that are needed
- Export index data as name CSV or raw table dumps

## Requirements

- Windows **ONLY**
- Rust 1.88 or newer with Cargo, using the MSVC target (`x86_64-pc-windows-msvc`)

## Build

```powershell
git clone https://github.com/lapluis/sub_font_loader.git
cd sub_font_loader
cargo build --release --target x86_64-pc-windows-msvc
```

The compiled binaries are written under `target\x86_64-pc-windows-msvc\release\`.

## Quick start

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

## Binaries

Run any binary with `cargo run --bin <name> -- [args]`. Release builds produce the same set under `target\x86_64-pc-windows-msvc\release\`.

| Binary | Purpose |
| --- | --- |
| `font_loader` | Temporarily load fonts from a directory or archive |
| `system_font_families` | List font families visible through Windows GDI |
| `subtitle_fonts` | Report fonts required by ASS/SSA files without loading them |
| `font_analysis` | Inspect font name-table aliases and optionally export them as CSV |
| `font_index` | Scan, query, resolve, and export the redb font index |
| `font_index_export` | Dump the raw redb index tables as JSON/CSV |
| `sub_font_loader_gui` | Native GUI for indexing, resolving, and loading fonts |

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

Unreadable subtitle files are reported as warnings and skipped; the command fails only when no file can be analyzed.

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

The index normalizes font names with Unicode NFKC normalization, whitespace collapse, case folding, and leading `@` removal. Reverse lookup maps normalized family, full, and PostScript names to deduplicated font file paths; subfamily names are retained in the forward index for inspection.

`scan` always rebuilds the index. Incremental updates, used by the GUI's startup check and Update Index button, compare file path, size, and nanosecond modification time, skip unchanged files, remove files that disappeared from the scan root, and analyze only new or modified font files.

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

Subtitle files or directories can be passed on startup:

```powershell
cargo run --bin sub_font_loader_gui -- .\subs
```

The GUI stores `sub_font_loader.toml` and `font_index.redb` next to the GUI executable.

Behavior:

- On startup it checks the index and applies incremental updates when `auto_index_on_startup` is enabled (skipping database rewrites when no indexed file has changed).
- Subtitle files, directories, or `.zip`/`.7z`/`.rar` subtitle archives passed through argv or drag-and-drop are supported; startup inputs are auto-loaded when `auto_load_startup_subtitles` is enabled.
- Separate **Load Files / Archive...** (supports `.ass`, `.ssa`, `.zip`, `.7z`, `.rar`) and **Load Folder...** buttons, in-window configuration checkboxes, a progress bar during indexing, and a native multi-pane status bar.
- Categorized, color-coded results table with filter buttons (`All`, `Loaded`, `Missing`, `Failed`, `System`, `Unused`), double-click row copy, **Copy Report**, and a **Raw Text View** / **Table View** toggle.
- With `avoid_system_fonts`, aliases already provided by system-installed fonts are skipped.
- Switching the font directory rebuilds the index for the new root; Update Index performs an incremental update for the current root.
- The Load Files / Archive... button changes to Unload Fonts after a load completes, and additional loads or drag-and-drop inputs are ignored until the current load is unloaded.
- The window enforces a minimum size so controls stay visible when resized.
- Fonts that fail to unload stay in the session, and pressing Unload Fonts again retries them.

Configuration (`sub_font_loader.toml`):

```toml
font_root = ""
auto_index_on_startup = true
auto_load_startup_subtitles = true
avoid_system_fonts = true
```

| Key | Default | Meaning |
| --- | --- | --- |
| `font_root` | `""` | Font directory to index; empty uses the executable directory |
| `auto_index_on_startup` | `true` | Check for index updates when the GUI starts |
| `auto_load_startup_subtitles` | `true` | Auto-load subtitle inputs passed on the command line |
| `avoid_system_fonts` | `true` | Skip local fonts whose aliases already exist in Windows font directories |

## Library layout

- `archive`: safe extraction for ZIP, 7z, and RAR inputs
- `discover`: directory/archive input preparation and font/subtitle discovery
- `font`: font name-table analysis, system font alias scanning, and redb indexing
- `font_loader`: Windows GDI font registration/enumeration wrappers and session lifecycle management
- `service`: cross-module indexing and subtitle font resolution/loading workflows
- `subtitle`: ASS/SSA encoding detection, parsing, and font usage analysis
- `gui` (`gui` feature, enabled by default): Windows-only native GUI and background worker orchestration

## Development

Run these checks before submitting changes:

```powershell
cargo test
cargo clippy --all-targets
cargo fmt --check
```

## License

This project is licensed under the GNU General Public License v3.0 only. See [LICENSE](LICENSE).

## Acknowledgements

Inspired by [yzwduck/FontLoaderSub](https://github.com/yzwduck/FontLoaderSub).
