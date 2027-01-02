# Vibex Office Workbench (`vibex-office-ui`) Product & Surface Specification

- **Status**: Implemented Engineering Contract
- **Supported Surfaces**:
  - **Desktop (`apps/desktop`, `crates/vibex-office-ui` via `nsh_platform_gpui::AppView`)**: Spatial Floating-Island Office Workbench hosted in Project `CodeWorkbench` tabs and Bot Space `Bot Live Stage` (`BotStageModality::Office`), plus semantic & visual OOXML Git Diff view.
  - **Mobile (`apps/mobile`, `crates/vibex-office-ui` & `crates/vibex-mobile-ui`)**: Compact single-column adaptive flow/page viewer, `DataTable` sheet browser, and bottom-sheet Review Stream drawer over `WebRemoteBackend`.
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

## 1. Product Positioning, Spatial Thesis & 85/15 Scope Boundary

Office files inside Vibex live inside an AI-native co-authoring workbench rather than a traditional multi-row Ribbon suite. Instead of stacking dense static toolbars around the document, `vibex-office-ui` pairs a **full-bleed spatial canvas** with **rounded floating side islands**, a **top-center 3-mode workflow selector (`Read` · `Review` · `Edit`)**, and **concentric bottom floating tool capsules**, covering an **85 / 15 boundary**:

- **In-App Closed Loop (85% high-frequency tasks)**: Adaptive reading flow and print-fidelity page/slide/sheet viewing, human-readable selection grounding (`@file#anchor`), unified review of AI lossless proposals (`P1`) and anchored review notes (`#1`), direct in-place editing and formatting (paragraphs, tables, cells, formulas, slide shapes, form controls, speaker notes), instant in-memory edits with explicit lossless save (`Cmd/Ctrl+S` / header status pill) and self-write watcher immunity, vector PDF/SVG/PNG/Markdown export, and semantic Git diff inspection.
- **Seamless System Handoff (15% heavy authoring)**: Complex slide master design, pivot-table modeling, and VBA macro authoring remain one click away via **`Open in system app`** (`系统打开`), paired with Vibex's directory-level `notify` watcher so external saves hot-reload or surface conflict guards cleanly in place.

### 1.1 Mandatory UI Architecture & Design Invariants

1. **Pure Native Shell (`nsh`) crate boundary**:
   - `crates/vibex-office-ui` enforces `#![forbid(unsafe_code)]` and depends strictly on `nsh-core`, `nsh-base`, `vibex-nsh-ui`, `vibex-core`, and `vibex-ui` (`default-features = false`).
   - Zero `gpui`, `nsh-platform-gpui`, `vibex-office`, or `vibex-desktop-runtime` imports inside `vibex-office-ui`, ensuring identical compilation across Desktop (`nsh_platform_gpui::AppView`) and Native Mobile (`apps/mobile`).
   - An optional desktop-only `NativeComponent` slot identifier (`OFFICE_FAST_CANVAS_COMPONENT = "vibex-office-fast-canvas"`) is reserved in `bridge.rs` as a future escape hatch for direct-GPU 60fps canvas rendering while keeping default Desktop and Mobile rendering 100% pure NSH.
2. **Concentric spatial hierarchy & theme tokens**:
   - Resolve all surface fills, hairlines, radii, and status accents from `vibex_nsh_ui::NshTheme` projected from `cx.theme()` via `apps/desktop/src/nsh_host.rs` across all 36 built-in light and dark themes:
     - `stage_well_bg`: Full-bleed recessed canvas ground behind documents, slides, and floating islands.
     - `island_bg` + `island_rim`: Elevated rounded floating islands (`12 px` edge inset, `14 px` corner radius on side islands, `13 px` outer radius on bottom tool pods) separated cleanly from light and dark grounds by a subtle hairline rim.
     - `sub_well_bg`: Concentric inner sub-wells (`8–9 px` inner radius) grouping related controls inside the top mode switcher and bottom floating pods.
     - `ai_pill_bg` + `ai_pill_border`: Tonal-accent surface highlighting the trailing AI co-authoring trigger inside the bottom pod.
   - Zero unapproved raw hex/RGB chrome literals (audited print-paper/slide backgrounds, presentation theater backdrop, and document-authored colors are content surfaces, not application chrome).
3. **Pass-through floating dock & bottom scroll clearance**:
   - Full-width floating overlay rows (`status_bar.rs` bottom dock and floating popovers) MUST set `PointerEvents::BoxNone` so empty space between left, center, and right floating capsules passes pointer clicks and wheel events straight through to the canvas beneath.
   - Every scrollable stage (`docx_stage.rs`, `xlsx_grid.rs`, `pptx_stage.rs`, `metafile_stage.rs`) reserves `FLOATING_BOTTOM_CLEARANCE_PX` (`68 px`) bottom overscan padding so floating capsules never obscure the final lines of text, speaker notes, or bottom spreadsheet rows.
4. **Persistent stage tree mounting (`StageMountKey`) & zero-jank selection**:
   - `OfficeWorkbenchRoot` (`lib.rs`) separates the top header/banners, the persistent stage host, the floating side/bottom islands overlay, and anchored menus into independent sibling reactive slots rather than wrapping the entire workbench in a single top-level `dynamic()` closure.
   - The stage host switches strictly on a memoized structural discriminant (`StageMountKey`: `DocxFlow`, `DocxPrintPages`, `Xlsx`, `PptxSingleSlide`, `PptxSlideWall`, `PptxPresentation`, `Metafile`, `GitDiff`, etc.). `Scroll` containers (DOCX / PPTX / Metafile) and `nsh_base::data_table::DataTable` (XLSX) remain mounted across all `OfficeUiSnapshot` revisions, preserving scroll offsets, keyboard focus, resized column widths, and selection rings across cell/text edits, mode switches, and island toggles.
   - Target-anchored floating bars (`docx_stage.rs` and `pptx_stage.rs`) mount via `absolute()` positioning with constant stage headroom so selecting or deselecting a paragraph, table cell, or slide shape causes **`0 px` vertical layout shift**.
