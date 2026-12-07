# Subtitle Checks & Diagnostic Rules

> For user-facing usage and configuration, see [README.md](../README.md). For module boundaries and implementation layout, see [architecture.md](architecture.md).

Both **SubFontLoader** and **SubFontChecker** run the same subtitle parsing, style-matching, compatibility, and glyph-coverage pipeline. Diagnostic findings appear under the **Warnings** filter in the GUI and in the plain-text report.

## Warning Categories Overview

| Status Label | Kind | Trigger | Controlled By |
| --- | --- | --- | --- |
| `Missing Chars` | `MissingGlyphs` | Selected font face lacks glyphs for characters used in dialogue | `check_missing_glyphs` (default `true`) |
| `No Char Map` | `NoCharacterInfo` | Selected font face has no usable Unicode `cmap` table | `check_missing_glyphs` (default `true`) |
| `Duplicate Font` | `DuplicateFont` | Multiple font files match the same requested font/style | Always enabled |
| `Style Fallback` | `FontCompatibility` | Requested weight/italic fell back to a non-exact face | Always enabled |
| `Undefined Style` | `UndefinedStyle` | Dialogue or `\r<style>` references a style missing from `[V4+ Styles]` / `[V4 Styles]` | Always enabled |
| `Font Suffix` | `FontSuffix` | Illegal `Regular` suffix or hardcoded `Bold`/`Italic` suffix on a family with real style faces | Always enabled |
| `Font Compat` | `FontCompatibility` | Known CJK, vertical (`@`), charset `Encoding`, or ineffective faux-bold compatibility issues | Always enabled |
| `ASS Syntax` | `AssSyntax` | Malformed section/format lines, invalid `Bold`/`Italic`/`Encoding`/`\fe`, or bare `@` in font names | Always enabled |
| `Tag Residue` | `TagResidue` | SRT/HTML tag residue (`<b>`, `<i>`, ` face=`) or non-ASCII characters inside `{...}` override blocks | Always enabled |
| `Font Subset` / `Embedded Fonts` | `SubsetOrEmbedded` | `; Font Subset:` comments in `[Script Info]` or an embedded `[Fonts]` section | Always enabled |
| `Missing Section` | `MissingSection` | Subtitle is missing one or more core ASS V4+ sections (`[Script Info]`, `[V4+ Styles]`, `[Events]`) | Always enabled |
| `Extra Section` | `ExtraSection` | Subtitle contains any section outside `[Script Info]`, `[V4+ Styles]`, and `[Events]` (e.g. `[Aegisub Project Garbage]`, `[Aegisub Extradata]`, `[V4 Styles]`, `[Fonts]`, `[Graphics]`) | Always enabled |
| `Input / Index` / `Font Read Error` / `Broadcast Warning` | `InputOrIndex` | Unreadable paths, archive extraction issues, glyph font read failures, or GDI broadcast warnings | Always enabled |

---

## 1. Dialogue Analysis & Filtering Rules

Subtitle font usage is determined by a lazy inline state machine over `[Events]` `Dialogue:` lines:

- **Zero-duration lines**: when `skip_zero_duration_lines` is enabled (default `true`), `Dialogue:` lines where `Start == End` are skipped before font usage and glyph collection.
- **Lazy usage confirmation**: a font/style combination is only marked as *required* when at least one non-empty text segment is actually rendered under that state. Fonts declared in `[V4+ Styles]` / `[V4 Styles]` that never render visible text are reported separately as **Unused** (`SubFontLoader`) or **Unused Styles** (`SubFontChecker`).
- **Vector drawing mode (`\p`)**: text inside `\p1` (or any `\p<n>` with `n > 0`) is treated as vector drawing commands and excluded from font usage and glyph checks until `\p0` (or `\p`).
- **Tracked inline override tags**:
  - `\fn<name>`: switches the active font; empty `\fn` or `\fn0` resets font name and vertical (`@`) state back to the dialogue's base style.
  - `\r` / `\r<style>`: resets all font state to the dialogue's base style or switches to `<style>` (clearing pending `\t(...)` transforms). VSFilterMod `\rnd*` tags are recognized and not mistaken for `\r`.
  - `\b0`, `\b1`, `\b<2..=1000>`: updates weight request (empty `\b` resets to base style weight).
  - `\i0`, `\i1`: updates italic request (empty `\i` resets to base style italic).
  - `\fe<charset>`: updates active encoding charset for compatibility checks (empty `\fe` or `\fe0` resets to base style encoding).
  - `\q<0..=3>`: overrides script `WrapStyle` for text escape handling.
  - `\t(...)`: evaluates font/style overrides inside transform blocks and records them when rendered text follows.
