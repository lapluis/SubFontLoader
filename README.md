# Sub Font Loader

Sub Font Loader is a Windows-only Rust toolkit for managing fonts required by ASS/SSA subtitles. It parses subtitle files (including archives) to determine required font families, indexes local font libraries in an embedded `redb` database, and temporarily registers only the needed font files with Windows GDI so players, muxers, and renderers can use them without permanently installing them. It ships both CLI utilities and a native Windows GUI.

## Contents

- [Features](#features)
- [Requirements](#requirements)
- [Build](#build)
- [Quick start](#quick-start)
- [Binaries](#binaries)
- [Architecture & module structure](#architecture--module-structure)
- [Development](#development)
- [License](#license)
- [Acknowledgements](#acknowledgements)

## Features

- **Font & subtitle discovery**: scans `.ttf`, `.otf`, `.ttc` font files and `.ass`, `.ssa` subtitle files recursively or at the top level.
- **Safe archive extraction**: unpacks `.zip`, `.7z`, and `.rar` font or subtitle bundles into temporary directories with path-traversal protection and extraction budgets.
- **ASS/SSA analysis**: parses `[V4+ Styles]` / `[V4 Styles]` and override tags (`\fn`, `\r`, `\t(...)`), distinguishing required fonts from declared-but-unused fonts and missing styles.
- **Encoding detection**: handles UTF-8/UTF-16 (with or without BOM), ASS `Encoding` charset hints (`Shift-JIS`, `Big5`, `EUC-KR`, `GB18030`), and CJK fallbacks.
- **Font metadata & `redb` indexing**: extracts family, typographic family, full, and PostScript name aliases, normalizes names (NFKC, whitespace collapse, case folding, leading `@` stripping), and supports fast incremental index updates.
- **Temporary Windows registration**: registers fonts via Windows GDI (`AddFontResourceW` / `RemoveFontResourceW`), broadcasts `WM_FONTCHANGE`, and automatically unloads active fonts on exit.
- **Native Windows GUI**: provides live indexing progress, drag-and-drop for subtitle files/folders/archives, system-font skipping, filterable color-coded results table, raw text report view, and in-window settings.
- **Index export**: exports indexed names as CSV or dumps the raw `redb` tables (`meta.json`, `forward_index.csv`, `reverse_index.csv`).

## Requirements

- **OS**: Windows only
- **Toolchain**: Rust 1.88+ with Cargo (`x86_64-pc-windows-msvc`)

## Build

Build all binaries (CLI tools + native GUI):

```powershell
git clone https://github.com/lapluis/sub_font_loader.git
cd sub_font_loader
cargo build --release --target x86_64-pc-windows-msvc
```

Build CLI tools only (skips `winsafe` and `toml` GUI dependencies):

```powershell
cargo build --release --no-default-features --target x86_64-pc-windows-msvc
```

Compiled executables are placed under `target\x86_64-pc-windows-msvc\release\`.

## Quick start

1. Index your local font library:

   ```powershell
   cargo run --bin font_index -- scan D:\Fonts
   ```

2. Resolve which fonts a subtitle file, folder, or archive requires:

   ```powershell
   cargo run --bin font_index -- resolve-subtitles .\subs
   ```

3. Temporarily load a folder or release archive of fonts while previewing, muxing, or rendering:

   ```powershell
   cargo run --bin font_loader -- .\fonts
   ```

## Binaries

Run any binary with `cargo run --bin <name> -- [args]`. Release builds produce the same executables under `target\x86_64-pc-windows-msvc\release\`.

| Binary | Feature | Purpose |
| --- | --- | --- |
| `font_loader` | default / CLI | Temporarily load fonts from a directory or archive |
| `system_font_families` | default / CLI | List font families currently visible through Windows GDI |
| `subtitle_fonts` | default / CLI | Report fonts required by ASS/SSA files without loading them |
| `font_analysis` | default / CLI | Inspect font name-table aliases and optionally export them as CSV |
| `font_index` | default / CLI | Scan, query, resolve subtitles against, and export the `redb` font index |
| `font_index_export` | default / CLI | Dump the raw `redb` index tables as JSON/CSV |
| `sub_font_loader_gui` | `gui` (default) | Native Windows GUI for indexing, resolving, and loading fonts |

### `font_loader`

Temporarily load fonts from a directory or archive. Loaded fonts remain visible to other applications until you press Enter, press Ctrl+C, or the process exits.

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
- `--keep-extracted`: keep the temporary extraction directory for archive input and print its path

Archive extraction enforces safety limits of 20,000 entries, 512 MiB per entry, and 4 GiB total extracted size.

### `system_font_families`

List font families currently visible through Windows GDI. Useful for verifying that temporarily loaded fonts are visible to other programs.

```powershell
cargo run --bin system_font_families
cargo run --bin system_font_families -- "Noto Sans"
cargo run --bin system_font_families -- --include-vertical
```

By default, GDI vertical font aliases starting with `@` are omitted.

### `subtitle_fonts`

Analyze ASS/SSA subtitle files and print their font usage without loading any fonts.

```powershell
cargo run --bin subtitle_fonts -- <subtitle-file-or-directory>
```

Examples:

```powershell
cargo run --bin subtitle_fonts -- .\subs
cargo run --bin subtitle_fonts -- --no-recursive .\episode.ass
```

Reported sections:

- Required fonts (from used styles and inline tags)
- Declared style fonts
- Declared-but-unused style fonts
- Inline fonts from override tags
- Missing styles referenced by dialogue lines

Unreadable subtitle files are reported as warnings and skipped; the command fails only when no subtitle file can be analyzed.

### `font_analysis`

Inspect font files and print or export the aliases extracted from their OpenType name tables.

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

Build, query, and export a local `redb` font name index (defaults to `font_index.redb`).

```powershell
# Rebuild the index for a font directory
cargo run --bin font_index -- scan --db font_index.redb .\fonts

# Query a single font name
cargo run --bin font_index -- query --db font_index.redb "Noto Sans CJK SC"

# Resolve fonts required by subtitle files, directories, or archives (.zip/.7z/.rar)
cargo run --bin font_index -- resolve-subtitles --db font_index.redb .\subs

# Export indexed names as a flat CSV
cargo run --bin font_index -- export-csv --db font_index.redb names.csv
```

The index normalizes names via Unicode NFKC normalization, whitespace collapsing, case folding, and leading `@` removal. Reverse lookup maps normalized family, typographic family, full, and PostScript names to deduplicated font paths, while subfamily names are retained in the forward index.

`scan` performs a full rebuild. Incremental updates (used by the GUI startup check and **Update Index**) compare relative path, file size, and nanosecond modification time—skipping unchanged files, removing disappeared files, and re-analyzing only added or modified fonts.

### `font_index_export`

Dump the raw `redb` index tables beside the database as `meta.json`, `forward_index.csv`, and `reverse_index.csv`:

```powershell
cargo run --bin font_index_export -- font_index.redb
```

### `sub_font_loader_gui`

Launch the native Windows GUI:

```powershell
cargo run --bin sub_font_loader_gui
cargo run --bin sub_font_loader_gui -- .\subs
```

`sub_font_loader.toml` and `font_index.redb` are stored next to the executable.

Key behaviors:

- **Startup indexing**: checks the index on launch and runs incremental updates when `auto_index_on_startup` is enabled (skipping writes when nothing changed).
- **Flexible subtitle inputs**: supports `.ass`, `.ssa`, directories, and `.zip`/`.7z`/`.rar` subtitle archives via CLI arguments, drag-and-drop, **Load Files / Archive...**, or **Load Folder...**.
- **Interactive results**: color-coded table with category filters (`All`, `Loaded`, `Missing`, `Failed`, `System`, `Unused`), double-click row copy, **Copy Report**, and **Raw Text View** / **Table View** toggle.
- **System-font filtering**: when `avoid_system_fonts` is enabled, aliases already present in Windows font directories are skipped.
- **Safe session management**: after loading, **Load Files / Archive...** becomes **Unload Fonts** and blocks new loads until unloaded; fonts that fail to unload remain tracked so pressing **Unload Fonts** again retries them.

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
| `auto_index_on_startup` | `true` | Check for incremental index updates on GUI startup |
| `auto_load_startup_subtitles` | `true` | Automatically load subtitle inputs passed on startup |
| `avoid_system_fonts` | `true` | Skip local fonts whose aliases already exist in Windows font directories |

## Architecture & module structure

The crate is organized into four unidirectional layers so core logic stays independent of CLI and GUI concerns:

1. **Foundation (`archive`, `discover`)**: safe archive extraction, unified directory/archive input preparation, and font/subtitle file discovery.
2. **Domain (`font`, `subtitle`, `font_loader`)**: OpenType name-table analysis, system font scanning, encapsulated `redb` indexing, ASS/SSA decoding & parsing, and Windows GDI font registration/session management.
3. **Application Service (`service`)**: cross-module workflows shared across frontends (startup index checks, incremental/rebuild updates, subtitle-to-font resolution and loading).
4. **Presentation (`src/bin/*`, `gui`)**: thin CLI entrypoints and the `gui`-feature-gated native Windows frontend.

```text
src/
├── lib.rs                  # Public crate facade (gui gated by #[cfg(feature = "gui")])
├── archive.rs              # Safe ZIP/7z/RAR extraction with path and size budgets
├── discover.rs             # Unified directory/archive input preparation and font/subtitle discovery
├── service.rs              # Cross-module indexing and subtitle font resolution/loading workflows
├── font/
│   ├── mod.rs              # Font analysis facade and shared OpenType name ID constants
│   ├── names.rs            # ttf-parser name-table decoding and alias extraction
│   ├── system.rs           # Windows system font directory scanning and alias cache
│   └── index/
│       ├── mod.rs          # FontIndex facade and public index types
│       ├── schema.rs       # Internal redb table definitions, records, and bincode codecs
│       ├── store.rs        # Index open/rebuild/incremental update and inspection logic
│       ├── query.rs        # Name normalization, reverse lookup, style matching, and resolution
│       └── export.rs       # Flat name CSV and raw table (JSON/CSV) exporters
├── subtitle/
│   ├── mod.rs              # Subtitle analysis facade
│   ├── encoding.rs         # BOM, ASS charset hint, and CJK fallback decoding
│   ├── ass.rs              # ASS/SSA style and dialogue parser
│   └── fonts.rs            # Required, inline, unused font, and missing style analysis
├── font_loader/
│   ├── mod.rs              # Font registration facade
│   ├── windows.rs          # Win32 GDI wrappers (Add/RemoveFontResourceW, WM_FONTCHANGE, EnumFontFamiliesExW)
│   └── session.rs          # FontSession load/unload lifecycle with Drop cleanup
├── gui/                    # Native Windows GUI (enabled by default via `gui` feature)
│   ├── mod.rs              # GUI entrypoint exports (run, show_startup_error)
│   ├── app.rs              # MainWindow lifecycle, event wiring, and state transitions
│   ├── layout.rs           # Control builders, DPI sizing, and list row styling
│   ├── dialogs.rs          # Win32 file/folder pickers, clipboard, and message box helpers
│   ├── commands.rs         # UI labels and file name constants
│   ├── config.rs           # TOML config persistence
│   ├── state.rs            # AppState, IndexStatus, and LoadStatus state machine
│   ├── view_model.rs       # SubtitleLoadView, ResultRow filtering, and text report rendering
│   └── worker.rs           # Background task/event adapter delegating to `service`
└── bin/                    # Thin CLI binaries and `sub_font_loader_gui` launcher
```

### Cargo features

| Feature | Default | Description |
| --- | --- | --- |
| `gui` | Yes | Enables `src/gui`, `sub_font_loader_gui`, and the `winsafe` / `toml` dependencies |

## Development

Run the same checks enforced in CI before submitting changes:

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo clippy --no-default-features --all-targets -- -D warnings
cargo test --no-default-features --all-targets
```

## License

This project is licensed under the GNU General Public License v3.0 only. See [LICENSE](LICENSE).

## Acknowledgements

Inspired by [yzwduck/FontLoaderSub](https://github.com/yzwduck/FontLoaderSub).
