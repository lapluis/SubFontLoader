# Architecture & Module Structure

> For user-facing features, usage, configuration, and build instructions, see [README.md](../README.md). For subtitle checking and diagnostic rules, see [diagnostics.md](diagnostics.md).

The crate provides two native Windows applications. **SubFontLoader** resolves and temporarily registers fonts for playback. **SubFontChecker** checks whether the font files supplied with a set of subtitles cover their font requirements.

`cargo run` starts SubFontLoader. Use `cargo run --features collation --bin SubFontChecker` to start the checker. The `collation` feature enables the checker binary and its GUI module. The library exposes the collation service in default builds as well.

## Layered Dependency Graph

The crate is structured into orthogonal foundation/domain modules coordinated by `service`, with `gui` interacting exclusively with `service`:

```mermaid
flowchart TD
    subgraph Presentation["Presentation Layer"]
        BIN_GUI["main.rs (SubFontLoader.exe)"]
        BIN_CHECK["bin/sub_font_checker.rs (SubFontChecker.exe)"]
        CHECK_GUI["gui::collation"]
        GUI["gui\napp · dispatch · layout · dialogs · state · view_model · worker · config · commands"]
    end

    subgraph Application["Application Service Layer"]
        CHECK_SVC["service::collate_subtitles_and_fonts_with_progress"]
        SVC["service\nManagedFontSession · startup/update/switch index · subtitle resolve & load · diagnostics · direct font/archive load"]
    end

    subgraph Domain["Orthogonal Domain & Infrastructure Modules"]
        IDX["index\nschema (v8) · store (redb/parallel/cancel) · query · system (in-memory cache)"]
        FONT["font\nnames · style_match · glyphs"]
        SUB["subtitle\nencoding · ass · fonts · compat · diagnostics"]
        SCAN["scanner\nfiles (walkdir/drop/archive prep) · system_fonts (Windows dirs & registry)"]
        LOADER["font_loader\nwindows (Win32 GDI) · session (FontSession)"]
    end

    subgraph Core["Zero-Dependency Core"]
        MODEL["model\nWeightRequest · FontSpecRequest · normalize_font_name"]
        ARCH["archive\nsafe ZIP / 7z / RAR extraction with budgets"]
    end

    BIN_GUI --> GUI
    GUI --> SVC
    BIN_CHECK --> CHECK_GUI
    CHECK_GUI --> CHECK_SVC
    CHECK_SVC --> SCAN
    CHECK_SVC --> SUB
    CHECK_SVC --> FONT
    CHECK_SVC --> MODEL

    SVC --> IDX
    SVC --> FONT
    SVC --> SUB
    SVC --> SCAN
    SVC --> LOADER
    SVC --> MODEL
    SVC --> ARCH

    IDX --> FONT
    IDX --> MODEL
    FONT --> MODEL
    SUB --> MODEL
    SCAN --> ARCH
```

## Module Dependency Matrix

The following internal dependency boundaries are enforced by automated tests in `src/lib.rs`:

| Module | Allowed Internal Dependencies (`crate::*`) |
| --- | --- |
| `model` | *(none)* |
| `archive` | *(none)* |
| `font_loader` | *(none)* |
| `scanner` | `archive` |
| `font` | `model` |
| `subtitle` | `model` |
| `index` | `model`, `font` |
| `service` | `model`, `archive`, `scanner`, `font`, `subtitle`, `index`, `font_loader` |
| `gui` | `service` |

## SubFontLoader Drag-and-Drop Loading Flow

When files are dropped onto `SubFontLoader.exe` (or selected via the Load buttons), `gui` delegates classification and execution strictly through `service`:

```mermaid
flowchart LR
    DROP["Dropped / Selected Inputs"] --> CLASSIFY["service::classify_dropped_inputs"]

    CLASSIFY -->|"All .ttf/.otf/.ttc/.otc"| DIRECT_FILES["service::load_direct_font_files\n(no index required)"]
    CLASSIFY -->|"Single *[Fonts].zip/.7z/.rar"| DIRECT_ARC["service::load_direct_font_archive\n(verify flat root, fonts only)"]
    CLASSIFY -->|"Subtitles / Folders / Other Archives"| SUB_FLOW["service::resolve_and_load_subtitles_with_options\n(requires ready FontIndex)"]

    DIRECT_ARC --> DIRECT_FILES
    DIRECT_FILES --> SESSION["service::ManagedFontSession\n(FontSession dropped before Vec<ArchiveExtraction>)"]
    SUB_FLOW --> SESSION
```

## SubFontChecker Font Usage Check

The checker resolves each subtitle font request against the files supplied for that check. A missing font in the report means the supplied files did not satisfy the requested name. The check runs independently of the loader's persistent `redb` index, the system font library, and Windows GDI registration.