5. **Human-readable scopes, copy discipline & LIFO `Escape` dismissal**:
   - Never expose raw internal OPC/engine anchor strings (such as `#slide-1/shape-slide:0:256:shape:0` or `#p24`) in UI banners or headers. Use `OfficeUiSnapshot::human_selection_scope()` and `clean_human_label()` for UI pills (e.g., `Slide 01 · Subtitle`, `Orders · D12`), reserving `@path#anchor` tokens strictly for conversation attachment chips.
   - **No trailing ellipses (`…` or `...`)** on any button, menu item, or dropdown trigger (`Export PDF` / `导出 PDF`, `Save as` / `另存为`, `Open in system app` / `系统打开`).
   - `Escape` dismisses active surfaces in deterministic LIFO order: `Place Jump Menu` → `More Menu` → `Font Substitution Popover` → `Bottom Dock Style Popover` → `Floating AI Popover` → `Floating Note Popover` → `Worksheet Tab Rename Input` → `Inline Text/Cell/Notes Editor` → `Presentation Theater` → `Find Bar` → `Active Selection` → `Review Stream Island`.

---

## 2. End-to-End Product Flows (Human × Agent × Multi-Surface)

### 2.1 Flow 1: Top-Center Three-Mode Workflow (`Read` · `Review` · `Edit`)

The center of the `40 px` header hosts a concentric 3-mode workflow capsule (`OfficeInteractionMode`):

1. **`Read` (`阅读`)**:
   - Distraction-free consumption, copying, search, layout toggling (`Reading flow` vs `A4 pages` for DOCX; `Slide wall` and fullscreen `Present` for PPTX), and 1-click AI Q&A / analysis.
   - Read-only files (`.docm`/`.xlsm`/`.pptm` macro-isolated packages, digitally signed packages, `.ods`, `.emf`/`.wmf`, and locked templates) automatically resolve `effective_interaction_mode()` to `Read` and disable the `Edit` segment.
2. **`Review` (`审阅`)**:
   - Displays a unified count badge (`pending_proposal_count + review_notes.len()`) and opens the **Right Review Stream Floating Island** (`review_drawer_open = true`).
   - Switching from `Review` back to `Read` or `Edit` automatically closes the Right Review Stream Island (`review_drawer_open = false`), while keeping manual toggling available anytime via `]` or the review drawer buttons.
   - Bottom-center pod switches to review filtering (`All` | `Proposals` | `Notes`), `Pin note` (`添加批注`), and `Send notes to chat (N)` (`派发批注至会话 (N)`).
3. **`Edit` (`编辑`, default for editable files)**:
   - Enables direct in-place paragraph, table-cell, spreadsheet-cell, and slide-shape editing, target-anchored floating format bars, interactive 8-handle slide object drag/resize frames, and format-specific authoring sub-wells in the bottom floating pod.
   - **Instant In-Memory Edits & Explicit Lossless Save**:
     - Interactive edits mutate the authoritative in-memory session immediately without writing a ZIP archive on every keystroke, avoiding disk/Git-worktree thrashing and `notify` watcher reload loops.
     - Unsaved sessions surface a clickable header status pill (**`Unsaved · Save`** / **`未保存 · 点击落盘`**); pressing `Cmd/Ctrl+S` or clicking the pill flushes losslessly to disk (`Saving` / `正在保存` → `Synced` / `已同步`) and records the resulting `fs_revision` token so filesystem watcher echoes from Vibex's own atomic save are ignored without flashing or reloading the session.
   - **Serialized Edit Queue & Format-Aware Incremental Refresh**:
     - Host controllers (`apps/desktop/src/office_surface.rs`) serialize local `ApplyEdits` batches (`queued_edit_batches`), perform a transparent single-shot `doc_version` refresh-and-retry if a concurrent session snapshot advanced the version (`office_stale_version`), suppress echo double-rehydration (`last_local_applied_version`), and refresh only the affected format slice:
       - **DOCX**: refreshes `read_outline` (`docx_blocks`) in ~5 ms when in `AdaptiveFlow`, deferring A4 PNG page rasterization (`docx_pages_stale`) until `PrintPages` is active.
       - **PPTX**: re-renders only the single affected slide in place for shape, style, and speaker-note edits (re-rendering multi-slide thumbnails only when slide count changes).
       - **XLSX**: refreshes only the active `(sheet_index, row_start, col_start, row_count, col_count)` viewport window in place without resetting scroll coordinates.

### 2.2 Flow 2: Target-Anchored Selection Bars & Floating AI Co-Authoring

1. **Selection & target-anchored controls**:
   - **DOCX**: Clicking a paragraph or table cell in `AdaptiveFlow` (or a hit-box in `PrintPages`) highlights the block and mounts an `absolute()`-positioned floating bar above its top-right edge (`Edit`, `Body / H1 / H2 / H3`, `B / I / U`, `L / C / R` alignment, `Delete`, `Note`, `Quote`, `AI`; or `Edit cell`, `+ Row`, `Delete row`, `Pin note`, `Quote`, `AI edit` on tables) with zero vertical shift. Double-clicking any block (or clicking an already-selected block) in `Edit` mode opens a multiline in-place editor (`input().multiline(true)`) that auto-commits on blur or `Apply` and cancels cleanly on `Esc`.
   - **XLSX**: Clicking or drag-selecting cells highlights the `2 px` primary active-cell focus ring, range fill/outline, and active row/column headers via `DataTableStyles`, updates the `A1` Name Box and `fx` Formula Bar, and computes `Σ Sum / Avg / Count` in 0 ms directly from the cached `OfficeSheetViewport` (`compute_viewport_selection_stats`, falling back to a backend range query only when a multi-cell selection extends outside the loaded viewport). Double-clicking any cell (or pressing `F2`) enters formula/value editing, where `Enter` commits and steps down (`row + 1`), `Tab` commits and steps right (`col + 1`), and `Delete` / `Backspace` clears the selected cell or range (`XlsxClearRange`).
   - **XLSX Column Value Filter & Hide / Unhide Rows & Columns**: The `Filter` (`筛选 ▾`) popover inspects distinct formatted values per column (including `(Blanks)` and hidden values with `visible_count == 0` so rows can be re-checked), supports live search, Select All / Clear, column `<` / `>` switching, multi-column AND composition, single-column clear, and Show All Rows (`XlsxFilterColumnValues` / `XlsxSetRowsHidden`). `Rows & Sort` (`行列与排序 ▾`) adds Hide / Unhide selected rows & columns (expanding across contiguous hidden neighbors on unhide) plus Unhide All Rows / Columns (`XlsxSetRowsHidden` / `XlsxSetColumnsHidden`). Hidden columns collapse via `DataTableColumn::hidden` with a `2 px` primary divider indicator; hidden/filtered rows physically collapse via `VisibleRowMapping` paired with an authentic Excel row-number gutter overlay displaying primary-tinted row numbers and `2 px` hidden-row gap bars.
   - **XLSX Conditional Formatting & Sheets**: The `Conditional` popover adds threshold rules (`>`, `≥`, `<`, `≤`), contains-text, above-average, and duplicate-value highlights, and clears rules in the selected range or across the sheet. Worksheet reorder (move left/right) and duplication are exposed directly on the bottom worksheet tab capsule and in the `Sheet` popover; unsupported sheet structures are refused instead of being copied incompletely. Sheet edits remain normal version-checked, undoable Office mutations.
   - **PPTX**: Clicking a slide shape draws an interactive **8-handle primary selection frame** around the shape and positions a floating object format bar above (or below, near the top edge) the shape (`− size +`, `B`, `I`, `Color`, `Fill`, `Edit text`, `Pin note`, `Quote`, `AI rewrite`, `Delete`). Dragging a shape or any of its 8 handles translates or resizes it directly on the canvas (`PptxTransformShape`); double-clicking opens a coordinate-aligned multiline text editor over the shape; `Arrow` (`1 pt`) and `Shift+Arrow` (`10 pt`) nudge the selected shape.
