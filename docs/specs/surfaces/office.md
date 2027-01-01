# Vibex Office Workbench (`vibex-office-ui`) Product & Surface Specification

- **Status**: Implemented Engineering Contract
- **Supported Surfaces**:
  - **Desktop (`apps/desktop`, `crates/vibex-office-ui` via `nsh_platform_gpui::AppView`)**: Full Office Workbench hosted in Project `CodeWorkbench` tabs and Bot Space `Bot Live Stage` (`BotStageModality::Office`), plus semantic OOXML Git Diff view.
  - **Mobile (`apps/mobile`, `crates/vibex-office-ui` & `crates/vibex-mobile-ui`)**: Compact single-column high-fidelity viewer, `DataTable` sheet browser, and Agent/Bot Proposal approval sheet over `WebRemoteBackend`.
  - **Terminal (`apps/tui`, `crates/vibex-tui`)**: Bounded anchored Markdown / ASCII table projection and textual Proposal diff review.
  - **IM Channels (`crates/im-channel`)**: Rendered before/after diff PNG previews paired with lossless output file or PDF delivery and conversational approval.
- **Related specs**:
  - [Vibex Office Document Engine & Built-In MCP Runtime Specification](../runtime/office.md)
  - [Architecture Baseline](../../architecture/baseline.md)
  - [UI Architecture Boundary](../../architecture/ui-boundary.md)
  - [Desktop Surfaces](desktop-surfaces.md)
  - [Desktop Components](desktop-components.md)
  - [Desktop Styling & Themes](desktop-styling-themes.md)
  - [Workspace, Editor & Git](workspace-editor-git.md)
  - [Vibex Bot Live Stage Surface](bot-live-stage.md)
  - [Mobile Native](mobile-native.md)

---

## 1. Product Positioning, Design Thesis & 85/15 Scope Boundary

Office files inside Vibex are part of an AI-native collaboration workflow, not a standalone traditional office suite. Instead of reproducing multi-row Ribbon chrome, `vibex-office-ui` focuses on an **85 / 15 boundary**:

- **In-App Closed Loop (85% high-frequency tasks)**: High-fidelity paginated/slide/sheet viewing, exact selection-to-conversation grounding (`@file#anchor`), human review of Agent/Bot edit proposals (`Accept`, `Keep as tracked changes`, `Reject`), mode-free inline edits (cells, formulas, paragraphs, slide text boxes, form content controls, comments), vector PDF/SVG export, and semantic Git diff inspection.
- **Seamless System Handoff (15% heavy authoring)**: Complex slide master authoring, pivot-table modeling, and VBA macro development remain one click away via **`Open in system app`** (`系统打开`), paired with Vibex's directory-level `notify` watcher so external saves hot-reload cleanly in place.

### 1.1 Mandatory UI Architecture & Design Invariants

1. **Pure Native Shell (`nsh`) crate boundary**:
   - `crates/vibex-office-ui` enforces `#![forbid(unsafe_code)]` and depends strictly on `nsh-core`, `nsh-base`, `vibex-nsh-ui`, `vibex-core`, and `vibex-ui` (`default-features = false`).
   - Zero `gpui`, `nsh-platform-gpui`, `vibex-office`, or `vibex-desktop-runtime` imports inside `vibex-office-ui`, ensuring identical compilation across Desktop (`nsh_platform_gpui::AppView`) and Native Mobile (`apps/mobile`).
   - An optional desktop-only `NativeComponent` slot identifier (`OFFICE_FAST_CANVAS_COMPONENT = "vibex-office-fast-canvas"`) is reserved in `bridge.rs` as a Phase 4+ escape hatch if a future 60fps direct-GPU canvas mode is introduced; Mobile and default Desktop rendering remain 100% pure NSH.
2. **Tokens, tonal hierarchy, and alignment spines**:
   - Resolve all surface fills, hairlines, radii, and status accents from `vibex_nsh_ui::NshTheme` (`canvas_bg` → `card_surface` → `tile_surface`) projected from `cx.theme()` via `apps/desktop/src/nsh_host.rs`. Zero unapproved raw hex/RGB literals in UI components (audited paper/slide canvas backgrounds and document-authored colors are data, not chrome).
   - Maintain shared alignment spines across the single-row toolbar, formula bar, left navigator, center stage, right review drawer, and status bar.