1. **Collect inputs.** Startup arguments, drag-and-drop, and the file and folder pickers feed the same GUI worker. It calls `service::collate_subtitles_and_fonts_with_progress`. The scanner collects ASS/SSA subtitles and TTF/OTF/TTC/OTC fonts recursively from directories and from explicitly supplied ZIP, 7z, or RAR archives. A single archive may contain both subtitles and fonts. Temporary extractions stay alive for the duration of the check.
2. **Resolve requested faces.** The subtitle analyzer collects font names, weight and italic requests, and characters used in dialogue. `InMemoryFontCollection` parses the supplied font files and matches their faces using the shared style-selection rules. The service records duplicate matches and style fallbacks and can check glyph coverage on the selected faces. Glyph checking and skipping zero-duration lines are both enabled by default.
3. **Report the results.** `CollationOutcome` groups selected faces by font file, so a collection file counts as used when any of its faces is selected. The report lists unused supplied files separately from font names declared but unused in subtitle styles. It also carries missing names, file failures, and diagnostic warnings. The GUI worker converts the outcome into a `CollationView` for the filterable table and text report.

## Directory Layout

```text
src/
├── lib.rs                  # Public crate facade and architecture boundary tests
├── main.rs                 # Native Windows GUI launcher (`SubFontLoader.exe`)
├── bin/sub_font_checker.rs # SubFontChecker launcher (requires the collation feature)
├── model.rs                # Shared value types (WeightRequest, FontSpecRequest) and normalize_font_name
├── archive.rs              # Safe ZIP/7z/RAR extraction with path-traversal checks and size budgets
├── scanner/
│   ├── mod.rs              # File & system font discovery facade
│   ├── files.rs            # Directory/archive input prep, font/subtitle scanning, drop classification, paths_equal
│   └── system_fonts.rs     # Windows system font directory & registry font path enumeration
├── font/
│   ├── mod.rs              # Pure static font analysis facade
│   ├── names.rs            # ttf-parser name/head/OS2/maxp decoding (incl. legacy CJK encodings), alias synthesis, family/GDI ID helpers
│   ├── style_match.rs      # Unified style matching, width/GDI tie-breaking, fallback redirects, and direct-binding rules
│   └── glyphs.rs           # Bounded 128 MiB cmap UTF-32 glyph coverage checker
├── subtitle/
│   ├── mod.rs              # Pure subtitle analysis facade
│   ├── encoding.rs         # BOM, ASS charset hint, and CJK fallback decoding
│   ├── diagnostics.rs      # Structured subtitle warning types and ASS charset validation
│   ├── compat.rs           # Suffix anti-patterns and locale-decoupled CJK compatibility rules
│   ├── ass.rs              # ASS/SSA section, style, embedded section, and dialogue parser
│   └── fonts.rs            # Lazy inline state machine, character collection, and style checks
├── index/
│   ├── mod.rs              # Local redb index and in-memory system font library facade
│   ├── schema.rs           # Internal redb Schema v8 table definitions, records, and validated bincode codecs
│   ├── store.rs            # redb store, self-healing open/inspect, metadata pre-filtering incremental diff, compaction, cancellation, parallel parsing
│   ├── query.rs            # MultimapTable reverse lookup, IndexQuerySession caching, style-aware resolution, duplicate arbitration
│   └── system.rs           # Refreshable SystemFontLibrary in-memory cache built from caller-provided paths
├── font_loader/
│   ├── mod.rs              # Pure Win32 GDI font loader facade
│   ├── windows.rs          # Win32 GDI wrappers (Add/RemoveFontResourceW, WM_FONTCHANGE)
│   └── session.rs          # Pure FontSession registration list, reverse-order unload, and retry retention
├── service/
│   ├── mod.rs              # Application service facade, index/subtitle/direct-font workflows, and read-only type re-exports
│   ├── session.rs          # ManagedFontSession combining FontSession and Vec<ArchiveExtraction> with safe drop ordering
│   ├── collation.rs        # In-memory font matching and per-file usage reports for supplied inputs
│   └── diagnostics.rs      # Subtitle diagnostic aggregation and on-demand glyph coverage checks
└── gui/                    # Native Windows GUI (depends strictly on `crate::service`)
    ├── mod.rs              # Loader entry points and feature-gated checker GUI
    ├── collation/
    │   ├── mod.rs          # Checker window, input handlers, and background task orchestration
    │   ├── state.rs        # Check status, options, progress, and active filter
    │   ├── view_model.rs   # Filtered result rows and text report
    │   └── worker.rs       # Adapts service progress, outcomes, and errors for the window
    ├── app/
    │   ├── mod.rs          # MainWindow setup, worker orchestration, synchronized shutdown, and event application
    │   ├── events.rs       # Control event wiring, idle WM_FONTCHANGE cache invalidation, and user action handlers
    │   └── render.rs       # Layout fitting, result list syncing, and status/progress rendering
    ├── dispatch.rs         # Shared non-blocking PostMessageW UI callback queue for both windows
    ├── layout.rs           # Control builders, DPI sizing, and list row styling
    ├── dialogs.rs          # Unified Win32 file/folder pickers, clipboard, and message box helpers
    ├── commands.rs         # UI labels and file name constants
    ├── config.rs           # Atomic TOML config persistence and relative font_root resolution
    ├── state.rs            # AppState, IndexStatus, and LoadStatus state machine
    ├── view_model.rs       # SubtitleLoadView, ResultRow filtering, and text report rendering
    └── worker.rs           # Background task/event adapter delegating exclusively to `service`
```