2. **Floating AI Co-Authoring Popover**:
   - Clicking the tonal-accent AI trigger (`AI rewrite` / `AI polish` / `AI formula` / `AI assistant`) on either a target-anchored bar or the bottom-center pod opens a floating card above the dock displaying:
     - Human-readable target scope pill (`snap.human_selection_scope()`).
     - Format-tailored 1-click preset chips (e.g., `Sharpen copy`, `Executive bullets`, `Draft speaker notes` for PPTX; `Write formula`, `Spot anomalies`, `Clean formatting` for XLSX; `Polish tone`, `Tighten length`, `Check consistency` for DOCX).
     - **`Quote to chat`** (`引用至会话`, `Alt+Q`) inserting a compact `@path#anchor` context chip into the active composer.
     - Natural-language instruction input + **`Stage proposal`** (`生成提案`) dispatching a scoped lossless edit request.

### 2.3 Flow 3: Unified Review Stream — AI Proposals (`P1`) & Review Notes (`#1`)

1. **AI Lossless Proposals (`P1`, `P2`, ...)**:
   - Modifying an existing user document via `office_propose` stages an attributed `OfficeProposalSummary` without touching disk and auto-opens the Right Review Stream Island.
   - Affected items in the Left Structural Island, DOCX blocks, XLSX cells, and PPTX shapes display a primary rounded-square **`P`** badge.
   - Each proposal card shows OPC byte-identity verification facts (`Lossless verified · N untouched parts`), recalculated formula counts, cropped **Before / After** visual diff renders, human-labeled hunk jump buttons, and single-step undoable decisions:
     - **`Adopt`** (`采纳`): Applies the proposal to the live session (and triggers debounced lossless sync).
     - **`Keep tracked`** (`存为修订`, DOCX): Commits the proposal as native Word Tracked Changes attributed to the Agent/Bot.
     - **`Return`** (`退回`): Rejects and discards the proposal cleanly.
2. **Anchored Review Notes (`#1`, `#2`, ...)**:
   - Users can pin multiple anchored notes (`OfficeReviewNote`) across paragraphs, tables, cells, or slides using either the Right Review Stream composer or the floating `Pin note` popover.
   - Pinned targets display an amber rounded-square **`#N`** badge directly on the canvas and left thumbnail/outline rail; clicking any `#N` card jumps straight to that target.
   - Clicking **`Send notes to chat (N)`** (`派发批注至会话 (N)`) batches all anchored `#1..#N` notes with their `@path#anchor` chips into a single structured prompt so the Agent or Bot can address every review point as coordinated lossless proposals in one turn.

### 2.4 Flow 4: Dual Host Integration — Project Mode vs Bot Mode

1. **Project Mode (`apps/desktop/src/code_workbench.rs` & `office_surface.rs`)**:
   - Clicking any routed Office or Metafile entry in the file tree, `Cmd/Ctrl+P` quick open, or chat timeline chip mounts `OfficeSurface` (`Entity<nsh_platform_gpui::AppView>`) as a first-class `CodeWorkbench` tab.
   - **Git Changes Semantic & Visual Diff**: Selecting a modified `.docx`, `.xlsx`, `.pptx`, or template inside the Git panel mounts `OfficeSurfaceMode::GitDiff` (`Semantic changes` | `Visual compare`), surfacing paragraph/table diffs, modified formulas with recalculated value deltas, affected slides, and untouched OPC part counts (`OfficeGitDiffSummary`).
2. **Bot Mode (`apps/desktop/src/bot_nsh_host.rs` & `bot_stage.rs`)**:
   - Preserves the zero-IDE-chrome rule of [Vibex Bot Live Stage Surface](bot-live-stage.md): opening or reviewing an Office document in Bot Space **never** activates `CodeWorkbench` or exposes IDE file trees.
   - `BotStageModality::Office` opens (or focuses `Office` in the stage switcher) when a new `OfficeProposalSummary` requires human review, when a Bot delivers a newly generated Office artifact, or when the user clicks an inline Office card.

---

## 3. `crates/vibex-office-ui` Module Layout, Bridge & Spatial Surface Contracts

### 3.1 Module Breakdown

