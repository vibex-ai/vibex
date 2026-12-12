# Desktop Surfaces

This specification covers the GPUI desktop preview, file tree, code workbench,
Markdown, terminal grid, PDF, and Office content surfaces.

Backend worker/controller limits, PDFium worker soak matrices, and Office
ZIP/XML limits live in [Native Content](../runtime/native-content.md).

## Preview Components

Generated result previews are part of the coding workflow, not a separate office
suite. Desktop preview UI supports:

- Markdown, code/text, HTML, image, diff, logs, test reports, and common binary
  file summaries.
- Source/preview toggles where both representations matter.
- Multi-tab preview state on desktop.
- Snapshot/version history when the backend exposes it.
- Open in system app, download, copy path/content, and request-Agent-edit
  actions.

### Markdown Table Scrolling

When a Markdown table is wider than its viewport, keep a persistent
`ScrollHandle` for that table node and attach the overflow container and visible
horizontal scrollbar to the same handle. A predominantly vertical wheel gesture
over the table must move that handle horizontally and stop propagation while the
table has horizontal overflow, including at either horizontal edge. This
prevents the table and its scrollable page or timeline ancestor from moving at
the same time. If the table has no horizontal overflow, leave the event
unconsumed so normal page scrolling still works.

Cover this behavior with a real GPUI layout test: place a wide table inside a
parent with a non-zero vertical scroll range, dispatch a vertical
`ScrollWheelEvent` over a laid-out table cell, then assert that the table's x
offset changed and the parent's y offset remained zero.

### Editor Selection Under Overlays

The kit's editor paints its selection only while its own focus handle is
focused, so any surface that takes focus — the right-click context menu, a
dialog, a select — opens over text that no longer looks selected. The workbench
mirrors the range into a `TextDecoration` background in the selection colour for
as long as the editor is unfocused
(`CodeWorkbench::sync_editor_selection_mirror`), and clears it on focus so the
real highlight takes over. Do not "fix" this by refocusing the editor under an
open menu: the menu owns the keyboard while it is open, and refocusing would
send typing and Escape into the document.

Cover it with a GPUI test that activates the window first — an inactive window
strips the focus paths out of its focus events, so a blur would never be
delivered — then focuses the editor with a selection, blurs the window, and
asserts the mirrored range appears and clears again on focus.

### Empty States

Empty-state cards rendered inside right rails, preview tabs, file panels, Git
panels, and other resizable workbench panes must size against the available pane
width, not their content's intrinsic minimum width. Size the card/container with
full-width shrinkable bounds (`.w_full().min_w_0()`) and normal text wrapping on
title and description. Otherwise narrow panes can collapse Chinese or long
unspaced copy into one-character-wide vertical columns.

### Diff Views

Diff line highlighting must define readable foreground colors for both light and
dark themes through semantic theme tokens. Never use light-on-light foreground
tokens; in light theme, added/deleted/hunk text uses darker foregrounds while
the background carries the status tint.

Diff summary counts must come from the same line-level edit script used to
render the preview. Do not treat everything between a shared prefix and suffix
as changed: separate edits with unchanged lines between them would inflate both
the added and removed counts. Preview context and truncation may bound rendered
rows, but must not change the full edit-script totals.

A height-capped GPUI diff must resolve that cap into a definite scroll viewport.
Give the stateful node that tracks the persistent `ScrollHandle` an explicit
bounded size, use GPUI overflow on that node, and attach both-axis scrollbars to
the same handle. Content-sized descendants inside an ancestor with only a
maximum height are not sufficient evidence that vertical wheel scrolling works.

When that diff viewport is nested inside a scrollable timeline, attach an
`on_scroll_wheel` handler to the same stateful node and call
`cx.stop_propagation()` unconditionally. GPUI applies the viewport's overflow
scroll before bubble listeners run, so the diff still moves while the timeline
does not. Leaving the event unconsumed makes both scroll handles move; consuming
it only when the diff is away from an edge introduces unwanted scroll chaining
at the first or last row.

Cover both axes with a real GPUI layout test: render content taller and wider
than the viewport inside a parent with a non-zero scroll range, dispatch
vertical and horizontal `ScrollWheelEvent` values inside the diff, and assert
the diff handle offsets, the parent offset remaining zero, and a late row's
changed bounds for the vertical path. Compile-only checks and source-string
assertions do not exercise GPUI layout, wheel routing, or event propagation.

### GPUI File Tree Menus, Icons, and Inline Editing

Desktop file trees keep file icon shape and file-type color in one descriptor
map keyed by filename or extension (`assets::file_icon` / `file_icon_descriptor`)
so file trees and timeline badges never drift. Keep Git status, selected state,
and ignored state readable as separate row/text signals; file-type color must
never become the only status signal.

`CodeRightRail` owns the context target and the name input. The file tree has
one context-menu trigger. Capture the right press from the tree to the row and
then the compact-directory segment, so the most specific path wins before the
menu's deferred builder runs. Do not nest row and empty-space popup triggers:
two menus for one press can cover each other, making the first command act on
the workspace root and leaving the other popup visible afterward. Cover the
first press with a real pointer test.

The open menu snapshots its target. `file_context_target` retains the popup's
entity id and target path until `DismissEvent`, so the row keeps its full-row
selection frame after the pointer moves into the menu. Ignore dismissal from a
previous popup after a new target has opened. Copy paths, clipboard commands,
rename, and delete must all use that same snapshot; the delete menu label is
simply `Delete`, with the affected path shown in the confirmation.