3. **Desktop control & copy discipline**:
   - Use `Button` for every in-app command (`primary` reserved for the single primary commit in a region; `ghost` / `outline` for quiet toolbar actions) and `Link` solely for external URLs.
   - **No trailing ellipses (`…` or `...`)** on any button, menu item, or dropdown trigger (`Export PDF` / `导出 PDF`, `Save as` / `另存为`, `Open in system app` / `系统打开`).
   - Never communicate state by color alone; pair semantic dots with explicit localized labels.
   - Honor `reduced_motion` and ensure `Esc` dismisses the topmost inline editor, popover, or drawer while restoring keyboard focus predictably.

---

## 2. End-to-End Product Flows (Human × Agent × Multi-Surface)

### 2.1 Flow 1: Selection-to-Conversation Grounding ("Select & Ask")

1. **Selection gesture**:
   - **DOCX**: Click or drag-select a paragraph, table, or content control hit-box.
   - **XLSX**: Click or drag-select a cell or rectangular range (e.g., `B2:F18`) in `DataTable`, or click a chart badge.
   - **PPTX / Metafile**: Click a slide, shape box, or vector diagram region.
2. **Floating Action Capsule** (anchored cleanly above the selection without obscuring text):
   - **`Quote to chat`** (`引用到对话`, shortcut `Alt+Q`): Inserts a compact, version-anchored attachment chip into the active Project or Bot composer (e.g., `@MSA_v3.docx#P3-§4.2` or `@Q4_Report.xlsx#Summary!B2:E5`) rather than pasting raw unformatted text dumps.
   - **`Ask Agent to edit`** (`让 Agent 修改`): Expands a compact single-line instruction input in place; pressing `Enter` dispatches a scoped edit request targeting that exact anchor.
   - **`Add comment`** (`添加批注`, DOCX/PPTX): Opens a lightweight comment composer writing a standard OOXML comment thread.

### 2.2 Flow 2: Proposal-Driven Co-Authoring & Visual Verification

1. **New document generation (`office_create`, optional `template_path`)**:
   - When creating a new `.docx`, `.xlsx`, or `.pptx` (from scratch or from a corporate `.dotx`/`.xltx`/`.potx` template), the Agent applies edits directly, invokes `office_render` to visually self-verify layout/overflow, runs `office_verify`, and posts an **Inline Office Artifact Card** showing format icon, title, first-page/slide thumbnail, summary counts, and actions (`Preview` / `预览`, `Export PDF` / `导出 PDF`, `Open in system app` / `系统打开`).
2. **Existing document modification (`office_propose` safety default)**:
   - Modifying an existing user document stages an `OfficeProposalSummary` without overwriting disk.
   - An inline **Office Proposal Card** appears in the chat stream (`3 proposed changes · Lossless structure verified`) with **`Review changes`** (`审阅修改`).
   - Inside `vibex-office-ui`, the right **Review Drawer** opens automatically, left-navigator items containing changes show a semantic warning dot, and selecting a proposal scrolls the center stage to the highlighted target while displaying **Before / After cropped visual diff renders** and recalculation impact counts.
   - User decisions execute as a single undoable (`Cmd/Ctrl+Z`) step:
     - **`Accept`** (`接受修改`): Commits the proposal into the session.
     - **`Keep as tracked changes`** (`存为修订`, DOCX): Commits the proposal as native Word Tracked Changes attributed to the Agent/Bot so downstream reviewers in Microsoft Word can inspect them.
     - **`Reject`** (`拒绝`): Discards the proposal cleanly.

### 2.3 Flow 3: Dual Host Integration — Project Mode vs Bot Mode

1. **Project Mode (`apps/desktop/src/code_workbench.rs`)**:
   - Clicking any routed Office or Metafile entry in the file tree, `Cmd/Ctrl+P` quick open, or timeline chip mounts `OfficeSurfaceHost` (`Entity<nsh_platform_gpui::AppView>`) as a standard `CodeWorkbench` tab governed by `WorkspaceStateScope`.
   - **Git Changes Semantic & Visual Diff**: Selecting a modified `.docx`, `.xlsx`, or `.pptx` inside the Git panel renders a dedicated two-mode Office Diff header (`Semantic changes` | `Visual compare`), listing paragraph/table text diffs, modified cell formulas with recalculated value deltas, affected slide thumbnails, and untouched OPC part counts (`OfficeGitDiffSummary`).