```text
crates/vibex-office-ui/
├── Cargo.toml
└── src/
    ├── lib.rs             # OfficeWorkbenchRoot (#[component]), spatial overlay layering & keyboard bindings
    ├── bridge.rs          # OfficeBridge, PtrEqArc, 3-mode/layout/review enums, OfficeUiSnapshot & OfficeUiCommand
    ├── theme.rs           # Concentric floating-island, sub-well, AI-pill, paper & revision semantic tokens
    ├── toolbar.rs         # Slim 40px 3-zone header: Nav+Jump capsule + sync pill | 3-Mode capsule | actions
    ├── navigator.rs       # Floating rounded Left Structural Island (16:9 slide previews / clean chapter tree)
    ├── review_drawer.rs   # Floating rounded Right Review Stream Island (P1 proposals + #1 anchored notes)
    ├── status_bar.rs      # Bottom concentric floating capsules (XLSX sheet pod, mode tool pod, zoom/font pod)
    ├── overlays.rs        # Place-jump menu, floating AI & note popovers, Find bar, conflict/refusal & More menus
    ├── docx_stage.rs      # Dual-layout DOCX stage: centered 680px AdaptiveFlow editor + PrintPages A4 stage
    ├── xlsx_grid.rs       # Slim 30px A1/fx bar + styled 2D virtualized DataTable with double-click cell edit
    ├── pptx_stage.rs      # 3-layout PPTX stage: SingleSlide (8-handle frame & object bar), SlideWall, Presentation
    ├── metafile_stage.rs  # Read-only .emf/.wmf vector SVG zoom stage with backdrop switches & PNG/SVG export
    └── diff_view.rs       # Semantic & visual side-by-side diff view for Git Changes review
```

### 3.2 Zero-Copy O(1) `OfficeBridge` & State Model (`bridge.rs`)

All large payloads (`OfficeDocumentSnapshot`, `OfficeOutlinePage` including `docx_blocks`, rendered page PNG entries, `OfficeSheetViewport`, `OfficePreparedMetafile`, `OfficePreparedProposalDiff`, and `OfficeReviewNote` slices) are wrapped in pointer-equality `PtrEqArc<T>` containers so `OfficeBridge::push_snapshot_if_changed` performs O(1) dirty checking without cloning megabytes of pixel or cell buffers:

```rust
pub type OfficeBridge = vibex_nsh_ui::NshBridge<Arc<OfficeUiSnapshot>, OfficeUiCommand>;
pub const OFFICE_FAST_CANVAS_COMPONENT: &str = "vibex-office-fast-canvas";
```

Core spatial state enums projected in `OfficeUiSnapshot`:
- `OfficeInteractionMode`: `Read` | `Review` | `Edit` (default `Edit`, resolved via `effective_interaction_mode()`).
- `OfficeDocxViewLayout`: `AdaptiveFlow` (default) | `PrintPages`.
- `OfficePptxViewLayout`: `SingleSlide` (default) | `SlideWall` | `Presentation`.
- `OfficeReviewFilter`: `All` (default) | `Proposals` | `Notes`.
- `OfficeDockPopover`: `None` | `DocxParagraphStyle` | `DocxTextFormat` | `DocxInsertHub` | `DocxInsertImage` | `DocxHyperlink` | `DocxFootnote` | `DocxPageSetup` | `DocxTableStyle` | `XlsxFillColor` | `XlsxNumberFormat` | `XlsxColumnFilter` | `XlsxDataOps` | `XlsxHyperlink` | `XlsxMultiSort` | `XlsxSplitColumns` | `XlsxComment` | `XlsxDataValidation` | `XlsxValidationPick` | `XlsxInsertChart` | `XlsxFreezePanes` | `XlsxConditionalFormatting` | `XlsxSheetOps` | `PptxInsertShape` | `PptxInsertImage` | `PptxInsertTable` | `PptxSlideLayout` | `PptxSlideBackground`.

### 3.3 Spatial Chrome & Per-Format Stage Contracts

1. **Slim `40 px` Three-Zone Header (`toolbar.rs`)**:
   - **Leading Zone**: Concentric **Unified Nav + Place-Jump Capsule** (`[ ◧ | Active Chapter / Sheet / Slide  01/10 ▾ ]`, enforcing `.overflow_hidden()` and single-line flex truncation so long CJK titles never collide with section counters, dynamically tracking the active heading preceding `snap.selection` in DOCX) paired with the **Sync / Access Pill** (`Synced` / `Unsaved · Save` / `Saving` / `Template` / `Read-only · Macro isolated` / `Read-only · Signed`). Never repeats a redundant giant bold filename already visible in the host tab bar.
   - **Center Zone**: Concentric **3-Mode Workflow Capsule** (`Read` · `Review` · `Edit`).
   - **Trailing Zone**: Format view action (`Present` / `Exit show` for PPTX; `Paper pages` / `Reading flow` for DOCX), `Search` toggle (`Cmd/Ctrl+F`), context-primary CTA (`New from template`, `Save macro-free copy`, `Export PDF`, `Export SVG`, or `Save as`), and `More` overflow menu (`Flush to disk now`, `Edit template source`, `Highlight form fields`, `Export PDF/Markdown/PNG`, `Save as`, `Verify lossless integrity`, `New Word/Excel/PowerPoint`, `Open in system app`).
2. **Floating Left Structural Island (`navigator.rs`, `204 px` wide, `12 px` inset, `14 px` radius)**:
   - **PPTX**: Displays real 16:9 rendered slide preview thumbnails (pre-hydrated up to 12 slides on Desktop and 8 on Mobile, with warm paper skeletons for unrendered tail slides), dimmed `eye_off` badges on hidden slides (`PptxSetSlideHidden`), `P` / `#N` / speaker-note corner markers, and a `+ Add slide` footer button in `Edit` mode.
   - **DOCX**: Filters `OfficeOutlinePage::items` to genuine structural nodes (`Heading` `H1–H6`, `Table`, `ContentControl`) rather than flooding the outline with body `Paragraph 1..N` rows (falling back to at most 18 clean text excerpts only when a document has zero headings or tables).
   - **XLSX / ODS**: Defaults to **closed** (`navigator_open = false` on initial open unless user-toggled) so spreadsheets open edge-to-edge; when toggled open (`[`), lists worksheets (`rows × cols`), charts, and defined names.
3. **Floating Right Review Stream Island (`review_drawer.rs`, `292 px` wide, `12 px` inset, `14 px` radius)**:
   - Houses the `All / Proposals / Notes` segment filter, an inline quick-pin note input scoped to `snap.human_selection_scope()`, `P1` AI proposal cards, `#1` anchored review note cards, and the `Send notes to chat (N)` batch dispatch footer. On compact viewports (`< 860 px` / Native Mobile), mounts inside `bottom_sheet_drawer`.