Creating an entry expands the target directory, inserts the blank input directly
beneath it, scrolls it into view, and focuses it after the menu closes.
Selecting a compact directory segment first exposes the correct parent for
insertion. Enter or blur submits a nonempty name; empty blur and Escape cancel
without a mutation. Rename shares the retained input, and clicking it must not
focus its containing directory row. Finishing or canceling restores tree focus
only while the input owns focus; a blur keeps the user's new focus destination.
Validation appears beneath the input and wraps within the pane.

Keep the input and action until `FileMutationFinished` arrives. A submitting
input is read-only, so Enter followed by blur cannot submit twice or lose the
draft. A failed mutation restores editing with the name and error intact.
Completion and UI state are fenced by the workspace generation; switching
workspaces clears the draft, context target, and file clipboard.

`code_workbench::file_panel_tests` exercises first-click copy/cut,
current-target clipboard values, compact-segment targets, menu dismissal,
name-input focus, cancellation, and native file mutations. Rendering or
compilation alone does not prove the event ordering.

## GPUI Native Content Surfaces

### Scope / Trigger

- Trigger: GPUI adds or changes the Terminal, PDF, or Office content surfaces,
  or the shared `ContentSurfaceLifecycle` they compose through.

### Signatures

```text
vibex-desktop --native-content-contract <output.json>
vibex-desktop --native-content-workbench [output.json]

native-content-run.v1 -> {
  status,
  terminal { ptyCreated, rawByteSnapshots, imeCapableInput,
             commandSubmitted, commandMarkerObserved, frameRows,
             frameColumns, ingestedBytes, terminalOutputStored },
  privacy,
  limitations[]
}
```

### Contracts

- `vibex-terminal::TerminalManager` remains the PTY owner. GPUI consumes bounded
  raw snapshots and must not create a second terminal/session persistence
  domain.
- Run and contract reports store booleans and bounded counts only. They must not
  contain the PTY command/output marker, URL, PDF text, Office text, private
  paths, clipboard data, or user content.
- A report proves only the slice it covers; behavior not covered by an owned
  protocol stays an explicit limitation, never an inferred pass.
- Shared `ContentSurfaceLifecycle` owns focus state in addition to visibility:
  opening an overlay clears focus and sets `focus_return_pending()`; only a
  current-generation `focus_entered` clears that pending state. Close, crash,
  failure, deactivation, and a newer activation clear focus. Same-generation
  callbacks after `Closed` are ignored.

### Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Report contains marker text, URL, or content fields | Redaction validation fails. |
| Window close leaves the process alive or reports a panic | Clean-close contract fails. |
| Overlay closes without focus returning to the current surface | Focus contract fails; `focus_return_pending()` must remain observable until a current-generation focus event. |
| Same-generation callback arrives after close | Ignore it and keep the surface `Closed`; it must not restore visibility or focus. |

### Good / Bad Cases

- Good: one sanitized command flows through IME-capable input, raw PTY snapshots
  observe its marker, close exits zero, and the report retains no output text.
- Bad: create a second terminal persistence domain, or log PTY output, user
  content, or private paths in a run report.

### Tests Required

- `cargo test -p vibex-content -p vibex-terminal -p vibex-desktop --locked`
  covers switch fencing (seven bounded switches, stale/close callback handling),
  overlay focus return (`focus_return_pending()`), latest bounds preservation,
  crash recovery, one final visible/focused surface, and zero Web allocations.

### Wrong vs Correct

```text
Wrong: GPUI keeps its own PTY/session store, or a report collects command output.
Correct: TerminalManager owns PTYs -> GPUI consumes bounded raw snapshots ->
         reports store booleans and counts only.
```

## GPUI Terminal Grid Painting

### Scope / Trigger

- Trigger: the terminal surface's grid rendering, its repaint cost, or its
  pointer mapping changes.
- Ownership boundary: `TerminalFrameCache` owns the cells, `TerminalSurface`
  owns the element tree and the pointer state.

### Signatures

```text
shape_terminal_grid(&Entity<TerminalSurface>, &mut Window, &mut App) -> TerminalGridLayout
paint_terminal_grid(Bounds<Pixels>, &TerminalGridLayout, &Entity<TerminalSurface>, &mut Window, &mut App)
cell_at_position(Point<Pixels>) -> Option<TerminalGridPoint>
```

### Contracts

- The grid is exactly one GPUI element. Cells are never one element each: a
  20 x 100 grid built as per-cell divs with formatted ids and three mouse
  listeners each cost about 240 ms per draw in a debug build, and every terminal
  notify (16 ms output poll, 500 ms cursor blink) paid it again for the whole
  window.
- Prepaint shapes one `ShapedLine` per row and records each column's byte
  offset; paint draws backgrounds, glyphs, decorations, and the cursor by hand.
- Paint each glyph at its cell origin plus the shaped offset inside that cell.
  The mono font advance is not the cell width (8.0 px at a 13 px code font
  against a measured 7.8 px advance), so painting a whole shaped row at the
  font's own advance drifts the columns.
- Blank, spacer, and hidden cells stay out of the shaped text; the byte-offset
  table keeps every glyph mapped to its own column.
- Pointer handlers live on the grid container, not on cells. The `on_prepaint`
  bounds are the container's content box, which is already the cell origin: do
  not add or subtract padding when converting a pointer position into a cell.