2. **Bot Mode (`apps/desktop/src/bot_nsh_host.rs` & `bot_stage.rs`)**:
   - Preserves the zero-IDE-chrome rule of [Vibex Bot Live Stage Surface](bot-live-stage.md): opening or reviewing an Office document in Bot Space **never** activates `CodeWorkbench` or reveals IDE file trees.
   - Adds `BotStageModality::Office` to `BotStageManager`:
     - Routine background `office_open` / `office_grep` / `office_read` calls remain quiet in the chat stream and **do not** auto-pop the right split pane.
     - `Bot Live Stage` opens (or focuses `Office` in the segmented stage switcher, default width `560 px`, min `380 px`, max `65%`) when: (a) a new `OfficeProposalSummary` arrives requiring human review, (b) the Bot finishes creating a deliverable document, or (c) the user clicks an inline Office card.

### 2.4 Flow 4: Mode-Free Lightweight Inline Editing

Viewing and lightweight editing share one unified surface without an explicit "Edit Mode" toggle:
- **Single click** selects an element (cell, paragraph, shape) for inspection, formula-bar display, or `Quote to chat`.
- **Double click** (or typing / pressing `F2` / `Enter` on a selected XLSX cell) mounts a coordinate-aligned borderless NSH `TextInput` / multiline overlay directly over the target box—routing full OS CJK IME (`EntityInputHandler`) cleanly to the exact visual location.
- **`Esc`** cancels the active inline draft and restores stage focus; **`Enter`** (or `Tab` in tables/forms) commits the version-checked patch to `OfficeBackend::apply_office_edits`, triggers incremental recalculation/relayout, and refreshes only affected tiles/pages.

---

## 3. `crates/vibex-office-ui` Module Layout & Bridge Architecture

### 3.1 Module Breakdown

```text
crates/vibex-office-ui/
├── Cargo.toml
└── src/
    ├── lib.rs             # OfficeWorkbenchRoot (#[component]) & render_office_workbench_with_bridge(&OfficeBridge)
    ├── bridge.rs          # OfficeBridge, PtrEqArc-wrapped OfficeUiSnapshot, OfficeUiCommand
    ├── theme.rs           # Paper elevation, grid hairlines, selection & revision semantic tokens
    ├── toolbar.rs         # Single-row 38px adaptive header toolbar & overflow DropdownMenu
    ├── navigator.rs       # Collapsible left outline / sheet & named-range / slide thumbnail rail
    ├── docx_stage.rs      # Zoomable paginated ImageData stage, hit-box canvas, paragraph & form editor
    ├── xlsx_grid.rs       # Name box + fx formula bar, 2D virtualized nsh_base::DataTable, cell IME overlay
    ├── pptx_stage.rs      # 16:9 zoomable slide stage, shape text overlay, collapsible speaker notes
    ├── metafile_stage.rs  # Read-only .emf/.wmf vector SVG zoom stage, backdrop toggle & SVG/PNG export
    ├── diff_view.rs       # Semantic & visual side-by-side diff view for Git Changes & history compare
    ├── review_drawer.rs   # Right Agent/Bot Proposal & OOXML Comment review drawer
    ├── overlays.rs        # Find bar, font-substitution popover, external-conflict & EditRefusal banners
    └── status_bar.rs      # 26px footer: page/sheet location, Sum/Avg/Count quick stats, access & zoom
```

### 3.2 Zero-Copy O(1) `OfficeBridge` Snapshot Contract (`bridge.rs`)

All high-volume collections (`OfficeDocumentSnapshot`, rendered page PNG `Arc<[u8]>`, `OfficeSheetViewport`, `OfficeMetafilePayload`, and proposal diff images) are wrapped in pointer-equality `PtrEqArc<T>` containers so `OfficeBridge::push_snapshot_if_changed` performs O(1) dirty checking without cloning megabytes of pixel or cell buffers across frames:

```rust
pub type OfficeBridge = vibex_nsh_ui::NshBridge<Arc<OfficeUiSnapshot>, OfficeUiCommand>;
pub const OFFICE_FAST_CANVAS_COMPONENT: &str = "vibex-office-fast-canvas";
```