4. **Bottom Concentric Floating Capsules (`status_bar.rs`, `12 px` bottom inset, `PointerEvents::BoxNone`)**:
   - **Bottom-Left Capsule (XLSX / ODS)**: Concentric worksheet tab switcher (`[ Sheet1 | Sheet2 | ✎ | + | 🗑 ]`, supporting double-click or pencil-icon inline worksheet rename via `XlsxRenameSheet`) + live `Σ Sum · Avg · Cnt` multi-cell selection statistics readout.
   - **Bottom-Center Main Tool Pod**: Concentric outer pod (`13 px` radius) housing `9 px` inner `sub_well_bg` control groups that adapt dynamically across `(engine × effective_interaction_mode)`:
     - `Read`: Slide stepper + `Notes` / `Slide wall` / `Export slide PNG` (PPTX); `Reading flow` / `A4 pages` + `Find` / `Fields` (DOCX); `Find` + `Quote range` (XLSX); backdrop switcher (Metafile); plus trailing `AI assistant` trigger.
     - `Review`: `All (N) | Proposals (P) | Notes (C)` filter + `Pin note` + Review Island toggle + trailing `Send notes (C)` (when notes exist) or `AI review`.
     - `Edit`: `Undo / Redo` sub-well + format authoring sub-wells (`New slide`, `Text box`, `Shapes`, `Image`, `Table`, `Layout ▾`, `Backdrop ▾`, `Hide/Show slide`, `Duplicate`, `Move up/down`, `Delete`, `Notes`, `Slide wall`, `Export slide PNG` for PPTX; `Style ▾`, `B / I / U / S`, `Format ▾`, `• List`, `1. List`, `Insert ▾`, `Page ▾`, `Delete` for DOCX; `B / I / U / S`, `Painter`, `Style ▾`, `Conditional ▾`, `Border`, `Wrap`, `Format ▾`, `Merge`, `Filter ▾`, `Rows & Sort ▾`, `Data ▾`, `Freeze`, `Sheet ▾` for XLSX) + trailing `AI rewrite` / `AI polish` / `AI formula` trigger.
   - **Bottom-Right Scale & Font Capsule**: Dismissible status notice chip + `Fonts (N)` metric-substitution trigger + `[ −  100%  + ]` zoom stepper (clicking `%` resets to `100%`).
5. **Dual-Layout Persistent DOCX Stage (`docx_stage.rs`)**:
   - **`AdaptiveFlow` (`阅读流`, default)**: Persistent `Scroll` host wrapping a theme-adaptive centered `680 px` reading and editing column (auto-padding left/right when side floating islands are open) rendering structured `OfficeDocxFlowBlock` headings, aligned body paragraphs (`left` / `center` / `right` / `justify`), bulleted items, and multi-column editable tables (`OfficeDocxTableCell`) with multiline in-place editing (`input().multiline(true)` + blur auto-commit), table row insertion/deletion (`DocxAddTableRow` / `DocxDeleteTableRow`), `P` / `#N` badges, and `absolute()`-anchored zero-shift block action bars. Global paragraph indexing in `crates/office/src/docx.rs` mirrors `Document::paragraphs()` across table cells and `BlockSdt` with model-level fallback mutations for packages lacking `w14:paraId`. Automatically falls back to `PrintPages` for scan/image-only documents with empty `docx_blocks`.
   - **`PrintPages` (`A4 纸张`)**: Persistent `Scroll` host over paginated rasterized A4 paper cards with `OfficeHitBox` interactive overlays, `P` / `#N` badges, and Word Content Control form-fill highlighting (`Tab` / `Shift+Tab`).
6. **Persistent Full-Bleed XLSX Stage (`xlsx_grid.rs`)**:
   - Slim `30 px` sub-header combining the `A1` Name Box, `fx` Formula / Active Cell Editor (`Enter` commits & steps down, `Tab` commits & steps right), and trailing `Pin note` / `Quote` quick pills, followed by an optional chart jump strip when worksheet charts exist.
   - Persistent `nsh_base::data_table::DataTable` bound reactively to `Memo<Option<PreparedViewportGrid>>`, styled across all `DataTableStyles` parts (grid hairlines, `2 px` primary active-cell focus ring + wash, multi-cell `selection_fill` & `selection_outline`, and highlighted active column/row headers), synchronized with controlled `selection` (`map_anchor_to_table_selection`), and using `render_cell` to paint authored `bold`, `italic`, dark-mode-adapted pastel `fill_color` washes, `text_color`, right-aligned `tabular_nums` numbers, and `P` / `#N` corner badges.
   - Vertical (`on_visible_rows_change`) and horizontal (`on_visible_columns_change`) scroll windowing page `row_start` and `col_start` seamlessly while clamping every `ReadXlsxViewportRequest` through `vibex_core::clamp_xlsx_viewport_dimensions(row_count, col_count)` (`120 × 32 = 3,840 <= 4,000` on Desktop; `120 × 24 = 2,880 <= 4,000` on Mobile).
7. **Three-Layout Persistent PPTX Stage (`pptx_stage.rs`)**:
   - **`SingleSlide`**: Persistent `Scroll` stage with constant `42 px` top headroom (`0 px` jump on shape selection), centered 16:9 slide canvas, direct shape drag-move with snap-to-center / margin / sibling-edge alignment (`compute_shape_drag_snap` + crisp `1 px` guide hairlines) and interactive 8-handle resize (`on_pan_end` → `PptxTransformShape`), `Shift`/`Cmd`/`Ctrl`+click multi-shape selection with a floating **Align & Distribute Bar** (`Left`, `Center H`, `Right`, `Top`, `Center V`, `Bottom`, `Dist H`, `Dist V` → `PptxAlignShapes`), double-click coordinate-aligned multiline shape text editing, native table selection bar (`+Row`/`-Row`/`+Col`/`-Col`, `Edit cells` inline cell-grid editor via `PptxEditTableCell` & `PptxModifyTableStructure`), target-anchored floating object format bars (including bullets, line spacing `1.0×–2.0×`, opacity `100%–25%`, and quick canvas centering), and a width-aligned rounded **Floating Speaker Notes Card** below the slide.
   - **`SlideWall` (`分镜墙`)**: Persistent `Scroll` responsive visual storyboard grid of 16:9 slide cards with dimmed `Hidden` badges on hidden slides, `P` / `#N` badges, 1-click jump into `SingleSlide`, and a `+ Add slide` card in `Edit` mode.
   - **`Presentation` (`放映`)**: Full-stage distraction-free theater canvas (`#0B0E14` backdrop, top header and side/bottom chrome hidden; launched via `F5` from slide 1 or `Shift+F5` from current slide) that automatically skips hidden slides (`next_visible_presentation_slide`), with responsive viewport-adaptive slide sizing (**`Fit` (`适应`)** by default filling the theater cleanly, **`Fill` (`满屏`)** edge-to-edge mode, and **`50%–250%`** zoom stepper / `Ctrl/Cmd+Wheel` / trackpad pinch with automatic bidirectional scroll when magnified past the viewport), crisp `2.0×` active-slide rendering with next-slide pre-warming, floating vertically centered Left (`‹`) / Right (`›`) edge navigation controls, direct slide-click (`Shift+Click` or left edge zone for previous), debounced mouse-wheel and swipe page turns, presentation-scoped keyboard shortcuts (`Space`/`Enter`/`N`, `Shift+Space`/`Backspace`/`P`, `Home`/`End`, `F`, `0`/`+`/`-`, `S`), a floating concentric bottom HUD (`‹ 01/10 › · Fit | Fill | − 100% + · MM:SS · Notes · Exit show`), and a subtle bottom progress hairline.