- A block cursor inverts its cell's colors; beam, underline, and hollow-block
  cursors are quads. Selection and underline/strikethrough runs stay per-cell
  data and merge into one quad per run.

### Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Terminal open and idle, output poll, or cursor blink | Grid painting stays inside the frame budget. |
| Pointer inside a cell | That cell, never its neighbour, receives selection or mouse reporting. |
| Pointer outside the cell area | Ignored; no clamped selection. |
| Shaped row omits blank cells | Glyph-to-column mapping is unchanged. |

### Good / Bad Cases

- Good: one element per grid, one shaped line per row, glyphs snapped to cell
  origins.
- Bad: per-cell divs with `format!("terminal-cell-{row}-{column}")` ids and
  mouse listeners, or painting a shaped row at the font's own advance.

### Tests Required

- `cargo test -p vibex-desktop --lib terminal_surface::` covers glyph-to-column
  mapping, painted background/decoration/cursor geometry, and pointer-to-cell
  mapping including drag selection.

### Wrong vs Correct

```text
Wrong: (0..rows).map(|row| h_flex().children((0..columns).map(render_cell)))
Correct: one canvas -> shape rows in prepaint -> paint quads and glyphs per cell
```

## GPUI PDF Surface

Controller/worker limits, PDFium preflight bounds, worker crash/timeout
supervision, and soak budgets are defined in
[Native Content](../runtime/native-content.md). This section defines the desktop
UI contract that mounts `PdfSurface`.

### Scope / Trigger

- Trigger: GPUI renders a local PDF through `PdfSurface` inside the Native
  Content workbench or the standalone PDF workbench.

### Signatures

```text
PdfSurface::new(libraryPath, initialDocument?, output?, window, cx)
vibex-desktop --native-content-pdf-workbench \
  <pdfium-library> <fixture.pdf> [output.json]

pdf-surface-run.v1 -> {
  status: "ready" | "error",
  pageCount, currentPage, targetWidth, renderedPageIndexes,
  zoomMode, controls, resources, lastWorkerResources, workerProcesses, uiImages,
  error?: { code, retryAvailable, explicitSystemOpenAvailable },
  privacy, limitations[]
}
```

### Contracts

- Foreground owns only UI state and bounded `RenderImage` handles; PDFium
  binding and RGBA decoding stay isolated in the supervised background worker
  ([Native Content](../runtime/native-content.md)).
- A newer page/zoom/resize request increments a UI request generation, cancels
  the previous token, and replaces the single pending render. A stale worker
  cannot publish old bitmaps or state.
- Use a virtual page list for up to 10,000 metadata rows. Never instantiate
  10,000 page images or buttons eagerly. The document viewport paints only the
  selected current page; overscan bitmaps remain warm in the bounded image set
  rather than becoming sibling pages whose async scroll position can disagree
  with the selected page.
- GPUI image copies are separately capped at 3 pages / 72 MiB and prioritize the
  current page. Fit/zoom target width is clamped to 64–2,048 pixels.
- The page-list and document columns have explicit full-height constraints
  inside their horizontal flex parent. Fit-width observes the `PdfSurface`
  element's allocated bounds through `on_prepaint`, not `window.viewport_size()`,
  then debounces 120 ms before rerendering. Replacing the debounce task cancels
  the previous one.
- Physical readiness requires ready phase, no active worker, no resize task, no
  pending render, and a target width matching the latest allocated surface
  bounds.
- UI states are explicit: empty, loading, ready, rendering, typed error, and
  closed. Controls cover virtual page list, scroll viewport, previous/next,
  50–200% zoom, fit width, retry, close, file picker, and explicit system open.
- Close and drop cancel active work and clear metadata and UI image handles.
- System-open targets are validated as existing `.pdf` files and passed as
  process arguments, never shell text; reap the opener child off the foreground
  thread.
- Linux package discovery checks the reviewed `usr/lib/vibex-desktop/pdfium`
  resource; macOS/Windows candidates remain source-compatible.
- Ready and error JSON reports store counts, budgets, booleans, error codes, and
  limitations only — never paths, PDF text, passwords, or page pixels.

### Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| PDFium resource cannot be discovered/bound | Typed `pdfium_*` error plus explicit system-open option. |
| Selected path is missing or not exact `.pdf` | `pdf_path_missing` / `pdf_path_extension_invalid`. |
| New request arrives during render | Cancel old token, keep only latest pending request, reject stale publish. |
| GPUI image copies exceed 3 pages / 72 MiB | Drop overscan by priority; current page must remain or return `pdf_ui_image_budget_exceeded`. |
| Resize changes fit target | 120 ms debounced rerender; no identical-width work. |
| Embedded columns have no full-height constraint, or fit uses whole-window width | Surface contract fails (renders blank/cropped in splits); do not accept model counts alone. |
| Selected page and visible page differ after navigation | State contract fails even when `currentPage` changed. |
| Corrupt/encrypted/oversized/worker failure | Typed error state with Retry and explicit System open, zero resident UI image bytes, and no password/content leakage. |
| Close succeeds | Closed state, no metadata, active worker, or retained UI images. |

### Tests Required

- Unit-test fit/percentage width bounds, exact `.pdf` extension policy,
  RGBA-to-BGRA conversion, UI image current-page priority, and resource metrics.
- Linux smoke runs exercise the standalone PDF workbench with the deterministic
  fixtures and assert exact typed codes, recovery controls, image budgets,
  privacy, and zero resident bytes on error/close.