Page and SVG byte buffers pass directly into `nsh_core::image::ImageData::new(Arc<[u8]>)`, leveraging NSH's worker-pool decoding, power-of-two mipmap generation (preventing blurry downscaled text), and automatic GPUI texture-atlas eviction on view drop.

### 3.3 Four-Zone Layout & Per-Format Stage Contracts

1. **Single-Row Toolbar (`38 px`, `toolbar.rs`)**:
   - **Leading**: Navigator toggle (`导航`), document title, and semantic status pill (`Unsaved` / `Template` / `Read-only · Macro protected` / `Read-only · Signed` / `External update` / `N pending`).
   - **Trailing**: `Undo` / `Redo`, Zoom controls (`−`, `%` trigger with `Fit width` / `Fit page`, `+`), `Find`, `Review proposals` badge toggle, context-primary export/save CTA (`Save` for editable docs, `New from template` for `.dotx`/`.xltx`/`.potx`, `Save macro-free copy` for `.docm`/`.xlsm`/`.pptm`, `Export SVG` for `.emf`/`.wmf`), and a quiet `More` `DropdownMenu` (`Export PDF`, `Save as`, `Unlock template for direct edit`, `Verify integrity`, `Open in system app`).
2. **DOCX Stage (`docx_stage.rs`)**:
   - Renders visible pages plus `±1` page overscan inside `scroll().zoomable(true).zoom_range(0.5, 3.0)`.
   - Overlays a transparent pointer-interactive NSH `canvas()` drawing hover/selected paragraph frames, search highlights, comment pins, and pending proposal highlights from `OfficeHitBox`.
   - **Form Fill Mode**: When `summary` reports Word Content Controls (plain/rich text fields, `w14:checkbox`), a quiet toolbar toggle highlights all fillable fields and lets the user step through them with `Tab` / `Shift+Tab`.
3. **XLSX Stage (`xlsx_grid.rs`)**:
   - Sub-header (`30 px`): **Name Box** (`A1` coordinate or defined-name jump selector) + **`fx` Formula Bar** showing authored formula or raw value.
   - Body: `nsh_base::data_table::DataTable` configured for 2D virtualized scrolling with frozen header rows/columns (`frozen_rows`, `frozen_cols`), resizable column widths, right-aligned tabular numerals, and rectangular range selection. Scrolling emits debounced `SheetViewportChanged` commands to fetch sliding windows (`<= 4,000` cells).
   - Footer tabs + quick stats: Sheet switcher strip on the leading edge; live `Sum` / `Average` / `Count` for multi-cell numeric selections in `status_bar.rs`. Worksheet charts surface as anchored preview cards/popovers rendered via `OfficeBackend::render_office_page`.
4. **PPTX Stage (`pptx_stage.rs`)**:
   - Left rail shows numbered 16:9 slide thumbnails (`.ppsx` slideshows collapse the rail by default for immersive viewing).
   - Center stage centers the active slide with `OfficeHitBox` shape outlines on hover/selection; double-clicking a text shape overlays a scaled borderless multiline `TextInput` preserving underlying theme colors, bullets, and animation timing on commit.
   - Collapsible bottom **Speaker Notes** strip edits slide notes directly.
5. **Metafile Vector Stage (`metafile_stage.rs`)**:
   - Displays standalone `.emf` / `.wmf` files converted to script-free SVG inside a zoomable stage with canvas backdrop toggles (`Checkerboard` / `Light` / `Dark`), intrinsic dimensions in the status bar, and 1-click `Export SVG` / `Export PNG`.

### 3.4 Baseline Direct User Editing Matrix (Guaranteed In-App Capabilities)

"Lightweight editing" refers to **clean, single-row contextual UI chrome** (contextual selection popovers, `ContextMenu`, and keyboard shortcuts instead of a multi-row Ribbon), **not** crippled text-only mutation. Users can create and directly edit everyday Office documents without invoking an Agent:

| Scope | Guaranteed Direct User Editing Capabilities in `vibex-office-ui` | Deferred to `Open in system app` (15% Heavy Authoring) |
| --- | --- | --- |
| **Shared Lifecycle** | Create blank `.docx`/`.xlsx`/`.pptx` or instantiate from `.dotx`/`.xltx`/`.potx` templates; Find & Replace (`Cmd/Ctrl+F`); Copy / Cut / Paste; multi-step Undo / Redo (`Cmd/Ctrl+Z`); Save / Save as / Export PDF | Password encryption / DRM setup, digital signature signing, print spooler page-setup wizards |
| **XLSX Spreadsheets** | Cell value & formula entry (`fx` bar + inline CJK IME) with live 484-function recalculation; range drag-fill & move; number formats (currency, percent, date, decimals); font bold/italic/color, cell fill, borders, alignment & text wrap; merge/unmerge; insert/delete/resize/hide rows & columns; freeze panes; sort & auto-filter; add/rename/reorder/delete sheet tabs | PivotTable drag-and-drop builder, ChartEx authoring wizard, PowerQuery / external ODBC connections, VBA macros |
| **DOCX Documents** | Paragraph & heading text editing (insert, split/merge paragraphs, line breaks); paragraph styles (`Normal`, `Title`, `Heading 1–3`, `Quote`) & lists; inline character formatting (bold, italic, underline, strikethrough, color, highlight) & alignment/indent; insert table + add/delete rows/columns, merge/split cells & cell shading; insert image; fill Content Controls & checkboxes; add/reply/resolve comments; accept/reject Tracked Changes | Mail merge wizards, equation/LaTeX visual builder, SmartArt diagram editor, multi-column newspaper DTP kerning, bibliography plugins |
| **PPTX Presentations** | Insert slide (with layout picker), duplicate/reorder/hide/delete slides; edit placeholder & shape text with style/color/alignment/bullet controls; insert text box, basic shape, line, or picture; drag-move, resize, rotate, and set shape fill/outline or slide background; insert/delete slide table rows & columns; edit speaker notes; add/reply/resolve comments | Custom animation timeline & motion-path authoring, slide master/theme designer, embedded audio/video timeline trimming, 3D models |

---

## 4. Variant, Conflict & Honest Failure UX

1. **Templates (`.dotx`, `.xltx`, `.potx`) & Slideshows (`.ppsx`)**:
   - Opening a template defaults to safe template protection: the primary toolbar button reads **`New from template`** (`以此模板新建`), spawning an untitled editable `.docx`/`.xlsx`/`.pptx` tab. Users who intentionally want to modify the template file itself select `Edit template source` (`编辑模板源文件`) from the `More` menu.
2. **Macro-Enabled (`.docm`, `.xlsm`, `.pptm`, etc.) & Digitally Signed Packages**:
   - Displays a clear non-alarmist pill (`Read-only · Macro protected` / `只读 · 含宏保护` or `Read-only · Signed` / `只读 · 已签名`) explaining in its tooltip that macros/signatures are isolated to protect security and prevent silent stripping of authored VBA or signatures.
   - Disables inline mutation gestures and offers **`Save macro-free copy`** (`另存为无宏副本`) as the primary constructive exit.
3. **Lossless `EditRefusal` Banner (Zero Silent Data Loss)**:
   - If an inline edit or Agent batch hits a construct that cannot be projected losslessly (e.g., cross-reference fields inside a paragraph split, external pivot caches), display an inline contextual banner naming the specific construct at risk with two constructive actions: **`Save as comment`** (`改存为批注`) and **`Open in system app`** (`系统打开`).
4. **External Disk Changes (`notify` integration)**:
   - Follows [Workspace, Editor & Git](workspace-editor-git.md) §Open Editor Files Follow The Disk:
     - **Clean session (`dirty == false`, zero pending proposals)**: Auto-reloads and re-renders visible pages/cells seamlessly while preserving scroll offset, active sheet/slide, and zoom.
     - **Dirty session or pending proposals**: Never overwrites local work; surfaces a `warning` banner (`File updated on disk` / `磁盘文件已在外部更新`) with **`Keep current changes`** (`保留当前修改`) and **`Reload from disk`** (`重新加载磁盘版本`).
5. **Transparent Font Substitution Indicator**:
   - When `font_substitutions` is non-empty, `status_bar.rs` renders a quiet button (`Font substituted (N)` / `字体已度量替换 (N)`); clicking opens a popover listing `authored family → metric-compatible fallback` and the path `<VIBEX_HOME>/fonts/office/` for optional CJK/international font packs.

---