## Module Responsibilities

| Layer | Module | Responsibility |
| --- | --- | --- |
| **Core** | `model` | Shared cross-domain value types (`WeightRequest`, `FontSpecRequest`) and NFKC/case-folding `normalize_font_name`. |
| **Core** | `archive` | Safe `.zip`/`.7z`/`.rar` extraction with path-traversal validation, entry/size budgets, and RAII `ArchiveExtraction` temp directories. |
| **Infrastructure** | `scanner` | Directory/archive input preparation, recursive/top-level font & subtitle scanning, drop classification, flat `[Fonts]` archive validation, `paths_equal`, and Windows system font directory/registry path discovery. |
| **Domain** | `font` | Pure static OpenType/TTC parsing (`names`), style-matching/fallback scoring (`style_match`), and on-demand `cmap` glyph coverage checks (`glyphs`). |
| **Domain** | `subtitle` | Pure subtitle encoding detection, ASS/SSA section parsing, inline override-tag (`\fn`, `\r`, `\t(...)`) font usage analysis, and compatibility/syntax diagnostics. |
| **Domain / Storage** | `index` | Encapsulated `redb` Schema v8 store with self-healing corruption recovery, incremental metadata pre-filtering, `std::thread::scope` parallel parsing, `AtomicBool` cancellation, `IndexQuerySession` read caching, and refreshable `SystemFontLibrary` in-memory matching. |
| **Infrastructure** | `font_loader` | Pure Win32 GDI registration (`AddFontResourceW`/`RemoveFontResourceW`), `WM_FONTCHANGE` broadcast, and `FontSession` reverse-order unload/retry tracking. |
| **Application** | `service` | Application orchestration and GUI facade: `ManagedFontSession`, startup index inspection/update, index rebuild & root switching (`switch_font_root_with_cancel`), subtitle resolution & joint diagnostics, and direct font/archive loading. |
| **Presentation** | `main.rs` / `gui` | Native WinSafe GUI and executable launcher (`SubFontLoader.exe`), strictly interacting only with `service`. |
| **Application** | `service::collation` | Matches subtitle requests against a per-check font collection and aggregates file usage and diagnostics. |
| **Presentation** | `bin/sub_font_checker.rs` / `gui::collation` | Runs the checker window and its worker, sharing dialogs, layout helpers, and result row types with the loader. |

## Key Design Decisions

- **Encapsulated storage & decoupled scanning**: `redb` table definitions and `bincode` codecs are private to `index`, and `index` never walks directories or reads the Windows registry directly—`service` feeds discovered paths from `scanner` into `index` while preserving `(file_size, modified_at, extension)` incremental pre-filtering.
- **Deterministic temporary archive lifetimes & synchronized UI shutdown**: `service::ManagedFontSession` stores `FontSession` before `Vec<ArchiveExtraction>`, guaranteeing Rust's field drop order unloads Windows GDI font registrations before removing temporary extraction directories. Both GUI windows dispatch worker callbacks asynchronously via `PostMessageW` (`gui::dispatch`) and cancel/join in-flight workers on exit before unloading GDI fonts and dropping temp folders.
- **Per-binary generated Windows manifests**: `build.rs` generates per-executable manifests (`SubFontLoader` / `SubFontChecker`) from Cargo package metadata with Common Controls v6, DPI awareness, and `longPathAware`.
- **Strict GUI boundary**: `gui` depends exclusively on `service` (which re-exports read-only status/progress value types without DTO bloat), enforced by `architecture_tests::module_dependency_matrix_is_strictly_enforced`.
- **Structured warnings over `stderr` printing**: Core library functions (`scanner`, `index`) return structured warnings instead of writing to `stderr`, avoiding lost output under `windows_subsystem = "windows"`.