8. **Persistent Metafile Vector Stage (`metafile_stage.rs`)**:
   - Displays standalone `.emf` / `.wmf` vector diagrams converted to script-free SVG inside a persistent `Scroll` zoomable stage with backdrop toggles (`Neutral` / `Light` / `Dark`) and 1-click `Export SVG` / `Export PNG`.

### 3.4 Baseline Direct User Editing Matrix (Guaranteed In-App Capabilities)

| Scope | Guaranteed Direct User Editing Capabilities in `vibex-office-ui` (`Edit` Mode) | Deferred to `Open in system app` (15% Heavy Authoring) |
| --- | --- | --- |
| **Shared Lifecycle** | Create blank `.docx`/`.xlsx`/`.pptx` or instantiate from `.dotx`/`.xltx`/`.potx` templates; official polychrome `vscode-icons:file-type-{word,excel,powerpoint}` marks across File Tree, Tabs, Quick Open, Inline `@file` chips, and Office header capsule; side-by-side split-screen display with any file (code, Markdown, PDF, Terminal, Browser, or Office); in-document Search (`Cmd/Ctrl+F`); symmetrical bidirectional Undo / Redo buttons (`[ ↶ | ↷ ]`) in both top header and bottom `Edit` pod (`Cmd/Ctrl+Z`, `Shift+Cmd/Ctrl+Z`, `Ctrl+Y`); Settings-driven `EditorAutosaveMode` (`Manual`, `AfterDelay`, `OnFocusChange`, plus `autosave_before_close` and tab dirty dot) + explicit lossless Save (`Cmd/Ctrl+S` / header pill) / Save as / Export PDF & Markdown; `Ctrl/Cmd + Wheel` & trackpad pinch zoom (`50%–300%`) + `Shift + Wheel` horizontal scroll; `Cmd/Ctrl+C` selection/TSV copy; pin `#N` review notes & batch-dispatch to chat | Password encryption / DRM setup, digital signature signing, print spooler page-setup wizards |
| **XLSX Spreadsheets** | Cell value & formula entry (`fx` bar + double-click / `F2` edit, `Enter` ↓, `Tab` →, `Del`/`Backspace` range clear) with live 484-function recalculation; bold/italic/underline/strikethrough (`Mod+B/I/U`), font size, text/fill color swatches, vertical alignment, fine-grained border presets (`all`/`outer`/`bottom`/`double_bottom`/`dashed_all`/`none`), clear formatting, Format Painter (`XlsxApplyFormat`), text wrap, number formats (`General`, decimal, integer, `¥`/`$` currency, `%`, ISO date); paste values only (`Shift+Mod+V`) & transpose paste; interactive row-header divider drag-resize & double-click AutoFit (`XlsxSetRowHeight`/`XlsxAutoFitRows`) plus column drag-resize & AutoFit; cell hyperlinks (`XlsxSetHyperlink`), cell comments (`XlsxSetCellComment`), and dropdown data validation lists with quick value picker (`XlsxSetDataValidation`); remove duplicates (`XlsxRemoveDuplicates`), multi-key sort (`XlsxSortRangeMulti`), and Text to Columns (`XlsxSplitTextToColumns`); merge/unmerge ranges; freeze panes; per-column value filter & hide/unhide rows/columns; conditional formatting; basic OOXML chart insertion (`column`/`bar`/`line`/`area`/`pie`, `XlsxInsertChart`); insert/delete rows/columns; add, rename, reorder, duplicate, tab-color (`XlsxSetSheetTabColor`) & delete worksheet tabs; 2D vertical + horizontal virtualized paging | PivotTable drag-and-drop builder, ChartEx authoring wizard, PowerQuery / external ODBC connections, VBA macros |
| **DOCX Documents** | Multiline in-place paragraph, heading & table-cell text editing (with blur auto-commit and non-`w14:paraId` document fallback) in `AdaptiveFlow` and `PrintPages`; live CJK/Latin word count, reading time, and page-setup/header/footer preview strips in `AdaptiveFlow`; paragraph styles (`Normal`, `Title`, `Heading 1–3`, `Quote`); paragraph run formatting (`Bold`, `Italic`, `Underline`, `Strikethrough`, text color, highlight color, font size, clear formatting), line spacing, indent/outdent, alignment (`Left`, `Center`, `Right`), and paragraph hyperlinks (`DocxSetParagraphHyperlink`); bullet/numbered list toggle & page breaks; insert & delete paragraphs/tables; inline images (`DocxInsertImage` from workspace-confined path or inline payload, proportional resize & delete via `DocxResizeImage`); table add/delete rows & columns, horizontal/vertical cell merge & split (`DocxMergeTableCells`/`DocxSplitTableCell`), and cell/row/table shading & border presets (`DocxStyleTableCell`); default header/footer text & `{PAGE}`/`{NUMPAGES}` page numbers (`DocxSetHeaderFooter`); footnotes & endnotes (`DocxAddFootnote`) with inline superscript markers and bottom reference section; page setup orientation (`Portrait`/`Landscape`), paper size (`A4`/`Letter`), and margin presets (`Normal`/`Narrow`/`Wide`, `DocxSetPageSetup`); fill Content Controls & toggle checkboxes (`Tab` / `Shift+Tab`); adopt proposals as native Word Tracked Changes | Mail merge wizards, equation/LaTeX visual builder, SmartArt diagram editor, multi-column DTP kerning, bibliography plugins |
| **PPTX Presentations** | Insert, duplicate, reorder, hide/unhide (`PptxSetSlideHidden`) & delete slides (from Left Storyboard Island, `SlideWall`, or bottom pod); slide layout switching (`PptxSetSlideLayout`, with 4 built-in standard layouts on blank decks) and solid background swatches (`PptxSetSlideBackground`); insert workspace/inline images (`PptxInsertImage`), native OOXML tables (`PptxInsertTable`, inline cell-grid editing via `PptxEditTableCell`, add/delete rows & columns via `PptxModifyTableStructure`), text boxes, connectors (`line`), and preset geometric shapes (`roundRect`, `rect`, `ellipse`, `rightArrow`, `diamond`, `star5`, `wedgeRoundRectCallout`); direct canvas shape drag-move with snap-to-center/margin/peer-edge smart guide hairlines, interactive 8-handle resize & `Arrow`/`Shift+Arrow` nudging (`PptxTransformShape`); `Shift`/`Cmd`/`Ctrl`+click multi-shape selection with floating Align & Distribute bar (`PptxAlignShapes`); target-anchored font-size stepper (`− / +`), bold/italic, bullets (`bullet`), line spacing (`1.0×–2.0×`), text color, shape fill, fill opacity (`100%–25%`), stroke border, 90° rotation, z-order step/front/back controls, double-click multiline shape text editing, and `Del`/button shape deletion; crisp `2.0×` single-slide PNG export (`Export slide PNG`); multiline speaker notes; `SlideWall` & `F5`/`Shift+F5` `Presentation` playback skipping hidden slides with viewport-adaptive `Fit`/`Fill`/`50%–250%` sizing, floating left/right edge arrows, click/wheel/swipe/keyboard page turning, live timer & collapsible speaker notes | Custom animation timeline & motion-path authoring, slide master/theme designer, embedded audio/video timeline trimming, 3D models |