### Wrong vs Correct

```rust
// Wrong: synchronous foreground render, whole-window width in a split, unbounded images.
let pages = controller.render_viewport(...)?;
self.viewport_width = f32::from(window.viewport_size().width);
self.images.extend(pages.into_iter().map(to_render_image));

// Correct: background supervised worker, element-bounds fit width, current-page viewport.
let worker = cx.background_spawn(async move {
    run_isolated_pdf_request(
        &library, &document, generation, page, width,
        PDF_WORKER_TIMEOUT, &cancellation, PdfWorkerFaultMode::None,
    )
});
// Publish bounded pages only after child reap and generation validation.
// Observe surface element bounds in on_prepaint, debounce Fit width, paint only current_page.
```

## GPUI Code Workbench Bounded & Wrapping Lists And Cross-Layer Types

### Scope / Trigger

- Trigger: GPUI renders Files, Git Changes, Git History, or diff rows from a
  model whose total row count can exceed the visible viewport.
- Trigger: Preview persists a horizontal/vertical split that must remain usable
  at the 360 x 620 minimum viewport.
- Trigger: a Rust file DTO adds a leaf enum or value object consumed through the
  shared Backend contract.

### Signatures

```text
bounded_uniform_range(requested, total, limit) -> Range<usize>
uniform_list(id, row_count, render_range).track_scroll(&state).size_full()
list(PatchListState.list, render_row).size_full()
diff_row_height(code_font_size: u16) -> f32   // floored by DIFF_ROW_MIN_HEIGHT (22.0)
let compact = f32::from(window.viewport_size().width) < 760.0;

FileReadResponse.encoding -> FileEncoding
FileReadResponse.line_ending -> FileLineEnding
crates/core/src/file.rs -> vibex-backend -> GPUI
```

### Contracts

- The model owns complete row identity and ordering. Files, Git Changes, and Git
  History request only the visible `uniform_list` range, clamp it through
  `bounded_uniform_range`, and prepare detail only for that bounded window plus
  bounded overscan.
- Every scrolling `uniform_list` must both track its `UniformListScrollHandle`
  and call `.size_full()`. Without an explicit full size, GPUI may give the list
  an intrinsic zero/small height and render a blank pane even when the row
  callback is correct.
- Diff and commit-patch rows must wrap content at the available pane width, so
  they use GPUI's variable-height `list` with a persistent per-tab `ListState`;
  a `uniform_list` measures one row and will overlap or clip wrapped rows. Seed
  the variable list with `diff_row_height(code_font_size)` (floored at
  `DIFF_ROW_MIN_HEIGHT`), render one model row per callback, reset it when the
  patch revision changes, reconcile its item count after commit-file
  collapse/expand, and preserve focused-file scrolling.
- Any row that reveals a variable-height panel of its own — a disclosure, an
  inline editor, an expanded trace — goes through GPUI's variable-height `list`
  with a `ListState` the view keeps, never `v_virtual_list`. `v_virtual_list`
  places rows by the heights it is handed and never measures them, so a constant
  row height plus a constant panel height is the only thing it can express, and
  the panel's real height varies with the pane width, the locale, and how its
  chips wrap. When the real panel is taller than the budget, the rows after it
  are placed inside it and their text and controls paint over its fields. Size
  the container to a definite height (`flex_1().min_h_0()` inside a fixed page),
  reconcile the list when the row set changes, and re-measure the rows when the
  open panel changes.
- Files, Git Changes, Git History, working-tree diff, and commit patch remain
  independently identified virtual surfaces. Their render callbacks must not
  materialize the full model as `.children(...)`; the variable patch list
  measures visible rows plus bounded pixel overdraw, initial diff model work
  remains capped at 500 rows, and any eager fallback remains at or below 5,000
  rows.
- Responsive layout is a render projection. Below 760 logical pixels
  (`f32::from(window.viewport_size().width) < 760.0`), a persisted horizontal
  Preview split renders vertically; the reducer and persisted `SplitDirection`
  remain horizontal so widening the window restores the user's chosen layout.
- `crates/core` owns every public protocol leaf type, including `FileEncoding`
  and `FileLineEnding`; Backend traits and GPUI consumers import those types
  directly instead of defining parallel enums.

### Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Requested virtual range exceeds the eager bound | Clamp the returned range; never allocate all rows. |
| A tracked `uniform_list` omits `.size_full()` | Source contract test fails. |
| A wrapping patch row is rendered in `uniform_list` or keeps a fixed height | Source contract test fails; use the per-tab variable-height list with `min_h(px(diff_row_height))`. |
| A row's disclosure or inline editor is placed by a constant height in `v_virtual_list` | Source contract test fails; use a measured `list` and re-measure when it opens or closes. |
| Patch width, revision, or visible row count changes | Remeasure/reset the `ListState` without materializing the full patch; focused-file navigation still reaches the requested row. |
| 360 px viewport renders a persisted horizontal split | Render panes vertically (`width < 760.0`) without mutating persisted direction. |
| A Backend or GPUI layer redefines a Rust protocol leaf type | Rust compilation or protocol tests fail; import the canonical `crates/core` type. |

### Good / Base / Bad Cases

- Good: a 100,000-row tree and 20,000-row diff keep complete model state while
  GPUI renders only visible items in full-height list viewports; long diff
  content wraps and increases only its own row height.
