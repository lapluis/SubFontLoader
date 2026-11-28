# Sub Font Loader

Sub Font Loader is a Windows-only native GUI application written in Rust for managing fonts required by ASS/SSA subtitles. It parses subtitle files (including archives) to determine required font families, indexes local font libraries in an embedded `redb` database, and temporarily registers only the needed font files with Windows GDI so players, muxers, and renderers can use them without permanently installing them.

## Contents

- [Features](#features)
- [Requirements](#requirements)
- [Build & run](#build--run)
- [Usage](#usage)
- [Configuration](#configuration)
- [Architecture & module structure](#architecture--module-structure)
- [Development](#development)
- [License](#license)
- [Acknowledgements](#acknowledgements)

## Features

- **Font & subtitle discovery**: scans `.ttf`, `.otf`, `.ttc` font files and `.ass`, `.ssa` subtitle files.
- **Safe archive extraction**: unpacks `.zip`, `.7z`, and `.rar` subtitle or font archives into temporary directories with path-traversal protection and extraction budgets (20,000 entries, 512 MiB per entry, 4 GiB total).
- **ASS/SSA analysis**: parses `[V4+ Styles]` / `[V4 Styles]` and override tags (`\fn`, `\r`, `\t(...)`), distinguishing required fonts from declared-but-unused fonts and missing styles.
- **Encoding detection**: handles UTF-8/UTF-16 (with or without BOM), ASS `Encoding` charset hints (`Shift-JIS`, `Big5`, `EUC-KR`, `GB18030`), and CJK fallbacks.
- **Font metadata & `redb` indexing**: extracts family, typographic family, full, and PostScript name aliases, normalizes names (NFKC, whitespace collapse, case folding, leading `@` stripping), and supports fast incremental index updates.
- **Temporary Windows registration**: registers fonts via Windows GDI (`AddFontResourceW` / `RemoveFontResourceW`), broadcasts `WM_FONTCHANGE`, and automatically unloads active fonts on exit.
- **Direct font & `[Fonts]` archive loading**: drag and drop font files (`.ttf`/`.otf`/`.ttc`) or a flat `*[Fonts].{zip,7z,rar}` archive directly onto the window to validate and load them without requiring an index.
- **Native Windows GUI**: live indexing progress, system-font skipping, filterable color-coded results table, double-click row copy, raw text report view, and in-window settings.

## Requirements

- **OS**: Windows only
- **Toolchain**: Rust 1.88+ with Cargo (`x86_64-pc-windows-msvc`)

## Build & run

Build the release executable:

```powershell
git clone https://github.com/lapluis/sub_font_loader.git
cd sub_font_loader
cargo build --release --target x86_64-pc-windows-msvc
```

The compiled executable is written to `target\x86_64-pc-windows-msvc\release\sub_font_loader.exe`.

Run directly during development:

```powershell
cargo run
cargo run -- .\subs
```

## Usage

`sub_font_loader.exe` stores `sub_font_loader.toml` and `font_index.redb` next to the executable.

Key behaviors:

- **Startup indexing**: checks the index on launch and runs incremental updates when `auto_index_on_startup` is enabled (skipping writes when nothing changed).
- **Subtitle resolution**: supports `.ass`, `.ssa`, directories, and `.zip`/`.7z`/`.rar` subtitle archives via CLI arguments, drag-and-drop, **Load Files / Archive...**, or **Load Folder...**.
- **Direct font loading**: dropping only font files (`.ttf`/`.otf`/`.ttc`) or a single flat `*[Fonts].{zip,7z,rar}` archive (fonts directly at archive root, no subdirectories or non-font files) validates and loads those fonts directly without needing a ready index.
- **Interactive results**: color-coded table with category filters (`All`, `Loaded`, `Missing`, `Failed`, `System`, `Unused`), double-click row copy, **Copy Report**, and **Raw Text View** / **Table View** toggle.
- **System-font filtering**: when `avoid_system_fonts` is enabled, aliases already present in Windows font directories are skipped during subtitle resolution.
- **Safe session management**: after loading, **Load Files / Archive...** becomes **Unload Fonts** and blocks new loads until unloaded; fonts that fail to unload remain tracked so pressing **Unload Fonts** again retries them.

## Configuration

`sub_font_loader.toml`:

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

For the full layered dependency diagram, GUI drag-and-drop flow, and module breakdown, see [docs/architecture.md](docs/architecture.md).

The crate is organized into four unidirectional layers so core logic stays independent of the UI:

1. **Foundation (`archive`, `discover`)**: safe archive extraction, unified directory/archive input preparation, font/subtitle discovery, and drop classification.
2. **Domain (`font`, `subtitle`, `font_loader`)**: OpenType name-table analysis, system font scanning, encapsulated `redb` indexing, ASS/SSA decoding & parsing, and Windows GDI font registration/session management.
3. **Application Service (`service`)**: cross-module workflows (startup index checks, incremental/rebuild updates, subtitle-to-font resolution, and direct font/archive loading).
4. **Presentation (`main.rs`, `gui`)**: native Windows GUI built with `winsafe`.

## Development

Run the same checks enforced in CI before submitting changes:

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

## License

This project is licensed under the GNU General Public License v3.0 only. See [LICENSE](LICENSE).

## Acknowledgements

Inspired by [yzwduck/FontLoaderSub](https://github.com/yzwduck/FontLoaderSub).