- **ASS text escapes**: `\N` is stripped; `\n` becomes a space unless `WrapStyle = 2` (`\q2`); `\h` becomes non-breaking space (`U+00A0`). All whitespace characters are ignored during glyph checks.
- **Style name lookup**: leading `*` prefixes are stripped when matching style names. If a referenced style is undefined, the analyzer falls back to `Default` (if present) and emits an `Undefined Style` warning summarizing the affected lines.

---

## 2. ASS Syntax, Tag Residue & Embedded/Subset Checks

### `ASS Syntax`

- `Style:` or `Dialogue:` line appearing before its section's `Format:` line.
- Malformed `Style:` or `Dialogue:` line with fewer fields than declared in `Format:`.
- Empty style `Name` (after stripping leading `*`).
- Empty `Fontname`, bare `@`, or `@` followed only by whitespace in `Style:` or inline `\fn`.
- Invalid `Bold` value in `Style:` (valid: `0`, `-1`, `1`, or `2..=1000`).
- Invalid `Italic` value in `Style:` (valid: `0`, `-1`, or `1`).
- Invalid or non-numeric `Encoding` in `Style:` or `\fe` in dialogue. Valid ASS/Windows GDI charset values are the 19 standard codes:
  `0, 1, 2, 77, 128, 129, 130, 134, 136, 161, 162, 163, 177, 178, 186, 204, 222, 238, 255`.
- Empty `fontname:` or `filename:` entry inside `[Fonts]` or `[Graphics]`.

### `Tag Residue`

