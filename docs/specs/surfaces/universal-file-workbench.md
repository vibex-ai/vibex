# Universal File Workbench Surface & Spatial NSH Shell Specification

- **Status**: Engineering Contract (Wave 0, Wave 1, Wave 2 Data + Archive incl. `.xz`/`.7z`, Wave 3 + 3.5 Route B Native Media, Hex Binary Inspector, Large Log Stream, and Bot Live Stage `Document` generalization implemented)
- **Supported Surfaces**:
  - **Desktop (`apps/desktop`)**: Project `CodeWorkbench` file tabs and Bot Space `Bot Live Stage` (`BotStageModality::Document`, zero IDE chrome).
  - **Mobile (`apps/mobile`, `crates/vibex-mobile-ui`)**: Shared pure-NSH surfaces running in `compact_mode` (`< 860 px`) with bottom-sheet drawers over Remote v2.
  - **Terminal (`apps/tui`)**: Bounded text / ASCII table / metadata projections only.
- **Related specs**:
  - [Universal File Workbench Runtime Specification](../runtime/universal-file-workbench.md)
  - [Office Workbench Surface](office.md)
  - [Vibex Bot Live Stage Surface](bot-live-stage.md)
  - [Workspace, Editor & Git](workspace-editor-git.md)
  - [UI Architecture Boundary](../../architecture/ui-boundary.md)
  - [Desktop Styling & Themes](desktop-styling-themes.md)
  - [Mobile Native](mobile-native.md)

---

## 1. Design Thesis: Shared Concentric Floating-Island Spatial Language

All rich file viewers and editors in Vibex share the spatial visual grammar pioneered by `crates/vibex-office-ui`:

1. **Restrained 40 px 3-Zone Top Bar**: Left navigation/jump capsule + status pill; Center concentric mode capsule (only when the format has distinct modes); Right history/view actions + single context-primary CTA + `More` overflow menu (`Open in system app` always one click away).
2. **Full-Bleed Recessed Stage (`stage_well_bg`) + Persistent Mounting**: Stage hosts (`Scroll`, `DataTable`, `NativeComponent`, `PdfStage`) mount under a structural `StageMountKey` sibling to top chrome and floating overlays, preventing scroll resets, focus loss, or visual flashes on state updates.
3. **Concentric Floating Islands (`PointerEvents::BoxNone`)**:
   - **Left Structural Island (`[`)**: Chapters, sheets, SQLite tables/views, archive directory tree, notebook outline, or diagram structure.
   - **Right Review / Inspector Island (`]`)**: Anchored review notes (`#1`, `#2`), Agent proposals, SQLite column inspector, Hex byte interpreter, or media timestamp markers — with 1-click **`Dispatch to chat`**.
   - **Bottom Concentric Floating Capsules**: Bottom-left switcher/live stats; Bottom-center mode-adaptive tool pod with trailing tonal-accent AI trigger; Bottom-right diagnostic indicator (`Encoding`, `Font substituted`, `Codec`) + Zoom stepper (`[ − 100% + ]`).
4. **Desktop & Mobile Parity via Pure NSH**: Every shared surface crate enforces `#![forbid(unsafe_code)]`, zero `gpui`/`desktop-runtime` dependencies, O(1) `PtrEqArc` snapshot diffing via `NshBridge`, and automatic `compact_mode` (`< 860 px`).
5. **Copy & Accessibility Discipline**:
   - Use `Button` for every in-app command (`primary` reserved for one default commit per region); `Link` solely for external URLs.
   - **Zero trailing ellipses (`…` or `...`)** on buttons, menus, or triggers.
   - Status never relies on color alone; LIFO `Escape` dismisses topmost overlay and restores focus; respect `reduced_motion`; WCAG `>= 4.5:1` across all 36 themes.

---

## 2. Wave 0: Shared Spatial Shell (`crates/vibex-nsh-ui/src/workbench/`)

Extracts the proven floating-island primitives from `crates/vibex-office-ui` into `crates/vibex-nsh-ui::workbench` so `vibex-office-ui`, `vibex-data-ui`, `vibex-media-ui`, `vibex-doc-ui`, `vibex-inspect-ui`, and Mobile PDF share one single source of visual truth:

- **`PtrEqArc<T>`**: O(1) pointer-equality wrapper for large snapshot payloads (rendered PNGs, cell viewports, outlines, archive trees).
- **`SpatialWorkbenchTheme`**: Derived strictly from `NshTheme` (`stage_well_bg`, `island_bg`, `island_rim`, `sub_well_bg`, `ai_pill_bg`, `ai_pill_border`, `selection_border`, `selection_wash`) plus shared geometry constants (`WORKBENCH_TOOLBAR_H = 40.0`, `WORKBENCH_SUBHEADER_H = 30.0`, `WORKBENCH_STATUS_BAR_H = 26.0`, `FLOATING_EDGE_INSET = 12.0`, `FLOATING_BOTTOM_CLEARANCE = 68.0`, `NAVIGATOR_WIDTH = 204.0`, `REVIEW_DRAWER_WIDTH = 292.0`, `COMPACT_BREAKPOINT = 860.0`).
- **Composable Shell Primitives**:
  - `floating_pod_shell`, `sub_well`, `popover_card_shell`, `popover_item_btn`
  - `pod_icon_btn`, `pod_icon_btn_with_tip`, `pod_text_btn`, `pod_monogram_btn`, `ai_pod_trigger`
  - `floating_island_frame` (shared rounded card with header, close button, and scrollable body for Left/Right islands)
  - `bottom_floating_dock_frame` (3-slot `left / center / right` pointer-passthrough bottom row)
  - `zoom_stepper_capsule` (`[ − 100% + ]`)

---

## 3. Unified AI Context Anchors (`@file#anchor`)

Pressing `Alt+Q` or clicking `Quote` / `引用` in any surface inserts a concise, version-aware reference chip into the active Project or Bot composer:

| Surface | Anchor Syntax | Example |
| --- | --- | --- |
| Text / Code / Large Log | `@path:start-end` | `@logs/app.log:12040-12085` |
| Office | `@path#P3`, `@path#Sheet!B2:E5`, `@path#slide-3` | `@Q4.xlsx#Summary!B2:E5` |
| PDF | `@path#p=N` | `@spec.pdf#p=12` |
| DataTable | `@path#R10-R25`, `@path#table:name(row=N)` | `@vibex.db#table:sessions(row=12)` |
| Media | `@path#t=MM:SS`, `@path#t=MM:SS-MM:SS` | `@repro.mp4#t=01:18-01:25` |
| RichDoc (Notebook / Diagram / EPUB) | `@path#cell-N`, `@path#ch-N` | `@train.ipynb#cell-4` |
| Archive | `@archive!/inner/path` | `@dist/app.whl!/pkg/METADATA` |
| HexBinary | `@path#0xOFFSET+LEN` | `@boot.wasm#0x000001A0+32` |

---

## 4. Per-Surface Contracts (Waves 1–4)

### 4.1 Wave 1 Surfaces

1. **Text Encoding Switcher (`CodeWorkbench` editor header/status bar)**:
   - Displays active `FileEncoding` badge (`UTF-8`, `GB18030`, `Big5`, `Shift-JIS`, `EUC-KR`, `Windows-1252`, `UTF-16 LE/BE`, `Latin-1`).
   - Clicking opens a `DropdownMenu` with **`Reopen with encoding`** (`重新以编码打开`) and **`Save as UTF-8`** (`转为 UTF-8 保存`).
2. **Standalone Diagram Surface (`.mmd`, `.mermaid`, `.puml`, `.plantuml`)**:
   - Mode capsule: **`Preview`** (`预览`) | **`Split`** (`分屏`) | **`Source`** (`源码`).
   - Reuses `apps/desktop/src/markdown_diagrams.rs` theme-aware SVG + `resvg` renderer with zoom, backdrop toggle (`Grid` / `Light` / `Dark`), copy source, and 1-click **`Export SVG`** / **`Export PNG`**.
   - Syntax errors preserve the last valid render and display an inline quiet diagnostic strip without flashing blank.