- Good: a horizontal desktop split stacks below 760 px and returns to horizontal
  after resize because persistence was not rewritten.
- Base: a small list uses the same virtual path; no special eager renderer is
  needed.
- Bad: keep patch rows at a fixed height after enabling wrapping, persist
  `Vertical` when the window narrows, omit `.size_full()`, or redefine a
  `crates/core` leaf enum inside a UI layer.

### Tests Required

- Model tests assert exact deep ranges, stable row ids, 100,000 tree rows,
  20,000 diff rows, 500-row initial diff, cache bounds, and stale generation
  rejection.
- GPUI tests/source contracts assert three `uniform_list` calls with three
  bounded ranges/full-size tracked handles, one variable-height patch-list
  helper shared by working-tree and commit previews, `diff_row_height` scaling
  with `DIFF_ROW_MIN_HEIGHT` floor, wrapping diff text, and both desktop and
  360 x 620 layouts.

### Wrong vs Correct

#### Wrong

```rust
uniform_list("diff", rows.len(), render_wrapping_rows).track_scroll(&scroll)
fn render_diff_row(row: PreparedDiffRow, diff_row_height: f32) -> impl IntoElement {
    h_flex()
        .h(px(diff_row_height))
        .child(div().whitespace_normal().child(row.row.content))
}
self.preview.direction = SplitDirection::Vertical; // narrow-window side effect
```

#### Correct

```rust
list(patch_state.list.clone(), render_one_wrapping_row).size_full();
fn render_diff_row(row: PreparedDiffRow, diff_row_height: f32) -> impl IntoElement {
    h_flex()
        .min_h(px(diff_row_height))
        .child(div().min_w_0().flex_1().whitespace_normal().child(row.row.content))
}
let compact = f32::from(window.viewport_size().width) < 760.0;
let rendered_direction = if compact {
    SplitDirection::Vertical
} else {
    self.preview.direction
};
```

## Markdown Rendered By The Component Text View

### Scope / Trigger

- Trigger: anything that changes how Markdown reaches a screen in `apps/desktop`
  — timeline answers, reasoning rows, plan rows, user message bodies, file
  previews, release notes — or that changes the shared projections in
  `crates/vibex-ui/src/markdown.rs` or the code workbench's image/link
  resolution.
- The desktop renderer is `gpui-component`'s text view
  (`gpui_base::text::TextView`, exposed as `gpui_component::text::TextView`).
  Vibex owns no desktop Markdown renderer, no Markdown block model, and no
  Markdown parser: parsing belongs to the `markdown` crate the component parses
  with, and layout, selection, code highlighting, tables, and images belong to
  the text view.

### Signatures

```text
vibex_ui::markdown::plain_text(&str) -> String
vibex_ui::markdown::resources(&str) -> Vec<MarkdownResource>
vibex_ui::markdown::resolve_workspace_path(base_path, source) -> Option<String>
vibex_ui::markdown::base_path_for_file(path) -> String
vibex_ui::markdown::escape_markdown_literal(&str) -> String
vibex_ui::markdown::utf8_prefix(&str, max_bytes) -> &str

apps/desktop: markdown_text_state(id, &Arc<str>, search, cx) -> Entity<TextViewState>
apps/desktop: markdown_text_view(&Entity<TextViewState>, MarkdownPresentation, cx, on_link_click) -> TextView
apps/desktop: CodeWorkbench::markdown_preview_state(path, &Arc<str>, cx) -> Entity<TextViewState>
apps/desktop: agent_markdown_summary(&str) -> (String, Vec<String>)
apps/desktop: agent_markdown_preview_path(source, resolved, workspace_root) -> Option<String>
apps/desktop: markdown::data_url_image(&str) -> Option<Arc<Image>>

gpui_base::text::TextView::markdown(ElementId, source) -> TextView
gpui_base::text::TextView::scrollable(bool) -> TextView
gpui_base::text::TextView::image_source(resolver) -> TextView
gpui_base::text::TextView::on_link_click(handler) -> TextView
gpui_base::text::TextViewState::set_text(&str, cx)
gpui_base::text::TextViewState::rendered_text() -> RenderedText
gpui_base::text::TextViewState::list_state() -> &ListState
gpui_base::text::TextViewState::set_range_highlights(highlights, cx) -> Result<(), RangeHighlightError>
```

### Contracts

- One renderer: every desktop surface renders with the component text view. A
  surface may choose a presentation style, an image resolver, and a link
  handler; it must not parse Markdown itself. Neither `apps/desktop` nor
  `crates/vibex-ui` may reintroduce a Markdown block/inline model or a
  hand-written block renderer.
- Reading a document for something other than painting it goes through the
  shared projections in `vibex_ui::markdown`, which read the same `markdown`
  crate the text view parses with. `plain_text` is the reading-order text
  previews, labels, and search excerpts use; `resources` is the destination list
  a preview preloads.
- Streaming is the text view's: the desktop keeps one `Entity<TextViewState>`
  per surface id in `VibexWorkbench::markdown_text_states`, hands it the source
  only when the source actually changed (pointer- or value-equal sources are
  skipped), and lets the component parse, append, and lay out. A surface that
  scrolls away keeps its parse; the map is bounded at `MARKDOWN_TEXT_STATE_LIMIT`
  and cleared with the other per-session caches.
