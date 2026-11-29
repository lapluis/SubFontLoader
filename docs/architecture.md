# Architecture & Module Structure

This document describes the layered architecture, module boundaries, and core runtime workflows of **SubFontLoader**.

## Layered Dependency Graph

The crate follows a four-layer, unidirectional dependency structure so domain logic stays decoupled from the Windows GUI layer:

```mermaid
flowchart TD
    subgraph Presentation["Presentation Layer"]
        BIN_GUI["main.rs (SubFontLoader.exe)"]
        GUI["gui\napp · layout · dialogs · state · view_model · worker · config · commands"]
    end

    subgraph Application["Application Service Layer"]
        SVC["service\nindex startup/update · subtitle resolve & load · direct font/archive load"]
    end

    subgraph Domain["Domain Layer"]
        FONT["font\nnames · system · index (schema/store/query/export)"]
        SUB["subtitle\nencoding · ass · fonts"]
        LOADER["font_loader\nwindows (Win32 GDI) · session (FontSession)"]
    end

    subgraph Foundation["Foundation Layer"]
        DISC["discover\ninput preparation · font/subtitle scanning · drop classification & [Fonts] validation"]
        ARCH["archive\nsafe ZIP / 7z / RAR extraction with budgets"]
    end

    BIN_GUI --> GUI
    GUI --> SVC
    GUI --> LOADER
    GUI --> DISC

    SVC --> FONT
    SVC --> SUB
    SVC --> LOADER
    SVC --> DISC

    FONT --> DISC
    LOADER --> ARCH
    DISC --> ARCH
```

## GUI Drag-and-Drop Loading Flow

When files are dropped onto `SubFontLoader.exe` (or selected via the Load buttons), inputs are classified in `discover::classify_dropped_inputs` and routed through `service`:

```mermaid
flowchart LR
    DROP["Dropped / Selected Inputs"] --> CLASSIFY["discover::classify_dropped_inputs"]

    CLASSIFY -->|"All .ttf/.otf/.ttc/.otc"| DIRECT_FILES["service::load_direct_font_files\n(no index required)"]
    CLASSIFY -->|"Single *[Fonts].zip/.7z/.rar"| DIRECT_ARC["discover::prepare_direct_font_archive\n(verify flat root, fonts only)"]
    CLASSIFY -->|"Subtitles / Folders / Other Archives"| SUB_FLOW["service::resolve_and_load_subtitles\n(requires ready FontIndex)"]

    DIRECT_ARC --> DIRECT_FILES
    DIRECT_FILES --> SESSION["font_loader::FontSession\n(registers GDI fonts & owns temp extractions)"]
    SUB_FLOW --> SESSION
```

## Directory Layout