---

## 4. Variant, Conflict & Honest Failure UX

1. **Templates (`.dotx`, `.xltx`, `.potx`) & Slideshows (`.ppsx`)**:
   - Opening a template defaults to template protection (`Template` / `模板保护` pill; effective mode `Read`): the primary header CTA reads **`New from template`** (`以此模板新建`), spawning an untitled editable `.docx`/`.xlsx`/`.pptx` session. Users who intentionally want to modify the template source select `Edit template source` (`编辑模板源文件`) from the `More` menu.
2. **Macro-Enabled (`.docm`, `.xlsm`, `.pptm`, etc.) & Digitally Signed Packages**:
   - Displays a clear status pill (`Read-only · Macro isolated` / `只读 · 宏隔离保护` or `Read-only · Signed` / `只读 · 已签名`), locks effective interaction mode to `Read`, and offers **`Save macro-free copy`** (`另存为无宏副本`) as the primary header CTA.
3. **Lossless `EditRefusal` Banner (Zero Silent Data Loss)**:
   - If an edit batch hits a construct that cannot be projected losslessly, `vibex-office-ui` surfaces a non-destructive banner naming the refusal code and reason with **`Pin as review note`** (`改存为批注`) and **`Open in system app`** (`系统打开`).
4. **External Disk Changes (`notify` integration & self-write `fs_revision` guard)**:
   - **Self-written saves**: `OfficeSurface::notify_disk_changed` probes on-disk `vibex_office::compute_path_fs_revision` off-thread and ignores any watcher event matching the session's current or recently saved `fs_revision` (`known_fs_revisions`), preventing self-saves from ever tearing down or reloading the open session.
   - **Genuine external edit on a clean session (`dirty == false`, zero pending proposals)**: Reloads silently in the background without flashing `OfficeContentPhase::Loading`, preserving the mounted NSH stage, active sheet/slide, and zoom.
   - **Genuine external edit on a dirty session or pending proposals**: Displays `External update` (`外部已更新`) and mounts a warning banner with **`Keep current changes`** (`保留当前修改`) and **`Reload from disk`** (`重新加载磁盘版本`).
5. **Transparent Font Substitution Indicator**:
   - When `font_substitutions` is non-empty, the bottom-right floating capsule renders **`Fonts (N)`** (`字体映射 (N)`); clicking opens an anchored popover listing `requested → metric-compatible fallback` run counts and `<VIBEX_HOME>/fonts/office/` pack instructions.

---

## 5. Trilingual Product Copy Lexicon & Keyboard Map

### 5.1 Canonical UI Copy (No Trailing Ellipses)

| Concept / Control | English (`en`) | Simplified Chinese (`zh-CN`) | Traditional Chinese (`zh-TW`) |
| --- | --- | --- | --- |
| Three workflow modes | `Read` / `Review` / `Edit` | `阅读` / `审阅` / `编辑` | `閱讀` / `審閱` / `編輯` |
| Sync & dirty status | `Synced` / `Auto-saved` / `Unsaved · Save` / `Autosave pending · Save` / `Saving` | `已同步` / `已自动保存` / `未保存 · 点击落盘` / `待自动保存 · 立即保存` / `正在保存` | `已同步` / `已自動儲存` / `未儲存 · 點擊落盤` / `待自動儲存 · 立即儲存` / `正在儲存` |
| DOCX view layouts | `Reading flow` / `A4 pages` | `阅读流` / `A4 纸张` | `閱讀流` / `A4 紙張` |
| PPTX view layouts | `Slide wall` / `Present` / `Exit show` | `分镜墙` / `放映` / `退出放映` | `分鏡牆` / `放映` / `結束放映` |
| Review island & filters | `Review stream` (`All` / `Proposals` / `Notes`) | `审阅流`（`全部` / `待审提案` / `批注`） | `審閱流`（`全部` / `待審提案` / `註解`） |
| Pin & batch-dispatch notes | `Pin note` / `Send notes to chat ({n})` | `添加批注` / `派发批注至会话 ({n})` | `新增註解` / `派發註解至對話 ({n})` |
| AI co-authoring triggers | `AI rewrite` / `AI polish` / `AI formula` / `AI assistant` | `AI 改写` / `AI 润色` / `AI 公式` / `AI 助手` | `AI 改寫` / `AI 潤飾` / `AI 公式` / `AI 助手` |
| Quote & stage proposal | `Quote to chat` / `Stage proposal` | `引用至会话` / `生成提案` | `引用至對話` / `產生提案` |
| Proposal decisions | `Adopt` / `Keep tracked` / `Return` | `采纳` / `存为修订` / `退回` | `採納` / `存為修訂` / `退回` |
| Template & macro exits | `New from template` / `Save macro-free copy` | `以此模板新建` / `另存为无宏副本` | `以此範本新建` / `另存為無巨集副本` |
| Macro isolation badge | `Read-only · Macro isolated` | `只读 · 宏隔离保护` | `唯讀 · 巨集隔離保護` |
| Font mapping popover | `Fonts ({n})` | `字体映射 ({n})` | `字型映射 ({n})` |
| Export & system handoff | `Export PDF` / `Export SVG` / `Open in system app` | `导出 PDF` / `导出 SVG` / `系统打开` | `匯出 PDF` / `匯出 SVG` / `系統開啟` |