- A surface whose document can be a whole file — the code workbench's Markdown
  preview — gives the text view a definite height and lets it scroll the
  document itself (`TextView::scrollable(true)`), which lays out and paints only
  the blocks on screen. A fit-content text view lays out and paints every block
  of the document on every frame: a 129 KB file (~368 blocks) cost ~47 ms a
  frame in a debug build and dropped the frame rate to single digits in a
  release one. The preview keeps one retained `Entity<TextViewState>` per path
  in `CodeWorkbench::markdown_previews` (bounded at
  `MARKDOWN_PREVIEW_STATE_LIMIT`, pruned with `presentations`), so the parse,
  the selection, and the scroll offset survive a tab switch, and it hands the
  state a source only when that source changed. Timeline rows keep the
  fit-content view: a row has no definite height to virtualize inside, and the
  timeline's own list bounds how many of them paint.
- A file preview is fed its source in chunks, not in one piece: the text view
  measures every block it is handed, so a whole file in one `set_text` costs one
  frame proportional to the document (a 129 KB file measured ~20–58 ms of
  first-layout work in a debug build — the hitch on open, and a freeze on a file
  of hundreds of kilobytes). `CodeWorkbench::feed_markdown_preview` appends
  `MARKDOWN_PREVIEW_CHUNK_BYTES` at a time through `TextViewState::push_str`,
  whose append path measures only the blocks the append added, and only once the
  previous chunk reached the list — which is what keeps the measured blocks
  measured. It is driven from the frame that renders the preview, so the pace is
  the parse's; a chunk that never adds a block is pushed anyway after
  `MARKDOWN_PREVIEW_CHUNK_MAX_WAIT_FRAMES`. The first chunk is the source's
  prefix, so the top of the document is on screen from the first frame.
- A file's preview does not wait for its resource scan: `start_markdown_scan`
  publishes the source (`publish_markdown_source`) before it parses the same
  bytes a second time to find images and links, and the scan's completion updates
  only those destinations, so the preview's parse and the scan run at once. The
  completion must keep the source `Arc<str>` the preview already holds — handing
  over a fresh `Arc` of equal bytes makes the preview re-feed a document that
  did not change (content equality is the fallback) and drops the reader's
  position.
- Find-bar highlighting indexes the rendered text, not the source:
  `refresh_markdown_search_highlights` searches `TextViewState::rendered_text()`
  and paints hits with `set_range_highlights`, driven by a parse observer so a
  document that lands after the query still highlights. Setting highlights must
  be skipped when the rendered revision did not change, or the observer and the
  repaint it causes would keep each other awake. Closing the conversation's find
  bar drops the query and the surface's `searched` bookkeeping in the same step,
  so the refresh has to clear range highlights whenever the query is gone
  instead of asking `searched` whether there was a search — otherwise the tints
  from the last painted frame outlive the bar.
- A rendered file preview has a find bar of its own, and find follows focus
  there as it does for the editor and the browser: `focused_markdown_preview`
  answers the chord while the preview's text view — or the source editor the tab
  keeps behind the rendered document — holds the keyboard, and
  `CodeWorkbench::focused_editor` declines for a path whose tab is showing its
  preview, so the hidden editor cannot open a find panel behind a document
  nobody can see. That declination must key on the tab *actually drawing* the
  rendered document — `markdown_preview_showing` therefore requires a
  `FilePresentation::Markdown` for the path, the same condition
  `render_file_content` uses to choose the preview over the editor. Testing only
  "not editing Markdown" and "tab is active" made every active source file look
  like a rendered preview, so a plain editor's Ctrl+F was filtered out and did
  nothing; `the_find_chord_reaches_a_plain_source_editor` pins that case. The
  bar renders under the preview header, searches the rendered text through the
  shared `session_search_match_ranges`, steps with Enter/Shift+Enter and the
  arrows, reveals the current hit with `reveal_range`, and clears its highlights
  when it closes. Its hits are the workbench's own state (`MarkdownFindState`),
  not the conversation's: the session's find bar searches messages, never the
  file on screen.
- The source editor's find bar is the workbench's too (`EditorFindState` in
  `apps/desktop/src/code_workbench.rs`), never the kit's built-in panel. Even on
  the current `gpui-base 0.13.0` + `gpui-component 0.13.0` pair, the workbench
  keeps `.searchable(false)` and owns its own find/replace bar (originally
  introduced to avoid an upstream echo-guard bug without vendoring or patching
  the crate per [Rust Dependencies](../runtime/rust-dependencies.md)). Keep all
  of these in step:
  - `ensure_editor_binding` sets `.searchable(false)`. That is what stops the
    kit mounting its panel; `set_search_query`, `next_search_match`, and
    `replace_current_search_match` still drive the engine through its documented
    custom-search path.
  - With no panel, the editor's `Search` action propagates to the workbench root
    (`Render for CodeWorkbench`) and to `PreviewWindowHost`; both call
    `open_root_editor_find`, which resolves the file through
    `focused_editor_ungated` — the focused editor *is* the evidence the action
    came from it, and the `preview_visible` gate in `focused_editor` would break
    the detached window. `open_focused_editor_find` keeps the gated path for the
    app's `OpenConversationFind` hand-off.
  - The bar writes the query into the session only when it changed
    (`EditorFindState::synced_query`); a repaint must not re-anchor the search.
  - `typing_a_query_into_the_file_find_bar_keeps_every_character` types a whole
    query with `simulate_input` and asserts both the field and the session hold
    it.