```text
src/
├── lib.rs                  # Public crate facade
├── main.rs                 # Native Windows GUI launcher (`SubFontLoader.exe`)
├── archive.rs              # Safe ZIP/7z/RAR extraction with path-traversal checks and size budgets
├── discover.rs             # Directory/archive input prep, font/subtitle discovery, drop classification
├── service/
│   ├── mod.rs              # Cross-module indexing, subtitle resolution, and direct font loading workflows
│   └── diagnostics.rs      # Subtitle diagnostic aggregation and on-demand glyph coverage checks
├── font/
│   ├── mod.rs              # Font analysis facade and shared OpenType helpers
│   ├── names.rs            # ttf-parser name/head/OS2/maxp decoding and alias synthesis
│   ├── style_match.rs      # Bold/weight/italic style matching and direct-binding rules
│   ├── glyphs.rs           # On-demand cmap UTF-32 glyph coverage checker
│   ├── system.rs           # Windows system font directory & registry scanning cache
│   └── index/
│       ├── mod.rs          # FontIndex facade and public index types
│       ├── schema.rs       # Internal redb table definitions, records, and bincode codecs
│       ├── store.rs        # Index open/parallel rebuild/incremental update, cancellation, and inspection logic
│       └── query.rs        # Name normalization, query session caching, style-aware lookup, and duplicate arbitration
├── subtitle/
│   ├── mod.rs              # Subtitle analysis facade
│   ├── encoding.rs         # BOM, ASS charset hint, and CJK fallback decoding
│   ├── diagnostics.rs      # Structured subtitle warning types and ASS charset validation
│   ├── compat.rs           # Suffix anti-patterns and locale-decoupled CJK compatibility rules
│   ├── ass.rs              # ASS/SSA section, style, embedded section, and dialogue parser
│   └── fonts.rs            # Lazy inline state machine, character collection, and style checks
├── font_loader/
│   ├── mod.rs              # Font registration facade (re-exported as `session` in lib.rs for compatibility)
│   ├── windows.rs          # Win32 GDI wrappers (Add/RemoveFontResourceW, WM_FONTCHANGE)
│   └── session.rs          # FontSession load/unload lifecycle, retry retention, and temp archive ownership
└── gui/                    # Native Windows GUI
    ├── mod.rs              # GUI entrypoint exports (run, show_startup_error)
    ├── app/
    │   ├── mod.rs          # MainWindow setup, worker orchestration, and event application
    │   ├── events.rs       # Control event wiring and user action handlers
    │   └── render.rs       # Layout fitting, result list syncing, and status/progress rendering
    ├── layout.rs           # Control builders, DPI sizing, and list row styling
    ├── dialogs.rs          # Win32 file/folder pickers, clipboard, and message box helpers
    ├── commands.rs         # UI labels and file name constants
    ├── config.rs           # TOML config persistence
    ├── state.rs            # AppState, IndexStatus, and LoadStatus state machine
    ├── view_model.rs       # SubtitleLoadView, ResultRow filtering, and text report rendering
    └── worker.rs           # Background task/event adapter delegating to `service`
```

## Module Responsibilities

| Layer | Module | Responsibility |
| --- | --- | --- |
| **Foundation** | `archive` | Safe `.zip`/`.7z`/`.rar` extraction with path-traversal validation, entry/size budgets, and RAII `ArchiveExtraction` temp directories. |
| **Foundation** | `discover` | Unified directory/archive input preparation, recursive/top-level font & subtitle scanning with structured warnings, drop classification, flat `[Fonts]` archive validation, and `paths_equal`. |
| **Domain** | `font::names` | OpenType/TrueType face parsing and name-table alias extraction via `ttf-parser`. |
| **Domain** | `font::system` | Windows system font directory scanning (`WINDIR\Fonts`, `LOCALAPPDATA\Microsoft\Windows\Fonts`) and cached normalized alias set. |
| **Domain** | `font::index` | Encapsulated `redb` database with internal schema/codecs, incremental updates, and normalized reverse lookup. |
| **Domain** | `subtitle` | Subtitle encoding detection, ASS/SSA section parsing, and style/override-tag (`\fn`, `\r`, `\t(...)`) font usage analysis. |
| **Domain** | `font_loader` | Win32 GDI registration, `WM_FONTCHANGE` broadcast, and `FontSession` lifecycle with `Drop` cleanup. |
| **Application** | `service` | Application workflows: startup index check, incremental/full index updates, subtitle font resolution & loading, and direct font/archive loading. |
| **Presentation** | `main.rs` / `gui` | Native WinSafe GUI and executable launcher (`SubFontLoader.exe`). |

## Key Design Decisions

- **Encapsulated storage**: `redb` table definitions and `bincode` codecs are private to `font::index`.
- **Safe temporary archive lifetimes**: When loading fonts from a flat `*[Fonts].{ext}` archive, `FontSession` takes ownership of the `ArchiveExtraction` handle so extracted files stay on disk while registered with Windows GDI and are automatically removed after unloading.
- **Structured warnings over `stderr` printing**: Core library functions (`discover`, `font::index`) return structured warnings instead of writing to `stderr`, avoiding lost output under `windows_subsystem = "windows"`.