3. **Modern Image Surface (`.avif`, `.heic`, `.heif`)**:
   - Uses the existing desktop & mobile image viewer with zoom, pan, dimensions/size bar, and annotation editor; when the host OS lacks a codec, renders a calm diagnostic card with **`Open in system app`**.
4. **Mobile Remote Paged PDF Surface (`apps/mobile` + `crates/vibex-mobile-ui`)**:
   - Reuses `vibex-nsh-ui::workbench` compact spatial chrome (`40 px` top bar with page counter `1 / 24`, zoomable single-column page canvas with ±1 page prefetch, floating bottom capsule with Prev/Next page buttons, zoom stepper, and `Quote page` `Alt+Q` equivalent).

### 4.2 Wave 2 Surfaces

1. **Universal Data Table (`crates/vibex-data-ui`)**:
   - **CSV / TSV**: Mode capsule `Table` | `Source`; delimiter & header toggle; virtualized `DataTable` editing + save; selection Quick-Sum (`Σ / Avg / Cnt`).
   - **SQLite**: Mode capsule `Data` | `Schema` | `SQL`; left island lists Tables/Views/Indexes; strictly read-only with bounded SQL runner (`LIMIT 2,000`, `5 s` timeout) and `Export CSV`.
   - **Legacy `.xls` / `.xlsb`**: Routed into `vibex-office-ui` read-only sheet grid via `calamine`.
2. **Archive, Font & Hex Inspector (`crates/vibex-inspect-ui`)**:
   - **Archive**: Master–detail virtual tree + on-demand bounded inner-file preview + explicit `Extract to workspace`.
   - **Font**: Metadata header + editable sample text waterfall (`12–72 px`) + glyph grid.
   - **HexBinary**: Replaces dead-end `UnsupportedBinary` with file identity card (size, magic header) + dual actions **`Open in Hex`** and **`Open in system app`**; 3-column virtualized Hex viewer (`Offset | 16-Byte Hex | ASCII`) + right byte-decoder inspector.

### 4.3 Wave 3 Surface: Media Workbench (`crates/vibex-media-ui`, Route B)

- **Shared NSH Chrome**: Full-bleed dark media canvas, `Space` play/pause, `←/→` seek, `↑/↓` volume, playback speed (`0.5x–2.0x`), pure-audio metadata/waveform stage, right timestamp-annotation island (`M` to pin marker + `Dispatch notes to chat`), and `Quote timestamp` (`@file#t=MM:SS`) with optional frame snapshot attachment.
- **Platform Video Host**: Mobile mounts `nsh_core::element::video(url)`; Desktop mounts `nsh_core::element::native("vibex-media-video")` (`takes_pointer = false`) backed by macOS `AVFoundation` (`CVPixelBuffer` zero-copy), Windows `IMFMediaEngine`, and Linux dynamic `libgstreamer`.
- **Honest Codec Fallback**: Unsupported container/codec shows exact container diagnostic + **`Open in system app`**.

### 4.4 Wave 4 Surfaces & Bot Live Stage Generalization

- **RichDoc (`crates/vibex-doc-ui`)**: `.ipynb` cell stream (`Read` | `Source`), `.odt`/`.odp`/`.epub`/`.rtf` adaptive reading flow.
- **Parquet / Arrow / Safetensors**: Schema & tensor inspector + sampled `DataTable` inside `vibex-data-ui`.
- **Bot Live Stage (`BotStageModality::Document`)**: Generalizes `BotStageModality::Office` to host Office, PDF, DataTable, Media, RichDoc, and Archive cards on demand without ever activating Project `CodeWorkbench`.

---

## 5. Verification Gates

- `pnpm check:desktop-ui` — all 36 light/dark themes WCAG contrast, zero ellipses, zero raw hex in chrome.
- `pnpm check:mobile-native` — compact mobile views & host contracts compile cleanly.
- `VIBEX_FAKE_AGENT=1` + `VIBEX_UI_DRIVER` — verify Light/Dark and narrow (`< 860 px`) layouts visually for each new wave.