- Links arrive exactly as the document wrote them. `http`/`https` opens through
  `validate_external_open_url`; a fragment stays in place; anything else
  resolves as a workspace path relative to the document's directory
  (`base_path_for_file` plus `resolve_workspace_path`), with a `:line[:column]`
  editor suffix stripped. A link written from the filesystem root is made
  workspace-relative by `agent_markdown_preview_path` before it reaches the
  preview backend. Do not pre-rewrite the Markdown source for one surface.
- Images: a preview that preloads workspace bytes installs an `image_source`
  resolver keyed by the destination exactly as written. Installing a resolver
  replaces the text view's own handling, so the resolver must also decode
  embedded `data:` images (`markdown::data_url_image`); an unresolved
  destination falls back to its URI rather than to a Vibex-drawn placeholder.
  Preloading is bounded (`MARKDOWN_LOCAL_IMAGE_LIMIT` files,
  `MARKDOWN_LOCAL_IMAGE_TOTAL_BYTES`) and never fetches over the network.
- Remote images load through the application HTTP client
  (`apps/desktop/src/platform/http.rs`), installed in `platform::application()`.
  GPUI's platform constructor installs a client that refuses every request, so
  removing this adapter silently blanks every `http(s)` Markdown image and HTML
  `<img>` source. The adapter buffers responses under a byte cap and runs
  reqwest on a runtime of its own because GPUI polls asset loads outside Tokio.
- User-authored text renders literally: `escape_markdown_literal` escapes ASCII
  punctuation before the text view sees it, so a message body cannot become a
  block or inline construct while selection copy still returns the typed text.
  Attachments are `[label](vibex-attachment:<index>)` links the surface's link
  handler resolves back to its action.
- Reasoning rows and other muted surfaces get the muted foreground through an
  explicit `TextViewStyle` built from the component theme; the component derives
  colors only from its own theme, so a parent `text_color` does not reach it.
- Math and diagram fences have no local renderer and no artifact engine: they
  render as code blocks with their language label, exactly like any other fence.

### Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Source is unparseable or exceeds the preview's byte cap | `plain_text` falls back to the (bounded) source; the text view renders what it can; never blank, never a panic. |
| Destination is an external URL, a `data:` image, a fragment, or escapes the workspace | Not preloaded; the link opens externally, stays inert, or resolves to no target. Never a filesystem read outside the workspace. |
| Workspace link carries `:line[:column]` or the session's absolute workspace prefix | Strip the editor location and the workspace prefix, then open the workspace-relative preview target. |
| Destination has no preloaded bytes | The resolver returns the URI; the text view draws what GPUI can load and nothing when it cannot. |
| More than the image bound, or a file over the byte budget | Preloading stops at the bound; the remaining destinations stay URI-backed. |
| Desktop or `vibex-ui` code parses Markdown itself (`Block::Paragraph`, `parse_markdown`, a hand-written block renderer) | Reject the change; route it through the shared adapter or `vibex_ui::markdown`. |
| Search highlights computed from the source string | Reject the change; ranges index the rendered text and come from `rendered_text()`. |

### Good / Base / Bad Cases

- Good: one agent answer streams through a single `Entity<TextViewState>`; code
  fences highlight through the component's tree-sitter registry, tables scroll
  horizontally, selection copies the typed text, and the find bar paints its
  hits on the rendered text after the parse lands.
- Good: `[app.rs](/work/vibex/apps/desktop/src/app.rs:9755:8)` in a session
  rooted at `/work/vibex` opens `apps/desktop/src/app.rs` in the existing
  preview surface.
- Good: a Markdown preview with workspace images preloads only those files,
  decodes its embedded `data:` images itself, and leaves `https:` images to GPUI.
- Good: a Markdown file preview scrolls through the text view's own virtualized
  list, and switching the tab to the source editor and back returns to the same
  scroll offset without parsing the file again.
- Base: an unknown code language or an unsupported diagram renders as a readable
  code block with its language label.
- Base: `[README](/README.md)` stays workspace-root relative rather than being
  mistaken for an external filesystem read.
- Bad: reintroduce a Markdown AST to "just" format one surface, paint a second
  block renderer next to the component text view, hand `set_range_highlights`
  the byte ranges of the source, or install an image resolver that silently
  drops every embedded image.
- Bad: render a file preview fit-content inside a scroll container — the whole
  document is laid out and painted every frame, so a large file costs the frame
  budget many times over.

### Tests Required

- `cargo test -p vibex-ui --locked` covers the shared projections: reading-order
  plain text (headings, lists, code, links), resource collection through link
  references, workspace path resolution (`..`, absolute, `:line:column`,
  schemes, fragments, workspace escapes), and literal escaping round-trips
  through `plain_text`.
- Desktop regression tests must assert that relative `:line[:column]`, absolute
  current-workspace, and leading-slash workspace-root links all produce the
  exact workspace-relative target passed to Preview.
- `cargo test -p vibex-desktop --locked` covers the timeline surfaces, the user
  message attachment flow (`[label](vibex-attachment:N)` source plus its action
  map), and the layout probes that render Markdown through the component view.
  `a_markdown_preview_virtualizes_its_document_and_keeps_it` pins the file
  preview to the virtualized list and its retained state — it fails when the
  preview goes back to a fit-content text view — and
  `a_large_markdown_preview_is_fed_in_chunks` pins the feed: the preview must
  not take a document of several chunks in one hand-off.
  `the_find_chord_reaches_the_focused_markdown_preview` pins the chord to the
  focused rendered preview and away from its hidden source editor, and
  `a_markdown_preview_find_searches_its_rendered_document` pins the hits to the
  rendered text: source-only markup such as a `##` heading marker matches
  nothing, stepping wraps, and closing clears the bar.