### 5.2 Keyboard Shortcuts

| Shortcut (macOS / Win+Linux) | Scope | Behavior |
| --- | --- | --- |
| `Cmd+S` / `Ctrl+S` | Stage | Immediate lossless flush to disk (or opens `Save as` for untitled documents) |
| `Cmd+Z` / `Ctrl+Z` | Stage | Undo last local edit or last adopted proposal as one atomic step |
| `Shift+Cmd+Z` / `Ctrl+Y` | Stage | Redo |
| `Cmd+F` / `Ctrl+F` | Stage | Toggle in-document search bar |
| `Cmd+C` / `Ctrl+C` | Selection | Copy selected cell/multi-cell TSV range (XLSX) or selected paragraph/shape text (DOCX/PPTX) |
| `Shift+Cmd+V` / `Shift+Ctrl+V` | XLSX Selection | Paste clipboard tabular data as literal values only (`XlsxSetRangeValues`) |
| `F5` / `Shift+F5` | PPTX Stage | Launch fullscreen `Presentation` mode from slide 1 (`F5`) or current slide (`Shift+F5`) |
| `Space` / `Enter` / `N`, `Shift+Space` / `Backspace` / `P`, `Home` / `End` | PPTX Presentation | Step next slide, previous slide, or jump to first / last slide (in addition to `Arrow`, `PageUp`/`PageDown`, edge buttons, slide click, and debounced wheel/swipe) |
| `F`, `0`, `+`/`=`, `-`, `S` | PPTX Presentation | Toggle `Fit` ↔ `Fill`, reset to `Fit`, zoom presentation slide (`50%–250%`), or toggle collapsible speaker notes |
| `Cmd+=`, `Cmd+-`, `Cmd+0`, `Ctrl/Cmd+Wheel`, Pinch | Stage | Smooth zoom in/out (`50%–300%`), reset zoom to `100%` |
| `Shift+Wheel` | Stage | Horizontal scroll across XLSX columns, zoomed DOCX flow/pages, PPTX slides, and metafiles |
| `Alt+Q` | Selection | `Quote to chat` (inserts `@path#anchor` chip into active composer) |
| `[` / `]` | Stage | Toggle floating Left Structural Island / Right Review Stream Island |
| `F2` | Selection | Open multiline inline text editor (DOCX/PPTX) or `fx` cell editor (XLSX) in `Edit` mode |
| `Enter` / `Tab` | XLSX `fx` Editor | Commit cell input/formula and step down 1 row (`Enter`) or right 1 column (`Tab`) |
| `Delete` / `Backspace` | XLSX / PPTX Selection | Clear selected cell or range (`XlsxClearRange`) or delete selected slide shape (`PptxDeleteShape`) |
| `Arrow` / `Shift+Arrow` | PPTX Shape / Show | Nudge selected slide shape by `1 pt` (`Shift`: `10 pt`) in `Edit` mode, or step slides in `Presentation` |
| `PageUp` / `PageDown` | PPTX Stage | Step to previous / next slide without losing stage focus |
| `Tab` / `Shift+Tab` | DOCX Form | Step forward / backward across Word Content Control fields |
| `Esc` | Global LIFO | Dismiss topmost menu, dock popover, AI/note popover, sheet rename input, inline editor, `Presentation` mode, Find bar, selection, or Review Island |

---

## 6. Surface Verification & Quality Gates

1. **Automated Theme & Static Hygiene (`pnpm check:desktop-ui`)**:
   - All 36 built-in light and dark themes must satisfy WCAG 2.x contrast (`>= 4.5:1` text, `>= 3.0:1` status/revision indicators), zero trailing ellipses on commands, and zero unapproved color literals across all Rust UI files.
2. **Engine, Viewport Budget & UI Unit Tests (`cargo test -p vibex-office -p vibex-office-ui --locked`)**:
   - Verifies `clamp_xlsx_viewport_dimensions` (`<= 4,000` cells), client-side `compute_viewport_selection_stats` and `map_anchor_to_table_selection`, `StageMountKey` persistence across snapshot revisions, `OfficeDocxFlowBlock` global paragraph/table-cell indexing and non-`w14:paraId` model fallback mutations, `XlsxClearRange` formula recalculation, style/shape/sheet edit round-trips, `effective_interaction_mode()` read-only downgrades, `PtrEqArc` O(1) snapshot equality, and light/dark `OfficeTheme` token resolution.
3. **Offline Deterministic Replay (`VIBEX_FAKE_AGENT=1` & `VIBEX_UI_DRIVER`)**:
   - Exercises `/office-proposal`, 3-mode switching (`Read` / `Review` / `Edit`), floating islands, bottom tool pods, and `Bot Live Stage` integration across `1280x820` and compact `< 860 px` viewports in both Light and Dark appearances.
4. **Mobile Host Contract (`pnpm check:mobile-native`)**:
   - Verifies `crates/vibex-office-ui` and `apps/mobile/src/office_viewer.rs` compile cleanly (`cargo clippy -p vibex-mobile --locked -- -D warnings`) with `compact_mode: true` layout, clamped XLSX viewports, and bottom-sheet review stream support.