- **SRT/HTML tags**: dialogue text containing `<b>`, `<i>`, or ` face=` (case-insensitive).
- **Non-ASCII / full-width override characters**: `{...}` blocks containing a backslash (`\`) that still have non-ASCII characters after stripping `\fn` and `\r` arguments. Pure comment blocks `{comment}` without `\` are allowed.

### `Font Subset` & `Embedded Fonts`

- **`Font Subset`**: `; Font Subset:` mapping comments in `[Script Info]`, indicating the script was previously subsetted.
- **`Embedded Fonts`**: presence of a `[Fonts]` section (listing embedded font/file names when present), warning that external library lookup may not match embedded font names.

### `Missing Section` & `Extra Section`

Both `SubFontLoader` and `SubFontChecker` enforce a strict ASS V4+ section structure policy (while still parsing `[V4 Styles]` font definitions when legacy SSA scripts are loaded):

- **`Missing Section`**: flags when a subtitle file omits any of the three core ASS V4+ sections: `[Script Info]`, `[V4+ Styles]`, or `[Events]` (case-insensitive).
- **`Extra Section`**: flags any `[...]` section header outside the three core ASS V4+ sections (case-insensitive), such as `[Aegisub Project Garbage]`, `[Aegisub Extradata]`, `[V4 Styles]`, `[Fonts]`, or `[Graphics]`.

---

## 3. Font Suffix Anti-Patterns (`Font Suffix`)

Checked on every used font name and deduplicated globally across subtitle files:

1. **Illegal explicit `Regular` suffix**: flags known CJK families that include an explicit ` Regular` suffix (such as `Noto Sans CJK {JP,KR,SC,TC} Regular`, `Noto Sans {JP,KR,SC,TC} Regular`, `Noto Sans Mono CJK * Regular`, `Source Han Sans * Regular`, `思源黑体/思源黑體/源ノ角ゴシック/본고딕 * Regular`), because GDI does not expose `... Regular` as a valid family name. Suggests dropping ` Regular`.
2. **Hardcoded `Bold Italic`, `Bold`, or `Italic` suffix**: flags font names ending in ` Bold Italic`, ` Bold`, or ` Italic` when the base family has a real matching style face. Checked against both:
   - a built-in list of common multi-style families (e.g., Source Han / 思源 / 源ノ / 본고딕, Noto Sans/Serif CJK, Source Sans/Serif/Code Pro, Microsoft JhengHei, 微软雅黑, 等线, 游ゴシック, メイリオ, LXGW WenKai / 霞鹜文楷, etc.), and
   - dynamically against the active font collection (local `redb` index + Windows system fonts in `SubFontLoader`, or supplied font files in `SubFontChecker`).
   Suggests using the base family name with `\b1\i1`, `\b1`, or `\i1`.

---

## 4. CJK, Vertical (`@`), & Encoding Compatibility Rules (`Font Compat`)

All compatibility rules are decoupled from the host Windows OS locale and deduplicated per `(font, warning)` across subtitle files:

| Font Family / Prefix | Condition | Warning |
| --- | --- | --- |
| Japanese foundries (`A-OTF`, `FOT-`, `G-OTF`, `平成`, `ヒラギノ`, `小塚`) | Vertical (`@`) layout with non-ASCII font name | Vertical glyph rotation may fail in GDI |
| DynaFont (`華康`, `华康`, `DF*`) | Inline `\fn` uses proportional `(P)` variant | Proportional `(P)` variant may cause spacing issues |
| DynaFont (`華康`, `华康`, `DF*`) | Simplified DynaFont (`华康`, `简`, `-GB`, `DGB*`, `DSC*`) with `Encoding=136` (Big5), or Traditional DynaFont (`華康`, `DFT_*`, `DFFN_*`) with `Encoding=134` (GB2312) | Simplified/Traditional font and charset mismatch |
| `Noto *` | Any usage | `Noto` families may exhibit GDI naming or vertical metric issues in ASS renderers; `Source Han` is recommended |
| Source Han (`Source Han *`, `思源*`, `源ノ*`) | Simplified (`思源黑体`/`思源宋体`/`思源等宽`/`SC`/`CN`) with `Encoding=136`, or Traditional (`思源黑體`/`思源宋體`/`思源等寬`/`香港`/`TC`/`TW`/`HK`/`HC`) with `Encoding=134` | Simplified/Traditional font and charset mismatch |
| Source Han (`Source Han *`, `源ノ*`) | Vertical (`@`) layout on `源ノ*` or regional `Source Han ... {SC,TC,HC,CN,TW,HK}` | Vertical glyph substitution may fail in GDI |
| Hanyi (`HY*`) | Vertical (`@`) layout | May exhibit broken vertical metrics |
| Simplified Windows built-in (`仿宋`/`FangSong`, `黑体`/`SimHei`, `楷体`/`KaiTi`) | `Encoding=136` (Big5) | Simplified built-in font used with Traditional Big5 encoding |
| `Hiragino Sans TC` / `Hiragino Sans GB` | Vertical (`@`) layout | Vertical layout may fail in GDI |
| `冬青` | Vertical (`@`) layout; or Simplified (`体`/`GB`) with `Encoding=136`; or Traditional (`體`/`TC`) with `Encoding=134` | Vertical GDI issue or Simplified/Traditional charset mismatch |
| Founder (`方正*`, `FZ*`) | `Encoding` is neither `1` (Default) nor `134` (GB2312) | Unexpected encoding for Founder font |

---

## 5. Style Matching, Fallbacks & Duplicate Arbitration

When resolving each requested `(font_name, weight, is_italic)` specification:

- **Direct binding**: if a non-family alias (Full Name or PostScript Name) uniquely identifies a single face style within a multi-face family, it binds directly to that face as an exact match regardless of OS/2 weight/italic flags.
- **Weight selection**:
  - `Regular`: prefers a non-bold face (or `weight_class < 550` if no true bold face exists).
  - `Bold` (`\b1`): prefers a true bold face (or `weight_class >= 550`). If the family only has a single face with `weight_class >= 550` and `!is_bold`, GDI cannot synthesize faux bold—this emits a **`Font Compat`** warning.
  - Numeric (`\b<2..=1000>`): requires an exact `weight_class` match.
- **Italic selection**:
  - `Italic` (`\i1`): matches a true italic face; falls back to faux italic if the family has a single style, has no italic face at all, or is a CJK/large-glyph face (`num_glyphs >= 6000` or has a CJK name).
  - Non-italic (`\i0`): requires `!is_italic`.
- **Closest fallback (`Style Fallback`)**: if no face passes strict matching (for example `\b550` when only 400 and 700 exist, or `\i0` when only an Italic face exists), the closest face by `(italic_mismatch, |weight_class - target_weight|, !is_gdi_family_match, |width_class - 5|)` is selected and a **`Style Fallback`** warning is emitted (for both local/collation fonts and Windows system fonts). GDI family-ID (`name_id = 1`) and OS/2 `width_class` tie-breaking also prevent condensed subfamilies (such as `Arial Narrow`) from overriding or merging with normal-width faces (`Arial`).
- **System vs. local priority (`SubFontLoader`)**: when `avoid_system_fonts` is enabled, a Windows system font is skipped/used unless the local font library provides a strictly higher style-match quality (e.g., Windows only has Regular while the local library has a real Bold face).
- **Duplicate arbitration (`Duplicate Font`)**: when multiple font files satisfy the same winning style, the face with the higher OpenType `head.fontRevision` (and then newer file modification time) is selected, and a **`Duplicate Font`** warning is emitted.

---

## 6. Glyph Coverage Checks (`Missing Chars`, `No Char Map`)

Enabled by default via `check_missing_glyphs = true`:

- Every non-whitespace character collected from dialogue under a `(font_name, weight, is_italic)` spec is checked against the selected font face's Unicode `cmap` table (`ttf-parser`), using a bounded 128 MiB FIFO font-byte cache.
- If the face has no usable Unicode `cmap` subtable, a **`No Char Map`** warning is emitted once per font; if reading or parsing the font file fails during glyph verification, a **`Font Read Error`** warning is emitted.
- Missing characters are aggregated per font across all specs and reported as a **`Missing Chars`** warning showing the missing count, character list, and up to 3 subtitle files (with up to 5 line numbers per file).