- `cargo test -p vibex-tui --locked` covers its own terminal renderer, which
  parses with `pulldown-cmark` inside the crate and shares nothing with the GPUI
  surfaces.
- Source audit:
  `rg -n 'vibex_markdown|MarkdownView::new|parse_markdown\(' apps/desktop crates/vibex-ui`
  finds no self-developed renderer or Markdown model.
- Run `pnpm check:licenses` after dependency changes.

### Wrong vs Correct

#### Wrong

```rust
// A second renderer: parse here and paint blocks by hand.
let document = parse_markdown(input);
div().children(document.blocks.iter().map(|block| render_block(block, cx)))
```

```rust
// Highlight ranges index the rendered text, not the source.
let hits = session_search_match_ranges(source, query);
state.set_range_highlights(hits.into_iter().map(RangeHighlight::new), cx);
```

```rust
// Installing a resolver replaces the text view's own data-URL decoding.
TextView::markdown(id, source).image_source(|uri| match images.get(uri.as_ref()) {
    Some(image) => ImageSource::Image(image.clone()),
    None => ImageSource::Resource(Resource::Uri(uri.clone())),
})
```

```rust
// A file preview in an outer scroller: every block of the document is laid out
// and painted on every frame, however little of it is on screen.
div().id("markdown-scroll").flex_1().overflow_y_scrollbar().child(
    TextView::markdown(id, source).text_sm(),
)
```

#### Correct

```rust
let state = self.markdown_text_state(id, &source, search_highlight.as_ref(), cx);
markdown_text_view(&state, MarkdownPresentation::Agent, cx, move |url, _, window, cx| {
    let _ = entity.update(cx, |this, cx| this.open_markdown_link(url, "", window, cx));
})
```

```rust
let text = state.read(cx).rendered_text();
let hits = session_search_match_ranges(text.as_str(), query);
state.update(cx, |state, cx| {
    let _ = state.set_range_highlights(
        hits.into_iter().map(|range| RangeHighlight::new(range, background)),
        cx,
    );
});
```

```rust
TextView::markdown(id, source).image_source(move |uri| {
    let uri = uri.as_ref();
    if let Some(image) = images.get(uri) {
        return ImageSource::Image(image.clone());
    }
    if uri.starts_with("data:") {
        return data_url_image(uri).map(ImageSource::Image).unwrap_or_else(|| {
            ImageSource::Resource(Resource::Embedded(uri.into()))
        });
    }
    ImageSource::Resource(Resource::Uri(uri.into()))
})
```

```rust
// The view scrolls the document, so only the blocks on screen are laid out and
// painted, and the retained state carries the parse and the scroll offset.
let state = self.markdown_preview_state(&path, &source, cx);
div().flex_1().min_h_0().p_4().child(
    TextView::new(&state).scrollable(true).text_sm(),
)
```

## GPUI Bounded Office Preview Surface

Archive, XML-depth, decoded-byte, table-cell, slide, timeout, and cancellation
limits are owned by `OfficeDocumentController` and specified in
[Native Content](../runtime/native-content.md). This section defines the desktop
UI contract that mounts `OfficeSurface`.

### Scope / Trigger

- Trigger: GPUI displays an Office file through the bounded read-only models
  owned by `vibex-content` (DOCX text/basic structure, XLSX/ODS first-sheet
  inspection, PPTX text extraction, and explicit legacy-format unsupported /
  system-open behavior).

### Signatures

```text
OfficeSurface::new(document_path: Option<PathBuf>, cx) -> OfficeSurface
OfficeDocumentController::activate(generation) -> GenerationDisposition
OfficeDocumentController::open(path, bytes, generation) -> OfficeDocumentModel
```

### Contracts

- The GPUI layer renders `OfficeDocumentModel`; it must not open ZIP archives or
  duplicate XML parsing. All controller bounds in
  [Native Content](../runtime/native-content.md) remain authoritative.
- The surface is read-only. It may retry, close, or explicitly request system
  open; it must not execute macros, formulas, embedded objects, or automatic
  external fallback.
- Closing drops the rendered model and clears the controller's parsed model.
- Diagnostics may store kind, counts, bounds, and action results, but never
  document paths or extracted Office content.

### Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Source read failure | `office_source_read_failed` UI error with retry when a path remains. |
| Controller archive/XML/size/timeout/cancellation failure | Preserve the typed controller code. |
| Legacy `.doc`, `.xls`, `.ppt` | Ready unsupported model with an explicit system-open action. |
| Unknown extension | Ready unsupported model; do not attempt archive parsing. |
| Close | Closed UI state and zero retained parsed model. |

### Tests Required

- `cargo test -p vibex-content --locked` for controller bounds and untrusted
  archive handling.
- `cargo test -p vibex-desktop --locked` plus GPUI compile/Clippy coverage.

### Wrong vs Correct

```rust
// Wrong: parsing ZIP/XML directly inside the UI layer.
let archive = zip::ZipArchive::new(file)?;
render(parse_xml_without_shared_limits(archive));

// Correct: delegate validation and bounded parsing to OfficeDocumentController.
controller.activate(generation)?;
let model = controller.open(path, bounded_source_bytes, generation)?;
render_office_model(model);
```
