# SubFontLoader

SubFontLoader is a Windows-only native GUI project written in Rust for managing and verifying fonts required by ASS/SSA subtitles. The repository builds two applications:

- **SubFontLoader**: parses subtitle files (including archives) to determine required fonts, indexes local font libraries in an embedded `redb` database, and temporarily registers only the needed font files with Windows GDI so players, muxers, and renderers can use them without permanently installing them.
- **SubFontChecker** (`collation` feature): checks whether a supplied set of font files covers the fonts, styles, and glyphs required by a set of subtitles—completely in memory, without using the persistent index, system fonts, or Windows GDI.

## Contents

- [Features](#features)
- [Requirements](#requirements)
- [Build & run](#build--run)
- [Usage](#usage)
- [Configuration](#configuration)
- [Architecture & module structure](#architecture--module-structure)
- [Acknowledgements](#acknowledgements)

## Features

- **Font & subtitle discovery**: scans `.ttf`, `.otf`, `.ttc`, and `.otc` font files alongside `.ass` and `.ssa` subtitle files.
- **Safe archive extraction**: unpacks `.zip`, `.7z`, and `.rar` archives into temporary directories with path-traversal protection and extraction budgets (20,000 entries, 512 MiB per entry, 4 GiB total).
- **ASS/SSA analysis & encoding detection**: parses `[V4+ Styles]` / `[V4 Styles]` and inline override tags (`\fn`, `\r`, `\t(...)`), handles UTF-8/UTF-16 (with or without BOM), ASS `Encoding` charset hints (`Shift-JIS`, `Big5`, `EUC-KR`, `GB18030`), and CJK fallbacks.
- **Style-aware matching & `redb` indexing**: extracts family, typographic family, full, and PostScript name aliases, normalizes names (NFKC, whitespace collapse, case folding, leading `@` stripping), matches bold/weight/italic requests with fallback reporting, and supports fast incremental index updates.
- **Glyph coverage & subtitle diagnostics**: checks on-demand `cmap` glyph coverage for dialogue text, optionally skips zero-duration lines, and reports duplicate font matches, style fallbacks, hardcoded style-suffix anti-patterns, and charset/compatibility warnings (see [docs/diagnostics.md](docs/diagnostics.md)).
- **Temporary Windows registration (`SubFontLoader`)**: registers fonts via Windows GDI (`AddFontResourceW` / `RemoveFontResourceW`), broadcasts `WM_FONTCHANGE`, supports direct font and flat `*[Fonts]` archive loading, and automatically unloads active fonts on exit.
- **Standalone usage check (`SubFontChecker`)**: validates subtitles against supplied font files or archives in memory, separating used font files, unused font files, missing fonts, unused styles, and diagnostic warnings.
- **Native Windows GUI**: live progress reporting, system-font skipping, filterable color-coded results table, double-click row copy, raw text report view, and in-window options.

## Requirements

- **OS**: Windows only (`x86_64-pc-windows-msvc` or `aarch64-pc-windows-msvc`)
- **Toolchain**: Rust 1.93+ with Cargo

## Build & run

Clone the repository and build either application (use `--profile production` for size-optimized LTO builds matching CI releases):

```powershell
git clone https://github.com/lapluis/SubFontLoader.git
cd SubFontLoader

# Build SubFontLoader
cargo build --profile production --target x86_64-pc-windows-msvc --bin SubFontLoader

# Build SubFontChecker (requires the `collation` feature)
cargo build --profile production --target x86_64-pc-windows-msvc --features collation --bin SubFontChecker
```

Compiled executables are written to `target\x86_64-pc-windows-msvc\production\SubFontLoader.exe` and `SubFontChecker.exe` (or `aarch64-pc-windows-msvc` on Windows ARM64).

Run directly during development:

```powershell
# SubFontLoader (default binary)
cargo run
cargo run -- .\subs

# SubFontChecker
cargo run --features collation --bin SubFontChecker
cargo run --features collation --bin SubFontChecker -- .\subs .\fonts
```

## Usage

### SubFontLoader

`SubFontLoader.exe` stores `SubFontLoader.toml` and `font_index.redb` next to the executable.

- **Startup & incremental indexing**: performs a fast read-only inspection of `font_index.redb` on launch without scanning the font folder automatically. Click **Update Index** to build or incrementally refresh the index (skipping writes when nothing changed), or **Change Folder...** to switch the indexed font library.
- **Subtitle resolution**: accepts `.ass`, `.ssa`, folders, and `.zip`/`.7z`/`.rar` archives via CLI arguments, drag-and-drop, **Load Files / Archive...**, or **Load Folder...**.
- **Direct font loading**: dropping only font files (`.ttf`/`.otf`/`.ttc`/`.otc`) or a single flat `*[Fonts].{zip,7z,rar}` archive (fonts directly at the archive root, no subdirectories or non-font files) validates and loads those fonts directly without needing a ready index.
- **Interactive results**: color-coded table with category filters (`All`, `Loaded`, `Missing`, `Warnings`, `Failed`, `System`, `Unused`), double-click row copy, **Copy Report**, and **Raw Text View** / **Table View** toggle.
- **Safe session management**: after loading, **Load Files / Archive...** becomes **Unload Fonts** and blocks new loads until unloaded; fonts that fail to unload remain tracked so pressing **Unload Fonts** again retries them.

### SubFontChecker

`SubFontChecker.exe` checks whether a supplied set of fonts satisfies a set of subtitles without reading `font_index.redb`, checking system-installed fonts, or registering fonts with Windows GDI.

- **Inputs**: pass subtitles and font files, folders, or `.zip`/`.7z`/`.rar` archives via CLI arguments, drag-and-drop, **Check Files / Archive...**, or **Check Folder...** (a single archive may contain both subtitles and fonts).
- **Options & filters**: supports **Check missing glyphs** and **Skip zero-duration lines** (both enabled by default), with result filters for `All`, `Used`, `Unused Files`, `Missing`, `Warnings`, `Failed`, and `Unused Styles`.

## Configuration

`SubFontLoader.toml` (created automatically next to `SubFontLoader.exe` on first launch):

```toml
font_root = ""
avoid_system_fonts = true
check_missing_glyphs = true
skip_zero_duration_lines = true
```

| Key | Default | Meaning |
| --- | --- | --- |
| `font_root` | `""` | Font directory to index; empty uses the executable directory, and relative paths resolve against the executable directory |
| `avoid_system_fonts` | `true` | Skip local fonts whose aliases already exist in Windows font directories |
| `check_missing_glyphs` | `true` | Check selected font faces for missing glyphs used in subtitle dialogue |
| `skip_zero_duration_lines` | `true` | Ignore zero-duration dialogue events when collecting font usage and glyphs |

## Architecture & module structure

For the full layered dependency graph, enforced dependency matrix, drag-and-drop and checker flows, directory layout, and design decisions, see [docs/architecture.md](docs/architecture.md).

The crate is organized into four unidirectional layers so core logic stays independent of the UI:

1. **Core (`model`, `archive`)**: shared font-request value types, name normalization, and safe `.zip`/`.7z`/`.rar` extraction with size budgets.
2. **Domain & Infrastructure (`scanner`, `font`, `subtitle`, `index`, `font_loader`)**: file/archive and Windows system-font discovery, OpenType name/style/glyph analysis, ASS/SSA decoding and diagnostics, encapsulated `redb` indexing, and Win32 GDI font registration.
3. **Application Service (`service`, including `service::collation`)**: cross-module workflows for index management, subtitle-to-font resolution, diagnostics, direct font loading, and in-memory font collation.
4. **Presentation (`main.rs`, `bin/sub_font_checker.rs`, `gui`, `gui::collation`)**: native Windows GUIs built with `winsafe`, interacting exclusively with `service`.

## Acknowledgements

- [yzwduck/FontLoaderSub](https://github.com/yzwduck/FontLoaderSub)
- [AmusementClub/AssFontSubset](https://github.com/AmusementClub/AssFontSubset)
- [ListAssFonts](https://bbs.acgrip.com/thread-1894-1-1.html)