## 5. Trilingual Product Copy Lexicon & Keyboard Map

### 5.1 Canonical UI Copy (No Trailing Ellipses)

| Concept / Control | English (`en`) | Simplified Chinese (`zh-CN`) | Traditional Chinese (`zh-TW`) |
| --- | --- | --- | --- |
| Quote selection to chat | `Quote to chat` | `引用到对话` | `引用到對話` |
| Ask Agent to edit selection | `Ask Agent to edit` | `让 Agent 修改` | `讓 Agent 修改` |
| Review proposals | `Review proposals` | `审阅提案` | `審閱提案` |
| Accept change | `Accept` | `接受修改` | `接受修改` |
| Keep as Word tracked changes | `Keep as tracked changes` | `存为修订` | `存為修訂` |
| Reject proposal | `Reject` | `拒绝` | `拒絕` |
| Instantiate from template | `New from template` | `以此模板新建` | `以此範本新建` |
| Edit template source | `Edit template source` | `编辑模板源文件` | `編輯範本原始檔` |
| Macro read-only badge | `Read-only · Macro protected` | `只读 · 含宏保护` | `唯讀 · 含巨集保護` |
| Save macro-free copy | `Save macro-free copy` | `另存为无宏副本` | `另存為無巨集副本` |
| Export PDF / SVG / PNG | `Export PDF` / `Export SVG` | `导出 PDF` / `导出 SVG` | `匯出 PDF` / `匯出 SVG` |
| Open in system app | `Open in system app` | `系统打开` | `系統開啟` |
| Fallback to comment on refusal | `Save as comment` | `改存为批注` | `改存為註解` |
| Reload external disk version | `Reload from disk` | `重新加载磁盘版本` | `重新載入磁碟版本` |

### 5.2 Keyboard Shortcuts

| Shortcut (macOS / Win+Linux) | Scope | Behavior |
| --- | --- | --- |
| `Cmd+S` / `Ctrl+S` | Stage | Lossless save (or triggers `Save macro-free copy` / `Save as` for untitled docs) |
| `Cmd+Z` / `Ctrl+Z` | Stage | Undo last local edit or last accepted proposal as one atomic step |
| `Shift+Cmd+Z` / `Ctrl+Y` | Stage | Redo |
| `Cmd+F` / `Ctrl+F` | Stage | Toggle in-document search bar |
| `Cmd+=`, `Cmd+-`, `Cmd+0` | Stage | Zoom in, zoom out, reset to `Fit width` (`Cmd/Ctrl + Wheel` supported) |
| `Alt+Q` | Selection | `Quote to chat` (inserts `@file#anchor` chip into active composer) |
| `[` / `]` | Stage | Collapse/expand left navigator / right review drawer |
| `Arrow Keys`, `F2`, `Enter`, `Tab`, `Esc` | XLSX Grid | Navigate cells, edit at end of cell, commit down, commit right, cancel draft |

---

## 6. Surface Verification & Quality Gates

1. **Automated Theme & Static Hygiene (`pnpm check:desktop-ui`)**:
   - All 36 built-in light and dark themes must satisfy WCAG 2.x contrast (`>= 4.5:1` text, `>= 3.0:1` status/revision indicators), zero trailing ellipses on commands, and zero unapproved color literals.
2. **Offline Deterministic Replay (`VIBEX_FAKE_AGENT=1` & `VIBEX_UI_DRIVER`)**:
   - Extend fake ACP scenarios with `/office-proposal` to exercise inline Office Proposal cards, `Bot Live Stage` auto-open, Review Drawer `Accept` / `Keep as tracked changes` / `Reject`, and `EditRefusal` banners across `1280x820` and narrow `< 1040 px` viewports in both Light and Dark appearances.
3. **Scroll & Focus Behavioral Tests**:
   - Behavioral tests verifying nested 2D `DataTable` wheel isolation inside workbench panes, CJK IME composition commit/cancel on cell and paragraph overlays, `Esc` overlay dismissal focus restoration, and clean texture release on tab close / Bot switch.
4. **Mobile Host Contract (`pnpm check:mobile-native`)**:
   - Verify `crates/vibex-office-ui` compiles cleanly for host and mobile targets (`cargo check -p vibex-mobile`) with `compact_mode: true` single-column layout and bottom-sheet proposal decisions.
