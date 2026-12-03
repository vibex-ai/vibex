# State Management

Frontend state is split into authoritative server state, local UI state,
streaming presentation buffers, and persisted preferences. Keep this separation
strict so remote reconnect and multi-device control remain reliable.

Current evidence: [Architecture Baseline](../guides/architecture-baseline.md), `desktop-model`, and current
runtime/remote tests. React Query/Zustand/localStorage/Tauri sections below are
pre-cutover historical evidence, not maintenance contracts. Their deleted paths,
commands, DTOs, and test instructions must not be restored or executed as current
architecture. New GPUI code uses Backend-driven Controllers and versioned Rust UI
state.

## State Categories

Server state:
- Projects, workspaces, sessions, timelines, files, Git state, terminals,
  Provider profiles, MCP, Skills, devices, audit logs, and health checks.
- Owned by DesktopRuntime and projected through NativeBackend/WebRemoteBackend.

Local UI state:
- Open panels, selected tab, split sizes, collapsed cards, command palette
  visibility, active right rail, and modal visibility.
- Managed by shared Rust View/Controller state with one reducer/owner per domain.

Streaming presentation buffers:
- In-progress Agent deltas.
- Terminal output windows.
- Tool progress display.
- Upload/download chunks.
- Managed with bounded buffers and sequence-aware reconciliation.
- A `TerminalFrameBatch` with `reset_required = true` invalidates the current
  incremental Terminal parser/buffer before any returned frames are applied. Treat
  those frames as the new base and adopt the batch's `next_sequence`; never append
  across a server cursor rewind, an evicted frame gap, or a dropped-frame increase.
- NSH polls remote terminal subscriptions on the process Tokio runtime, not on
  the renderer's executor. Deliver batches to the mounted emulator through a
  bounded channel, cancel the old stream on reattach, and forward the last
  measured grid size even if layout ran before the remote terminal was ready.
- For NSH mobile terminal input, the fixed keyboard button focuses a native
  input independent of the emulator grid. Convert committed edits to PTY bytes
  (`DEL` for deletion and `CR` for Return); keep a one-character seed so
  Backspace is observable even before any text is typed. Never forward the
  seed or intermediate IME composition. In regression tests, press the
  keyboard button and assert outgoing bytes, not just visible emulator output.

Sidebar revisions are content hashes, not increasing counters. Clients may
pass a displayed revision as a precondition for relative moves, but must not
discard a returned snapshot because its hash is numerically smaller. The NSH
client serializes snapshot reads and mutations and preserves the latest local
hierarchy choice while its absolute mutation is in flight.

Persisted preferences:
- Theme, layout sizes, sidebar collapsed state, recent projects, local display
  settings, and safe non-secret UI preferences.
- Interface font and code font settings are local UI preferences.
  Store a selected font family name from the locally detected/fallback option
  list plus bounded numeric font size and font weight values. Do not store
  arbitrary CSS strings or backend-synced configuration.

## Scenario: Open Editor Files Follow The Disk

### 1. Scope / Trigger

- Trigger: changing how an open editor tab reacts to that file being rewritten
  or removed by an Agent, a formatter, or another editor; changing the file
  watcher, its registration set, or the conflict-recovery controls.

### 2. Signatures

```rust
// apps/desktop/src/file_watch.rs
pub struct WatchTargets { /* editor key -> canonical file path */ }
pub enum WatchEventKind { Changed, Removed }
pub struct WatchEvent { pub path: PathBuf, pub kind: WatchEventKind }
pub fn route(targets: &WatchTargets, batch: Vec<WatchEvent>)
    -> BTreeMap<String, WatchEventKind>;

// apps/desktop/src/code_workbench.rs
fn file_watch_targets(&self) -> WatchTargets;
fn sync_file_watch(&mut self, cx: &mut Context<Self>);
pub(crate) fn reload_editor_from_disk(
    &mut self,
    path: String,
    window: &mut Window,
    cx: &mut Context<Self>,
);
```

### 3. Contracts

- One `notify` watcher per `CodeWorkbench`, registering each target's **parent
  directory** non-recursively. A watch on the file itself goes silent when an
  editor saves by replacing the inode; the directory watch survives the swap.
- The watched set is derived from `self.editors.buffers` joined against
  `local_workspace_root`, and excludes absolute out-of-project paths (read-only
  previews). It is reconciled after an open, a close, a rename, a workspace
  switch, and a remote-backend attach/detach. `clear_backend` and
  `apply_workspace` drop the watcher outright: the files it describes belong to
  a client or workspace that is no longer on screen.
- Raw platform events are debounced for 120 ms on a dedicated thread and
  collapsed per path. `Access(Open|Close(Read))` is dropped (a Linux read would
  otherwise re-trigger the watcher); a removal followed by a creation or write
  in one burst is `Changed`, because it describes one atomic save.
- The workbench re-reads through `FileBackend::read_file`, not `std::fs`, so the
  result carries the authoritative `content_revision`. Only `file_path_missing`
  means deleted; every other read error leaves the buffer untouched and is
  logged at `debug`.
- Conflict rules, in this order:
  1. `pending_save.is_some()` — ignore. This buffer's own write is in flight and
     its completion is the newer truth.
  2. Same `content_revision` — ignore. A metadata-only touch is not a change.
  3. Dirty buffer — keep the local text, set `EditorExternalState::Changed`, and
     report a warning hint. Never overwrite unsaved work.
  4. Clean buffer — accept the disk content, replace the editor text, preserve
     the caret line/column clamped to the new text, restart the Markdown scan for
     a Markdown preview, and persist recovery.
- `EditorState::set_value` needs a `Window`, and the watcher task has none. The
  buffer is updated immediately and the editor is repainted from
  `pending_editor_refresh` on the next paint, deferred so an editor is never
  rewritten mid-render.
- A deletion keeps the content in the buffer (`mark_deleted`) and surfaces
  `Deleted - recovery buffer`; it is never silently emptied. Dirty and clean
  buffers both keep their text.
- The conflict state always has an explicit way out: the editor toolbar shows a
  `Reload from disk` control while `external_conflict` is true. Reload discards
  local text via `EditorBufferModel::accept_external`, which refuses while a save
  is pending.
- Watched-file news is a warning hint, not an error hint: it is information
  about a tab, not a failed action the reader took.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Clean buffer, file rewritten | Buffer follows the new content; stays clean |
| Dirty buffer, file rewritten | Local text kept; `External conflict` status; warning hint |
| Buffer saving, file event arrives | Ignored; the save result wins |
| Metadata-only change (`chmod`, same bytes written) | No repaint, no hint |
| File removed | `Deleted - recovery buffer`; content retained |
| Read error other than `file_path_missing` | Buffer untouched; `debug` log only |
| Absolute out-of-project path | Not watched (read-only preview) |
| Paired remote runtime | Watcher released; no local watch of another machine's files |
| Platform watcher unavailable | `debug` log; tabs stay read-on-open, no panic |

### 5. Good/Base/Bad Cases

- Good: an Agent rewrites `src/lib.rs` under a clean tab, the tab shows the new
  text, the caret stays on the same line, and the file still shows `Saved`.
- Base: a dirty tab whose file changed shows `External conflict` and offers
  `Reload from disk`; the reader chooses.
- Bad: auto-replacing a dirty buffer, reporting a deleted-but-recreated file as
  deleted, treating a failed read as a deletion, or leaving a watch registered
  after switching to a workspace or runtime it does not describe.

### 6. Tests Required

- `file_watch` unit tests cover burst collapsing, read-access filtering,
  removal-then-recreation, rename, directory deduplication, routing by editor
  key, and routing a removed path.
- `apps/desktop/src/code_workbench/file_panel_tests.rs` covers, against a real
  isolated runtime: a clean buffer following a rewrite, a dirty buffer keeping
  its text as a conflict, `reload_editor_from_disk` replacing local text, a
  deleted file keeping recoverable content, and a save not conflicting with
  itself.
- Run `cargo test -p vibex-desktop --lib --locked` and
  `cargo clippy -p vibex-desktop --all-targets --locked`.

### 7. Wrong vs Correct

```rust
// Wrong: re-read from the watcher task and jump the reader to line 1.
input.update(cx, |state, cx| state.set_value(content, cx));

// Correct: update the model now; repaint from a paint that has a window and
// restore the caret against the new text.
buffer.observe_external(file);
self.pending_editor_refresh.insert(path);
```

## Scenario: Desktop Project Icons

### 1. Scope / Trigger

- Trigger: GPUI Desktop changes project-logo rendering, the project appearance
  picker, uploaded image formats, or persisted sidebar appearance state.

### 2. Signatures

```rust
SidebarProjectAppearance {
    logo: SidebarProjectLogo,
    color: SidebarProjectLogoColor,
    custom_logo_file: Option<String>,
}

import_sidebar_project_logo(source: &Path, home: &Path) -> Result<String, String>
```

### 3. Contracts

- Project and session rows use the same fixed `SIDEBAR_LOGO_DISPLAY_SIZE`; a
  `Button` child renders the project logo because `Button::icon` derives its
  glyph size from the button size and may override an explicit `Icon` size.
- `custom_logo_file` contains only a bounded content-addressed PNG file name,
  never an external absolute path or image bytes. The image lives under
  `<runtime-home>/project-icons/<sha256>.png`.
- Import accepts the picker-supported raster formats and SVG, rejects oversized
  input, center-crops and resizes raster images or rasterizes SVG to `256x256`,
  and writes PNG through a temporary file before rename. Raw SVG content and
  external source paths are never persisted. Equal normalized content reuses
  the same file.
- Selecting an uploaded image preserves the last built-in logo and color as the
  fallback. Selecting a built-in logo or removing the uploaded image clears
  `custom_logo_file`.
- A missing home, malformed file name, or missing stored file renders the
  built-in logo. The sidebar must not render an empty project-logo slot.
- Legacy appearance JSON without `customLogoFile` decodes with `None`.
- A project's appearance is resolved, never written ahead of the reader's
  choice: a stored entry wins, otherwise the project's own default applies.
  `SidebarProjectAppearance::default_for(project)` is that rule — the temporary
  session project opens on `Sparkles` in `Green`, every other project on
  `SidebarProjectAppearance::default()`. Storing a value equal to the project's
  default removes the entry rather than persisting it, so a later explicit
  choice is not frozen out of the fallback. The phone draws this row too, which
  is why the rule lives in `vibex-desktop-model` rather than in either app.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Source is not a regular decodable raster image or valid SVG | Reject and show a localized notification |
| Source exceeds 16 MiB or 40 million pixels | Reject before full decode |
| Storage directory/write/rename fails | Keep the previous appearance and report failure |
| Persisted name is not exactly 64 hex characters plus `.png` | Ignore it and render the built-in logo |
| Persisted file is missing | Render the built-in logo |
| User cancels the picker | Preserve appearance without an error |

### 5. Good/Base/Bad Cases

- Good: upload a rectangular JPEG or SVG, store one square content-addressed
  PNG, and restore it after restart at the same size as session Agent logos.
- Base: existing built-in logo/color preferences round-trip unchanged and old
  JSON defaults `custom_logo_file` to `None`.
- Bad: persist the selected external path, keep original multi-megabyte bytes in
  UI-state JSON, let `Button::icon` silently shrink the row logo, or show a blank
  image when the managed file is absent.

### 6. Tests Required

- `vibex-desktop-model` covers legacy decode, normalization bounds, and JSON
  round-trip for `custom_logo_file`.
- `vibex-desktop` imports non-square raster and SVG fixtures, asserts a
  `256x256` PNG and stable content-addressed name, rejects invalid SVG and
  traversal-like stored names, and keeps project/session rows on the shared
  logo-size constant.
- `vibex-desktop` asserts the temporary session project is named in each
  language and that `default_for` leaves an ordinary project — including one
  whose directory is coincidentally named `sessions` — on the neutral default.
- Run `cargo test -p vibex-desktop-model --locked`, targeted sidebar tests, and
  `cargo fmt --all -- --check` before commit.

### 7. Wrong vs Correct

```rust
// Wrong: external files can move, and Button::icon rewrites the glyph size.
appearance.custom_logo_file = Some(selected_path.display().to_string());
Button::new("project-logo").xsmall().icon(icon.size(px(14.0)));

// Correct: persist a managed file name and render an exact-size child.
appearance.custom_logo_file = Some(import_sidebar_project_logo(&selected_path, home)?);
Button::new("project-logo").xsmall().child(sidebar_project_logo(
    &appearance,
    Some(home),
    px(SIDEBAR_LOGO_DISPLAY_SIZE),
    cx,
));
```

## Scenario: Desktop Wallpaper Background

### 1. Scope / Trigger

- Trigger: GPUI Desktop changes the user background image, the appearance page's
  image controls, how a wallpaper shows through the theme, or the persisted
  wallpaper preference.

### 2. Signatures

```rust
BackgroundImageUiState {
    file: Option<String>,
    fit: BackgroundImageFit,   // cover | contain | fill
    dim_percent: u16,          // 0..=90, default 40
}

import(source: &Path, home: &Path) -> Result<String, String>
resolve(home: Option<&Path>, state: &BackgroundImageUiState) -> Option<PathBuf>
wallpaper_layer(state: &BackgroundImageUiState, path: &Path, is_dark: bool) -> AnyElement
theme::apply_appearance(appearance: &AppearanceUiState, backdrop: theme::Backdrop, window: Option<&mut Window>, cx: &mut App)
```

### 3. Contracts

- `background_image.file` contains only a bounded content-addressed file name —
  `<sha256>.<extension>`, lowercase hex, one of the supported raster formats —
  never an external absolute path and never image bytes. The image lives under
  `<runtime-home>/backgrounds/<sha256>.<extension>`.
- Import validates the byte size and the pixel count before any decode, accepts
  only the picker-supported raster formats, keeps the original bytes and format
  (no resize, no re-encode), and lands through a temporary file before rename.
  Equal content reuses the same name, so replacing an image produces a new name
  rather than invalidating a cached decode.
- Only the workbench window paints the image, and it paints it as the window's
  bottom layer: an opaque plate of the theme's page color, the image, then the
  veil the `dim_percent` preference mixes from that same page color. A window is
  never translucent to whatever sits behind it.
- The containers of the theme fade while an image is behind them, on both paint
  paths: `vibex_ui::let_wallpaper_through(theme, is_dark)` for the framework's
  roles, and `theme::semantic_color` for the roles the workbench paints from the
  shared catalog (a card, the composer, the right rail). The plates that sit on
  the page fade a step less than the page so they stay readable as surfaces.
  The tiers are tuned **per appearance**, and the light ones are lower than the
  dark ones at both tiers: the veil is mixed from the page color, so the same
  alpha is a soft neutral dim over a dark page but a milky white sheet over a
  bright picture, which drains the image's color and contrast. Light therefore
  lets more of the image through, and the reader's own `dim_percent` veil is
  what buys contrast on a picture that needs it. A scrollbar thumb is a plate
  and fades with them; the track is not, because it paints nothing at all (see
  the scrollbar rule in `component-guidelines.md`).
- Ink, lines, status colors, selection plates, and the hairline an input is
  outlined with keep the authored color. A card keeps it in a dark appearance —
  where the page and the plates are already separated by tone — and fades in a
  light one, where they are the same white. The window's own base plate — the
  legacy `background` token the framework paints `Root` from — is restored to
  the authored color after the pass, because the framework realigns a legacy
  token to its color on any edit that changes the color.
- The theme is one process-wide palette, so every window applies the same
  `Backdrop` the workbench resolved. A window that applied a different one would
  repaint every other window with its own choice.
- The title bar floats over the shell and carries no surface of its own, but
  every segment of it must still paint the page: with a wallpaper behind the
  window, an unpainted segment shows the raw image at full strength beside
  washed neighbours, which reads as a hole in the chrome — and at a zero veil
  it is genuinely the untouched image. The workbench end of the strip, both
  window-control clusters, and the collapsed sidebar cluster all take
  `cx.theme().background`; the expanded sidebar cluster deliberately does not,
  because the rail's own tone runs up through the band behind it.
- No column paints its page behind the floating chrome. A surface that reaches
  the window's top edge stacks a second translucent layer under a title-bar
  segment that already paints one, and two pages over one wallpaper read as a
  pale block rather than as the same glass. The right-hand activity bar keeps
  its full height as a frame but starts its own surface below
  `TITLE_BAR_HEIGHT`, then pads its first row.
- A missing home, a malformed stored name, or a missing stored file resolves to
  no image: the workbench paints the theme's page color again, and the
  appearance page shows the upload control without a thumbnail.
- Clearing a wallpaper clears the preference; the managed file is left in place,
  because names are content-addressed and a stale write that still names it must
  keep resolving.
- Legacy appearance JSON without `backgroundImage` decodes with the default
  (no image, `cover`, 40 percent veil).
- `gif` and animated `webp` files loop as the wallpaper. The image element
  carries an id, because the frame cursor lives in that element's state and an
  element without one paints its first frame forever. The loop stops while the
  window is inactive and under reduced motion — that gate is the framework's,
  not an extra preference — and the thumbnail in the settings page keeps no
  cursor, so a preview stays a still.
- An animation is bounded by its whole decoded size, not by its canvas: the
  renderer decodes and keeps every frame, so import counts the frames and
  rejects a total past `BACKGROUND_IMAGE_MAX_ANIMATION_PIXELS` (48 million
  pixels of frames, 192 MiB decoded). A still never pays for that budget.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Source is not a regular decodable raster image in a supported format | Reject and show a localized notification |
| Source exceeds 32 MiB or 40 million pixels | Reject before full decode |
| Animation exceeds 48 million pixels of frames | Reject before the file is copied |
| Storage directory/write/rename fails | Keep the previous wallpaper and report failure |
| Persisted name is not `<64 lowercase hex>.<supported extension>` | Ignore it and paint the theme's page color |
| Persisted file is missing | Paint the theme's page color |
| User cancels the picker | Preserve the wallpaper without an error |
| Picker runs while another import is in flight | Ignore the second request |

### 5. Good/Base/Bad Cases

- Good: upload a 4K JPEG, store one content-addressed copy, paint it behind
  translucent surfaces in both appearances, and restore it after restart; or
  upload a small GIF loop and watch it animate behind the same surfaces.
- Base: a state file written before the feature loads with no image, the veil at
  40 percent, and `cover`; clearing returns to the theme with no other setting
  changed.
- Bad: persist the selected external path, copy the image bytes into UI-state
  JSON, keep a translucent window base plate, let a second window apply a
  different backdrop than the workbench, or paint the wallpaper with a bare
  `img()` that has nowhere to keep an animation's frame cursor.

### 6. Tests Required

- `vibex-desktop-model` covers legacy decode, name validation, dimension and
  veil bounds, and JSON round-trip for `background_image`.
- `vibex-ui` covers the surface fade per appearance: containers fade, the light
  plates a dark appearance keeps authored fade too, ink, lines, and selection
  plates keep the authored color, legacy tokens are untouched, and the pass is
  idempotent.
- `vibex-desktop` imports raster fixtures, asserts a stable content-addressed
  name, rejects unsupported and undecodable files, and covers resolution for a
  missing home, a traversal-like name, and a deleted file; the appearance pass is
  covered for both backdrops and both appearances, on both paint paths — the
  framework roles and the catalog roles — including the restored window plate.
  An animation is covered end to end: the frame count a still never reports, the
  budget that rejects a large one before it is copied, and the element id an
  animated image's frame cursor needs. The loop itself only advances while the
  window reports itself active, which the test platform never does, so no test
  asserts a moving frame.
- Run `cargo test -p vibex-desktop-model --locked`, the targeted desktop tests,
  and `cargo fmt --all -- --check` before commit.

### 7. Wrong vs Correct

```rust
// Wrong: an external path can move, and a translucent base plate leaks the
// desktop through the window.
appearance.background_image.file = Some(selected_path.display().to_string());
theme::apply_appearance(&appearance, Backdrop::Wallpaper, Some(window), cx);

// Wrong: a container painted from the catalog keeps the authored color while
// the panels around it fade, which reads as a flat block on the wallpaper.
let card = theme::semantic_color_for(theme, "card");

// Wrong: a bare image element has no id, so an animated file has nowhere to keep
// its frame cursor and sticks on the first frame.
img(path).size_full();

// Correct: persist a managed name, paint the image over an opaque plate, keep
// the window's own plate authored, read every container through the paint-time
// helper that applies the wallpaper policy, and give the image the id an
// animation needs.
appearance.background_image.file = Some(appearance_background::import(&selected_path, home)?);
let backdrop = theme::Backdrop::for_wallpaper(appearance_background::resolve(Some(home), &appearance.background_image).is_some());
theme::apply_appearance(&appearance, backdrop, Some(window), cx);
let card = theme::semantic_color("card", cx.theme().is_dark());
img(path).id("workbench-background-image").size_full();
```

## Scenario: Native First-Launch Locale

### 1. Scope / Trigger

- Trigger: changing desktop/mobile startup, supported product languages, or
  locale parsing. The installed clients must render the first window in the
  platform's preferred language without waiting for remote state.

### 2. Signatures

```rust
sys_locale::get_locale() -> Option<String>
vibex_ui::locale::Locale::from_system_tag(Option<&str>) -> Locale
desktop::locale::resolve_locale(LocaleMode, Option<&str>) -> ResolvedLocale
```

### 3. Contracts

- `Locale` supports `En`, `ZhCn`, and `ZhTw`. `zh-Hans`, mainland/Singapore
  Chinese, and Mandarin tags resolve to `ZhCn`; `zh-Hant`, Hong Kong, Macau,
  Taiwan, and Cantonese tags resolve to `ZhTw`; every non-Chinese or missing
  locale resolves to `En`.
- A fresh desktop profile defaults `DesktopUiStateV1.appearance.locale` to
  `LocaleMode::System`. An explicit persisted `En`, `ZhCn`, or `ZhTw` selection
  continues to override the platform locale.
- Mobile currently has no independent locale preference. Resolve and cache the
  native platform's first preferred locale before creating the first GPUI
  window, then use that locale for startup, pairing, session, approval, and
  workspace copy.
- Platform detection belongs in the app crates; shared classification belongs
  in `crates/vibex-ui`. Do not make shared UI depend on an OS runtime API.

### 4. Validation & Error Matrix

| Input | Required result |
| --- | --- |
| `zh-CN`, `zh-Hans`, `cmn-Hans-CN` | Simplified Chinese |
| `zh-TW`, `zh-Hant`, `zh-HK`, `zh-MO`, `yue-Hant-HK` | Traditional Chinese |
| `en-US`, any other language, empty/missing locale | English |
| Persisted desktop explicit locale | Preserve it; ignore system locale |
| Platform lookup unavailable | English fallback; startup must continue |

### 5. Good/Base/Bad Cases

- Good: an iOS device using Traditional Chinese opens directly in Traditional
  Chinese; a French Windows install opens in English.
- Base: a desktop profile with an explicit Simplified Chinese preference stays
  Simplified Chinese after the OS language changes.
- Bad: render the first frame in English and switch later, infer language only
  from Linux environment variables, or treat every `zh-*` tag as Simplified.

### 6. Tests Required

- `cargo test -p vibex-ui --locked` covers BCP-47/POSIX classification and
  non-Chinese fallback.
- `cargo test -p vibex-desktop locale::tests --locked` covers System versus
  explicit desktop modes.
- `cargo test -p vibex-mobile --locked` covers deterministic Simplified,
  Traditional, English, and unknown-copy selection.
- Android/iOS release validation must launch a fresh install under Simplified
  Chinese, Traditional Chinese, English, and one unsupported system language.

### 7. Wrong vs Correct

```rust
// Wrong: platform-specific parsing drifts between clients.
if tag.starts_with("zh") { Locale::ZhCn } else { Locale::En }

// Correct: native lookup at each app boundary, one shared classifier.
Locale::from_system_tag(sys_locale::get_locale().as_deref())
```

## Authoritative Timeline

The backend timeline is authoritative. Client state may keep optimistic or
partial items for responsiveness, but those items must reconcile against
server-assigned sequence numbers.

Timeline presentation state should distinguish:

- `persisted`: rows confirmed by the backend with session sequence numbers.
- `optimistic`: local user actions awaiting mutation response or replay match.
- `streaming`: in-progress Agent/tool/terminal chunks that are not yet a final
  persisted item.

Optimistic user turns need client message ids so replayed cross-device echoes
can deduplicate them. Streaming buffers must be bounded and replaceable by the
persisted item when the authoritative timeline catches up.

When the reader is not following the timeline bottom, the unread badge counts
new non-empty Agent message rows only. Streaming deltas that reconcile into the
same row count once; reasoning, plans, tools, permissions, and other activity
rows do not increment the badge.

### Convention: History installation preserves rendered state

`PreparedTimeline::prepare` normalizes the complete authoritative prefix and
builds conversation turns off the UI thread. The UI installs the prepared model
behind the existing session/generation fence and reuses unchanged turn `Rc`s.
A background refresh must not clear every Markdown entity, measured height, or
scroll handle. Same-sequence revisions invalidate only changed row projections;
the retained text entity receives the corrected source on its next render.

The request owns `TimelineLoadUpdates`; a view holds only its weak reference.
Live appends and same-sequence updates received during the read are replayed on
the fetched prefix. Repeated gap notifications must not cancel an active full
read. A non-live replacement invalidates the read and starts a fresh one;
cancellation releases the update buffer. A gap remaining after replay schedules
another authoritative read. Authority and pending-request reconciliation remain
unchanged.

Returning to a cached session keeps its last measured geometry. Release its
layout-signature/shrink guard so the next intrinsic measurement can correct it,
but do not re-estimate a streaming turn merely because it became visible again.
`timeline_loading.rs` tests cover unchanged turn identity, changed answers,
concurrent appends/revisions, and request cancellation.

### Convention: A scroll step starts from an offset the transcript can hold

`Transcript::visible_lines` clamps the offset it draws to
`total_height - viewport`, but it does not write that clamp back into
`App::scroll`. The two therefore drift apart whenever the content under a parked
offset shrinks — a prepend restores the reader's row against a longer transcript
and a block above it is then re-measured shorter, an expansion collapses, or a
summary replaces a detail.

`App::scroll_lines` must resolve the clamp before it steps. Stepping from a stale
offset past the end left the new offset past the end too, the `>= bottom` branch
re-followed the tail, and an upward gesture moved the view nowhere: the reader
could not scroll into history at all. Compute `bottom` first, start from
`min(current, bottom)`, then step and clamp once.

Regression tests drive `scroll_lines` with a parked offset beyond the end and
assert the frame's offset actually decreased, plus a prepend followed by several
upward steps that must each make progress.

### Convention: Sending a message returns the timeline to the new turn

Sending is an explicit instruction to look at the turn that was sent, so it
outranks the scroll position that preceded it. The send path resumes
bottom-follow before it asks for the bottom scroll, so a reader who had scrolled
up into the history still lands on the new turn instead of leaving it appended
below the fold with nothing but the unread badge to announce it. Resuming follow
also clears the unread count and the preserved anchor, so the restored viewport
is exact rather than a later correction.

The pending wheel-resume work carries the decision made before the send and
would put that decision back the moment it fires, so sending cancels it too.
The resume hangs off the install of the optimistic user message rather than one
composer entry point: local send, remote send, steered queued message and the
new-session panel's first message all install it, and all of them are the
reader sending a message.

### Convention: A turn is over for display once a later turn follows it

The projection marks a turn `superseded` when any later turn exists in the
conversation. A queued message that was steered into the running turn, or one
that interrupted it to resend, ends the earlier turn's ability to receive
output even though it never produced a terminal item of its own. Clients must
treat `superseded` as finished for every liveness decision: no live reasoning
block, no pending/thinking indicator, no running duration, and no streamed-row
extension. The turn keeps its rows and its recorded end time — that work is the
only record of what the queued message replaced — and its process stays
expanded. Never key these decisions on `!turn.complete` alone; use the shared
finished-for-display predicate (desktop: `timeline_turn_finished`), which also
bounds range-based lookups such as the generation compaction count.

### Convention: A window that skipped stored rows is re-read contiguously

Opening a running session reads a turn-banded window: the newest rows of the
live turn plus the whole turns above it. When the tail cap has to cut the live
turn, the page declares the range it skipped through `TimelinePage::omitted`.
Such a page is not a projection of the conversation — `has_older` can be false
while rows are missing — so the shared read refuses it and **immediately asks
again with `max_turns: None`**, which reads the same span row by row and cannot
omit anything. This retry belongs to `vibex_ui::load_timeline_window`, not to
each shell: the desktop and TUI used to carry their own recovery, and the phone
had none, so a session the authority had in full opened onto an empty timeline
there. A client must never paint a failed read as an empty conversation:
loading, failure (with a retry affordance), and a genuinely empty conversation
are three different screens.

### Convention: The right rail follows the open conversation's workspace

A rail's file tree, diff list, and terminal list are a view of *one* workspace:
the one the open session runs in. Point it at that workspace from the session
record the client already holds, before the session snapshot answers — the
snapshot read is exactly what can fail. Only a client with no conversation open
may fall back to a default workspace, and a selected session that has not named
a workspace yet must leave the rail where it is rather than retargeting at a
neighbour. A fallback chain of "the open session's workspace, else a current
checkout, else the first workspace" silently paints one project's files and
terminals under another project's conversation whenever the open session is
missing from the list; a workspace the list does not carry is still the correct
answer, because a failing read is honest and a wrong tree is not.

### Convention: User-message delivery is durable timeline data

`UserMessageDelivery` on `UserMessagePayload` records how a user message
reached its turn: an ordinary `prompt`, a queued `steer` injected into the
running turn, or a `resend` that interrupted the running turn and claimed a new
one. The desktop composer is the only place that knows a resend happened, so it
sets the field on `SendAgentMessageRequest`; the Agent manager persists it with
the user item, and the native steer path marks its own injected item as
`steer`. Clients render the distinction on the message bubble itself (the
desktop uses a labelled chip plus an accent edge) so the interrupted turn above
it is explained without relying on color alone. The field defaults to `prompt`
and is skipped on the wire when it holds that value, so older readers and older
records stay valid.

Timeline wheel handling and bottom controls must treat a positive vertical
`ScrollHandle::max_offset` as the prerequisite for leaving follow mode or
showing a return-to-bottom affordance. GPUI can apply a wheel delta to the raw
offset before prepaint clamps it to the available extent, so a transient
distance-to-bottom value does not prove that the content is scrollable. A
timeline that fits in its viewport stays in follow mode and shows no bottom
control when the user moves the wheel.

### Convention: Tool progress retains measured timeline geometry

Timeline virtualization caches are presentation state, not authoritative
content. Refresh the turn projection when structured events arrive, but retain
an existing turn's virtual height until prepaint measures its new content.
Tool progress often changes no visible geometry; replacing a measured height
with an estimate on every event makes bottom-follow alternate between those
two extents. Estimates bootstrap new turns and unmeasured process units.

`refresh_last_timeline_size` and `preserve_last_timeline_size_after_text_append`
use `remeasure_timeline_turn` to retain the outer measurement and mark nested
process-unit heights as provisional across revisions. Clear layout signatures,
streaming shrink guards, and queued measurements from the previous content so
the next intrinsic measurement can grow or shrink. A windowed process run must
retain its unit heights too: their reserved total determines the outer turn's
height, so re-estimating them recreates the same jump inside the turn.

The same rule applies to same-sequence revisions and prepared history refreshes.
`invalidate_changed_timeline_content` evicts changed source/card projections but
retains geometry for rows and turns still present; deleted rows and turns release
their measurements. Retaining geometry must never retain stale rendered content.

```rust
// A progress update keeps geometry until its new content is measured.
self.remeasure_timeline_turn(&turn.id);
self.timeline_estimated_turn_heights
    .insert(turn.id.clone(), (signature, current_height));
// Do not replace current_height with an estimate of the newer source.
```

Structured cards whose outer containers clip overflow must opt out of flex
shrinking so retained virtual heights do not clip newly added command,
file-operation, image-generation, collaboration, or permission content. This
includes standalone permission cards and permission footers in command cards;
compound command/permission rows are estimated and measured as one element.

Regression tests must exercise the production event and rendering paths and
check height and scroll offset after every frame. Repeated progress must preserve
both bottom-follow and history-reading positions. Same-sequence revisions,
history refreshes, and cached-session restoration must preserve unchanged
geometry in ordinary and windowed process runs. New content must acquire its full
intrinsic height without reversing bottom-follow. Retain the non-shrinking
card-container checks as a separate contract.

### Convention: Streaming Markdown height ownership

`TextViewState` parses streaming input in the background, so the authoritative
row body can be newer than the document currently laid out on screen. During the
append-only Agent-message fast path, keep the virtual turn at its current extent
and preserve any pending intrinsic measurement. This applies equally to a
`FinalAnswer` conclusion row and to commentary or unknown-phase Agent text kept
in process history. Do not resize the virtual row from character counts or
Markdown syntax in the newer source.

While the same streaming row remains active, intrinsic measurements may grow but
must not shrink the turn on the first shorter observation: incomplete Markdown
syntax can temporarily reparse into a shorter document and otherwise make
bottom-follow bounce in both directions. A turn is one virtual row, so a held
extent that never releases renders as an empty band under the last row, and
bottom-follow parks the viewport on that band. A repeatable smaller measurement
is therefore real content reduction — a collapsed card, merged process rows, or
activity folded into one summary line — and must replace the held extent once it
has settled: the same height confirmed by at least two paints and held for a
settle window longer than the streaming Markdown refresh throttle. Restart that
window whenever the measured height changes, so a still growing document keeps
the extent its streaming content already earned and no reparse wobble becomes a
scroll jump.
A text-only event that changes presentation structure, such as commentary moving
to the conclusion or the final message reconciling the stream, keeps the measured
geometry but releases the old layout and shrink guards. Once the new structure
is laid out, prepaint owns its next extent and bottom-follow scrolls against that
measured extent once.

```rust
// Wrong: the virtual row expands before TextView renders the new document,
// then contracts to the old prepaint measurement and visibly bounces.
virtual_height += estimate_height(delta);

// Wrong: holding the largest extent forever leaves permanent slack under the
// last row, because a turn is one virtual row and bottom-follow scrolls to the
// extent bottom.
measured_height = previous_measured_height.max(measured_height); // no release

// Correct: source update -> background parse -> intrinsic measurement -> scroll.
estimated_heights.insert(turn_id, (signature, current_virtual_height));
measured_height = previous_measured_height.max(measured_height); // same streaming row only
measured_height = settle_streaming_shrink(measured_height, candidate, now); // settled shrink wins
```

The retained `TextViewState` owns block layout and selection. The timeline's
`update_timeline_text(state, previous, source, streaming, cx)` uses `push_str`
when the source extends its previous prefix; edits and corrections use
`set_text`. Replacing the whole document on each delta discards the component's
incremental parse/layout path. Streaming text uses the shared quick-fade token;
history uses zero stream fade. Changing the streaming flag updates the motion
policy even when the source pointer is unchanged. Do not add a second Markdown
renderer or a parallel block-height cache in the app.

```rust
if let Some(delta) = source.strip_prefix(previous) {
    state.push_str(delta, cx);
} else {
    state.set_text(source, cx);
}
```

Regression coverage must assert that the streaming fast path neither clears
pending turn heights nor invalidates a measured height, and does not mutate the
virtual row-size vector. Cover both conclusion and process-history Agent text,
the non-shrinking same-row measurement rule, and the text-only structural
transition path that bypasses estimated height. Non-text structured events also
retain measured geometry until prepaint reports their new extent, as above.
Cover the shrink release too: a one-frame shorter measurement keeps the held
extent, a document that keeps changing never settles one, a confirmed and
settled shorter measurement reclaims the extent, the settle window only applies
while the preserve policy owns the turn, and a queued candidate is dropped by
every measurement invalidation path.
The Markdown regression uses a retained component entity: append Chinese text
and Emoji, verify the existing selection survives, then replace the source and
verify the corrected rendered text. The component owns block-level tests.

### Convention: A row id is an element id, so each row owns one

A projected `TimelineRow`'s id names the row to every client: the desktop
workbench uses it as the row's GPUI element id and as the key of the row's
retained `TextViewState`, the TUI uses it as its transcript block id, and mobile
keys its activity groups from it. Two rows may therefore never share an id, and
the id must not move while the row lives.

A provider message is not a row. An interleaved thought or tool call ends the row
the message's next chunk would have joined, and a chunk and the final answer
carry different phases, so one message opens several rows; a tool call reports
started, progress and completed as separate items, and the same call id returns
in a later turn. Keying such rows by the message's correlation id or the call's
own id handed several rows one id, so two Markdown surfaces shared one element
and one retained text view: the later row painted its inline-code chip backgrounds
without their glyphs — the backgrounds come from the parent inline flow, the
glyphs from the shared fragment text that could no longer be reclaimed — and it
blinked as the timeline restreamed. The id names the item that opened the row as
well as the message or call it belongs to.

```rust
// Wrong: one correlation id, several rows — and one element state for all of them.
let key = format!("agent:{correlation}");

// Correct: the message plus the item that opened this row.
let key = format!("agent:{correlation}:{}", item.sequence);
```

Folds keep the identity of the row they fold into rather than minting a new one:
process compaction and the retry/delegation merges adopt the existing row's id and
`first_sequence`, so a row that absorbs more items keeps the name the clients
already hold for it. Regression coverage walks a turn that reports one message and
one tool call more than once and asserts that every row of `timeline_rows` and of
the turn projection carries a unique id.

### Convention: Reasoning disclosures retain measured geometry

A reasoning toggle changes one disclosure. Keep the turn's measured extent and
the process units' measured heights as layout seeds; do not clear the whole turn
or rebuild it from text estimates. `SessionView::set_reasoning_expanded` marks
only the changed unit's layout as invalidated, so its next intrinsic measurement
can shrink even while streaming. Other units, including offscreen history, keep
their heights. Discard pending turn measurements from before the click and clear
the turn's layout fingerprint and shrink candidate, while preserving its height.

A windowed process run reserves its previous total for the frame that measures
the changed unit. An unchanged turn measurement during this reflow is therefore
provisional: `measured_timeline_layout_signature` leaves the streaming shrink
guard released until the turn reports its new extent. Re-arming it on the old
reservation delays a manual collapse and leaves empty space below the content.

Bottom follow must resolve before the virtual list snapshots its scroll offset.
Set an offset at the negative sum of the current row heights and let the list
clamp it to the new viewport during prepaint. The base handle's deferred
`scroll_to_bottom` runs after that snapshot, so the scrollbar moves immediately
while rows paint at the old position for a frame. Do not replace this with
`scroll_to_item`: a conversation turn can exceed the viewport. GPUI regressions
record every prepaint, since inspecting only a later frame hides this mismatch.
Cover repeated reasoning open/close in flow and windowed process runs, window
and full reasoning modes, bottom follow, and reading history; offsets must never
reverse through an estimated intermediate extent.

### Convention: A pane resize is a reflow, not an invalidation

Use the rendered row's effective content width to decide whether a reflow is
needed. `timeline_content_width(pane_width, content_max_width, list_inset)`
subtracts the list's rem-scaled horizontal inset and applies the session's
content cap. The estimator uses the same result. When opening or closing a
sidebar leaves both pane widths above that cap, only horizontal centering
changes: keep the size table and layout fingerprints. Re-estimating unseen
turns against the uncapped pane changes their heights and moves visible history
even though its text has not wrapped. GPUI layout tests must compare row Y
coordinates and scroll extents through both directions of the width change,
at the top, within history, and at the bottom, including non-default rem sizes.

Every height the timeline virtualizes was measured against the content box its
row was laid out in, so a pane width change re-wraps all of them. Rebuilding the
row table from the estimator on that event is what makes a resize flicker: the
docked editor panel tweens its width over roughly 200ms and a resize seam moves
it every frame, so the timeline sees a new width on every frame of the gesture
while its rows are sized against a wrapping they no longer have — clipped where
the content grew, slack where it shrank — and the table snaps once the width
settles. Keep the measured heights instead, as the seed the next prepaint
corrects: a stale measurement is still a rendering of the real document, while
the estimator only knows its text. What a resize drops is the width-derived
caches — the memoized estimates, the turn layout fingerprints, and the streaming
shrink candidates that would otherwise carry a never-shrink hold across the
reflow. Heights prepaint already parked for the box being painted are not stale
and must not be dropped either. Only a change that genuinely invalidates the
measurements — a new content width cap, a display mode that reshapes the rows, a
restored view whose geometry differs — drops them.

The same rule applies one level down, to a turn's windowed process run. Each
unit height is stamped with the content box it was measured in, and the
never-shrink hold for a still-streaming unit only applies within one box: a
smaller measurement after the pane moved is a reflow and must be accepted, even
mid-stream. Holding it is what leaves a permanent blank band under every unit a
squeeze touched, growing with each squeeze, because the run reserves its units'
heights and a turn's intrinsic height is that reservation — the run cannot
measure the slack away. A content-box change that does invalidate the
measurements takes the process unit heights with it.

The first-layout estimator reads the box it will paint into rather than a fixed
column count, following the text view's actual content width. It answers for the
rows that have never reported an intrinsic height, including unseen rows below
the viewport and a newly loaded timeline, so a fixed count over-estimates a
narrow timeline and under-counts a wide one, and every resize turns that into
rows sized against the wrong wrapping. The memoized estimate keys on the derived
column count, and the tool-card detail blocks estimate against the same box.

```rust
// Wrong: a resize drops what the rows already measured and re-guesses them.
fn sync_timeline_layout_width(&mut self, width: f32) {
    self.invalidate_timeline_layout_measurements();
    self.rebuild_timeline_sizes();
}

// Correct: the measurements stay as the seed, the width-derived caches go.
fn retarget_timeline_layout_width(&mut self) {
    self.timeline_estimated_turn_heights.clear();
    self.timeline_turn_layout_signature_cache.clear();
    self.timeline_measured_turn_layout_signatures.clear();
    self.timeline_streaming_shrink_candidates.clear();
    self.rebuild_timeline_sizes();
}
```

Regression coverage must assert that a resize keeps the measured turn heights
and the parked prepaint heights while dropping the estimate, fingerprint and
shrink-candidate caches; that a unit height measured in another content box is
accepted over the held extent even while the unit streams, while a same-box
transient dip is still held; that a content-box invalidation clears the process
unit heights; and that the estimator's wrapped column count follows the pane.

### Convention: The process-unit walk is memoized per turn

A turn's process section paints *units*, not rows: runs of tool activity fold
into one summary group and a command pairs with the permission prompt that
follows it. `SessionView::timeline_process_units` mints that list — and an id
string per unit — by walking every process row of the turn. Both the renderer
(`render_timeline_process_rows`) and the height estimator
(`estimated_timeline_process_rows_height`) ask for it, and the first asks before
it decides whether the run even needs windowing. A turn that carries a whole
session's work therefore rebuilt the same O(process rows) list twice per frame,
which is allocator- and memcpy-bound work on the UI thread — the prepaint spike
behind timeline turns that sink to ~10 fps.

Memoize the walk per turn, keyed by a fingerprint of everything it reads, and
hand out `Rc<Vec<TimelineProcessUnit>>` so the run and the renderer share one
allocation. The key must stay O(1): prepaint asks for the units on every frame
the turn is painted, so a key that walks the rows reintroduces exactly the
per-frame O(process rows) cost the memo exists to remove. Use
`timeline_turn_shape_key` — the turn's O(1) shape digest, already the key the
layout signature is memoized against — and add only the two inputs it omits:
which timeline the turn came from (`rendering_child_agent_timeline` plus the
child render session, since a rail preview can share a turn id with the
workbench turn) and the derived column count the first-layout estimates wrap
against, so a pane resize reflows rather than stales.

Do **not** key on `timeline_turn_estimate_signature`. It hashes every row's
`last_sequence`, `streaming` and body length, so it both costs O(process rows)
and misses on every frame of a streaming turn — the memo then rebuilds the rows
it was holding, and the slow turn gets no faster. Body lengths are the specific
trap: they move with every streamed chunk while the painted unit shape does not.

Because the units are presentation geometry, they follow the same invalidation
as `timeline_process_unit_heights`: clear the whole table in
`invalidate_render_caches`, `invalidate_timeline_layout_measurements` and
`invalidate_timeline_render_caches`; drop one turn's entry in
`clear_timeline_turn_layout`; and retain only live turn ids in
`rebuild_timeline_sizes` so a replaced projection cannot leak units. Clear it
wherever `timeline_turn_layout_signature_cache` is cleared — in particular when
`conversation_turns_cached` rebuilds the projection, because each unit carries a
row's `last_sequence` as the revision the run resolves its measurement by, and a
re-projection can advance those sequences without moving any count the shape key
sees. A pane resize is a reflow, not an invalidation: the derived column count
in the key rebuilds the list from the fingerprint rather than dropping it,
exactly as the memoized estimate does.

A memoized unit keeps the *estimate* it was built with, so read a measurement
through `cached_timeline_process_unit_height` at both consumption sites — the
run layout and the estimator — rather than the stored `estimated_height`.
Otherwise a measurement that lands in place without moving the shape
fingerprint would be ignored and the reserved extent would drift from the
painted one.

```rust
// Wrong: the walk runs for every frame that paints the turn, twice.
fn render_timeline_process_rows(&mut self, turn: &TimelineConversationTurn, ..) {
    let units = Rc::new(self.timeline_process_units(turn)); // O(process rows)
    if units.len() <= TIMELINE_PROCESS_RUN_FLOW_LIMIT { /* too late */ }
}

// Wrong: an O(process rows) key. It misses on every streamed chunk, so the
// memo rebuilds the rows it is holding — on exactly the streaming turn that
// needed the memo most.
fn timeline_process_units_signature(&self, turn: &TimelineConversationTurn) -> u64 {
    let mut hasher = DefaultHasher::new();
    self.timeline_turn_estimate_signature(turn, process_expansion)
        .hash(&mut hasher); // hashes row.last_sequence / body.len()
    hasher.finish()
}

// Correct: an O(1) key over the painted shape, plus the two inputs the shape
// digest does not carry. The list is retained across frames and consumed as the
// measurement resolves it.
fn timeline_process_units_signature(&self, turn: &TimelineConversationTurn) -> u64 {
    let mut hasher = DefaultHasher::new();
    self.rendering_child_agent_timeline().hash(&mut hasher);
    self.child_agent_render_session.as_ref().map(VibexSessionId::as_str).hash(&mut hasher);
    self.estimated_timeline_chars_per_line().hash(&mut hasher);
    let process_expansion = self.timeline_process_expansion.get(&turn.id).copied();
    self.timeline_turn_shape_key(turn, process_expansion).hash(&mut hasher);
    hasher.finish()
}

fn timeline_process_units(&mut self, turn: &TimelineConversationTurn)
    -> Rc<Vec<TimelineProcessUnit>>
{
    let signature = self.timeline_process_units_signature(turn);
    if let Some((cached, units)) = self.timeline_process_units_cache.get(&turn.id)
        && *cached == signature
    {
        return units.clone();
    }
    // ...walk...
    let units = Rc::new(units);
    self.timeline_process_units_cache
        .insert(turn.id.clone(), (signature, units.clone()));
    units
}
```

Regression coverage must assert that an unchanged turn reuses the same `Rc`
across frames, that a new process row rebuilds it, and that the table never
holds a turn the current projection dropped.

### Convention: Turn stall notice

A conversation turn has no deadline (see the backend protocol spec), so a turn
that stops producing anything is reported, not killed. The desktop keeps one
stall clock per session: every live timeline event moves it forward, a dispatch
starts it, and a turn that ends (or parks on the reader) drops it. When the
clock passes ten silent minutes the composer draws a notice above the input box
that names the silence and offers exactly two answers — stop the turn and
continue it, or close the notice.

Keep the clock in the workbench, keyed by session id, and keep it off the
render path: the notice is a projection of that clock plus the session's own
running state. Do not measure silence from turn start, and do not fold this
into the ACP runtime as a timeout — a turn that is slow is not a turn that is
broken.

Dismissal speaks about one silent stretch. Any activity clears it, and the
notice may ask again after the next stretch; a turn boundary drops the clock
entirely. The stop-and-continue action interrupts first and only then requests
the continuation, in the same task, because a continuation that races the old
turn is rejected as a turn already in flight; the reader must not see the
notice again while that interruption is in flight.

### Convention: Existing-session composer drafts

Unsent Composer state is local presentation state scoped by `VibexSessionId`.
Preserve the text, inline attachments, and selected command entry together: save
the active draft before changing sessions and restore the target session's draft
before rendering its Composer. A draft must never migrate into another session.

Store the draft outside the bounded session-view cache. A cached view is evicted
under memory pressure, or released when its session leaves a group, and the
textarea it owns goes with it — a draft kept only in that textarea disappears
even though the session is still in the sidebar. Save on every edit (and on the
way out of a session) and restore it when the session's textarea is built again.

Remove empty drafts with no schedule, consume the active draft when it is sent,
and delete stored drafts with their sessions. Regression coverage must switch
between at least two sessions with different unsent text, assert that each
Composer shows only its own draft, and assert that returning to the first
session restores its original content.

Editing the latest sent user message must use the same inline attachment marker
model as the Composer. Reconstruct persisted attachment offsets into marker-backed
input content, render those markers through the shared attachment overlay, and
convert the edited marker text back into authoritative message text plus attachment
offsets on submission. Paste must accept the same bounded image, local path, HTML
data-image, and Vibex clipboard metadata shapes as the ordinary Composer; deleting
or moving across an attachment marker must remain atomic rather than exposing or
partially editing its placeholder token.

When a new-session draft includes an initial message, await session creation
only long enough to obtain the authoritative session record. Commit and select
that session immediately, attach its timeline view, and submit the initial
message in the background. The new-session page must not remain open until the
Agent turn finishes; streamed timeline events and the final authoritative
refetch belong on the selected session page.

Once that authoritative session exists, the submitted draft remains consumed
even if its initial Agent turn fails. Keep the persisted user message and error
timeline authoritative, and let manual or automatic continuation resume the
unfinished turn; never copy the submitted text or attachments into the selected
session composer. Restore the new-session draft only when session creation
itself fails before an authoritative session record is returned. Regression
coverage must assert both sides of this failure boundary.

Session fork follows the same authoritative-first rule. As soon as the backend
reports the persisted `initializing` fork and copied Timeline prefix, select that
session and show explicit runtime-preparation feedback while final ACP setup
continues. Do not invent a local placeholder session, and do not attach an Owner
runtime concurrently with the backend's initial materialization.

After reconnect, discard or reconcile optimistic state based on authoritative
fetch. Do not assume the client saw every live event before disconnect.

Timeline restore after app restart, session switch, or remote reconnect must
rebuild a complete authoritative prefix before rendering it as a full
conversation. Do not use a latest-window fetch (`afterSequence = null`) as the
session history cache: if `hasOlder` is true, a long single turn may be missing
the user message and early assistant deltas. Page forward from sequence `0`, or
from an existing cache known to start at sequence `1`, until `hasNewer` is
false.

Agent continuation after an unfinished turn uses a hidden provider prompt and
may not append a visible `user_message` boundary. Timeline view-model builders
must therefore treat persisted `error` items as completed historical segments,
and split any later Agent/provider output into a new display turn even when no
new user message exists. While the continue/send mutation is pending, the UI may
derive a presentation-only `running` state from the authoritative `idle` or
`error` session state so the interruption banner closes immediately and a
pending Agent indicator renders. Do not write this presentation state back to
the session cache. Show the continue banner for an `Idle` or `Error` session
only after authoritative timeline reconciliation confirms that the latest
conversational segment does not end in an explicit final Agent message.

## Scenario: Scheduled Composer Messages

### 1. Scope / Trigger

Desktop scheduling extends the existing unsent composer queue in
`apps/desktop/src/message_schedule.rs`; it does not create timeline turns early.

### 2. Signatures

`ComposerDraft.schedule: Option<MessageSchedule>` holds `At(i64)` Unix
milliseconds or `After(u64)` seconds. On submission, resolve it once into
`ComposerQueueMessage.scheduled_at_ms: Option<i64>`.

The pre-send queue persists through `ComposerUiState.queue:
Vec<ComposerQueueEntry>` in the versioned desktop UI state, and rebuilds
`ComposerQueueMessage` on launch. A stored entry is bounded: session id, runtime
selection, text, attachments, optional command, `scheduledAtMs`, and the
`dispatchKey` it submits with.

`next_queue_message_index(queue, is_editing)` names the one entry the dispatcher
may hand over — the head, unless it is being edited. One workbench timer checks
every session, including background sessions. `ComposerQueueDispatchFence`
remembers the entry that just left the queue (its session, message id, and
whether it owes a turn), and `composer_queue_fence_waits` decides from that
session's own state whether the turn still holds the queue.

### 3. Contracts

- The pre-send queue survives a restart because it is the reader's own
  instruction about what to send next. Persist it with the shell state, not with
  the session: the message has not been submitted to the authority yet, so the
  shell that queued it owns it. Unsent *drafts* keep the older rule and stay in
  memory — never persist their text or attachments.
- `ComposerQueueEntry` is normalized both before it is written and after it is
  read: bound the entry count, text, and attachments, drop entries with no
  session or nothing left to send, renumber duplicate ids, and never let a stale
  file grow the queue without limit.
- A restored queue waits for the first authoritative session list before it is
  adopted. Drop entries whose session is gone, keep the order, re-arm the
  schedule timer, and re-evaluate each waiting session so a deadline that passed
  while Vibex was closed still fires once — under the same admission rules as a
  running app, so Manual queue mode still needs the reader's own send.
- A queued message carries the idempotency key its send will use, minted when it
  is queued rather than at the send boundary, and persisted with the entry. The
  removal of an entry that leaves the queue reaches the file through a
  throttled write, so a restart can restore an entry whose send already
  happened; a key built from the clock at dispatch time cannot recognize that
  replay, and the message is sent a second time. With the key on the entry, the
  replay is the same durable submission and the `(session, key)` uniqueness
  collapses it. Do not force the queue write to close that window instead: an
  entry removed from the file before its submission is durable would be lost
  rather than deduplicated.
- Adoption asks the authority about each restored entry before dispatching it.
  A submission that may have reached a provider — `AboutToPrompt`,
  `Dispatched`, `Completed`, `AmbiguousPromptDispatch`, or a `Failed` record
  that has a `dispatched_at_ms` — drops the entry and its optimistic row. A
  failed or cancelled submission that never reached a provider, and one still
  waiting for its own worker, keeps the entry queued: those are replayable, and
  `reconcile_on_startup` resumes the pending ones.
- An in-process reload re-reads the queue file while the shell is live, so it
  merges instead of replacing: live entries keep their position and their key,
  and only a message the file has and memory does not is folded in at the
  position the file gives it.
- A scheduled new-session submission creates the session with deferred runtime
  materialization and no initial prompt or optimistic user item. Keep its
  message in the queue until dispatch; show a countdown on its empty timeline.
- The schedule clock dispatches inside a window. Closing the workbench window to
  the tray takes that window away and ends the tick without sending anything, so
  a window that comes back must drop the stopped handle, arm a fresh clock, and
  release a deadline that passed while no window could take the send.
- The pre-send queue is one ordered list across sessions, oldest first, and only
  its head is ever a dispatch candidate. A scheduled entry therefore cannot be
  overtaken by the messages behind it, a due schedule cannot jump the entries in
  front of it — including another session's — and a row being edited holds the
  whole queue until the edit ends. Once the entries in front have left, only the
  scheduled message's own session may hold it: a turn another session's earlier
  hand-over started has no claim on the promised moment.
- After an entry leaves the queue, a dispatch fence holds the next one while the
  turn that entry started still occupies its session: the fence blocks on the
  local turn-pending flag or a `Running`/`NeedsInput`/`Initializing` session
  state, and releases the moment that session settles (`Idle`/`Error`), closes,
  is archived, or leaves the workbench. A due schedule is the one exception when
  the fence belongs to a different session: the message goes to its own settled
  session, and the target's own pending flag and state already prevent it from
  overlapping a turn there. The fence must never wait on an asynchronous
  completion verdict: because the queue is global, a fence the workbench cannot
  resolve would strand every message behind it, including other sessions'
  messages, so a failed or interrupted stop is still a turn that is over. A
  submission that never landed, and a command that runs no conversational turn
  of its own, release the fence outright.
- An automatic send of an ordinary head still waits for that session's latest
  turn to be confirmed normal (or absent) instead of risking a send after an
  abnormal stop — but only while a verdict can actually be obtained. When
  nothing can judge the boundary, the settled session is the best evidence the
  queue has, and the queue advances rather than stalling behind a verdict that
  is not coming.
- Admission is decided once per message. The pre-send queue removes the head it
  admitted and hands it to the submission path, so the submission path must not
  judge that message again: a hand-over the queue reported as dispatched can
  never be undone, because the queue's caller drops the session's
  re-evaluation on it and the message would then sit in the queue waiting for
  an event that no longer comes. The submission path re-judges only the
  direct-send entry point, where a message the reader typed may still become a
  queued one, and a message it does hand back is reported as *not* dispatched.
- A completion verdict may only be derived from a view that can actually see
  the completion: the final answer item. A live view's tail is routinely
  mid-turn while the session has already settled — a turn's answer arrives as
  deltas — and caching that reading would pin an "abnormal stop" to the settled
  revision, a verdict no later event can revise. The same holds for the
  timeline load paths: a page cut to a turn window routinely ends before the
  final answer, so only `Some(true)` may be cached from a loaded view and
  anything else leaves the revision to the authority's probe. Such a revision
  stays uncached so the probe answers it, in either direction.
- A settle that reaches the workbench only through an authoritative whole-list
  read — a remote client's sidebar invalidation, or a lagged fan-out that
  swallowed the per-session snapshot — has to wake a waiting auto-send too. The
  list replaces every row at once and never travels the per-snapshot path, so
  the queue re-arms for each row it references whose probe answer is pinned to
  a superseded revision, or whose settled revision is still unjudged; the
  next-frame re-evaluation probes the revision the list actually shows.
- Explicit sends are the one gesture allowed to overtake the queue: the row's
  send-now/steer action dispatches that one message wherever it sits, and its
  behavior may leave the fence behind. It is not a reorder — the entries in
  front of the sent message keep their order and keep whatever hold they wait
  under (pause, fence, send mode), because a send of one middle row that
  promoted the message to the head released every entry it jumped with the
  click. A head that carries a deadline is always dispatched as `Scheduled`, so
  a schedule can never inherit that bypass and always waits for the entries in
  front of it.
- The explicit bypass is scoped to the gesture that armed it, and to the turn it
  interrupted. A send-now that has to interrupt a busy session arms a steering
  intent that remembers WHICH message the reader sent; that intent is spent
  exactly once, by the queue's settled re-evaluation, dispatching that message —
  not whatever rose to the head by then — and only once the session's own state
  proves the interrupted turn is over (no locally armed dispatch and no
  `Running` / `NeedsInput` / `Initializing` snapshot). A submission completion
  must never spend it: the interrupted turn unwinding, the sent message's own
  turn ending, and any later send all complete the same future, and a completion
  that inherits the explicit bypass walks the rest of the queue out past the
  fence and the send mode while a turn still holds the session. The runtime
  parks those messages behind its live turn, the queue panel empties, and the
  reader's next stop releases them as turns of their own.
- Reordering preserves deadlines; an explicit per-message send clears the
  deadline. Reordering re-evaluates the head, so a message the reader moved in
  front of a schedule leaves as soon as its session is settled — no running or
  pending turn, and the latest turn confirmed normal (or no turn at all, as in a
  brand-new session) — instead of waiting for the deadline that used to be in
  front of it.
- `Scheduled` dispatch requires an authoritative `Idle`/`Error` snapshot and
  no local pending turn, action lock, explicit queue pause, or active message
  edit. A due schedule stays automatic in Manual queue mode, but Manual mode
  still holds an ordinary head, and the queue behind it waits. The ordinary
  submission path alone owns delivery and timeline creation.
- Ending a queue edit or closing its scheduling dialog re-arms queue evaluation.
  Sidebar clocks are a presentation of queued schedules, never a new
  `AgentSessionState`. A session that is only waiting for its scheduled send
  shows the clock and the time left in the row's status lane — including through
  the `Initializing` state a deferred session reports — while a running turn, an
  Agent parked on the user, or a closed session keeps its own state and
  indicator.
- A session that exists only to wait for its scheduled message is named after
  that message, not after the manager's `<agent> session` placeholder. The name
  is derived from the queue rather than remembered, so a restart restores it and
  every authoritative snapshot keeps it. It stops being derived the moment the
  send leaves the queue, which leaves the Agent's own rename free to land after
  the real send. A session that already carries a name of its own keeps it.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Absolute deadline has elapsed before submission | Keep the draft and show an error |
| Local date/time is ambiguous or nonexistent | Reject rather than choose a timezone offset |
| Countdown is outside 1 second–365 days, overflows, or has minutes/seconds outside 0–59 | Keep the picker open with an inline error |
| Session is running, initializing, closed, archived, or unavailable | Retain the scheduled message without dispatch |
| A message sits in front of a due schedule | Retain the schedule and send the head first |
| The turn ahead of a schedule is still running or its submission is in flight | Retain the schedule until that session settles |
| A due schedule's own session is settled while another session's fenced turn still runs | Send the schedule; a foreign fence does not hold it |
| The session that owes the queue a turn stops abnormally | Release the fence once the session settles; a stopped turn is still over |
| No completion verdict can be obtained for a settled session | Hand the head over on the settled session rather than deferring it forever |
| The submission path hands a message back (local runtime not ready) | Report it as not dispatched, and pause the session it belongs to |
| A live view's tail cannot prove a completion | Leave the revision uncached so the authority's probe answers it |
| The fenced submission failed, or was a command with no turn of its own | Release the fence so the queue is not stranded |
| A row is being edited | Hold the queue, head included, until the edit ends |
| The reader moves a message in front of a schedule and its session is settled | Send it without waiting for the deadline |
| Session creation fails before a record exists | Remove the pending queue entry and restore the active new-session draft including its schedule |
| A restored entry's session no longer exists | Drop the entry and persist the pruned queue |
| A restored deadline passed while Vibex was closed | Fire it once, under the ordinary admission rules, instead of dropping it |
| A stored entry has no session, nothing to send, or a duplicate id | Drop it, or renumber the id, before the queue reaches the panel |
| A restored entry's submission already reached a provider | Drop the entry and its optimistic row; never dispatch it again |
| A restored entry has no `dispatchKey` (written by an older build) | Mint a fresh key; the record check at adoption is what protects the replay |
| An in-process reload reads a file older than the live queue | Keep the live entries; fold in only the messages memory does not have |

### 5. Good / Base / Bad Cases

- Good: a due message waits for every entry in front of it, and for a turn in
  its own session, then sends once through the existing queue path, even after
  the user switches sessions.
- Good: a schedule falls due while another session's queued message is still
  running; its own session is settled, so the due message leaves at the next
  tick instead of waiting for an Agent that has nothing to do with it.
- Good: a message moved in front of a schedule sends as soon as its session is
  settled, without waiting for the deadline that used to be ahead of it.
- Base: unscheduled messages keep their Auto/Manual behavior; a due schedule
  still fires in Manual queue mode.
- Good: a restart between handing a message over and persisting its removal
  restores the entry, recognizes its key, and adds nothing to the transcript.
- Bad: render a scheduled prompt on the timeline at submission, or make queue
  resume send a future deadline early.
- Bad: mint the submission key at dispatch time, so a restored entry becomes a
  second submission with its own turn.
- Bad: let a message behind a schedule leave because its own session is idle, or
  let a due schedule overtake another session's queued entry.
- Bad: hold the whole queue on an unresolved completion probe, so one error
  session freezes every other session's messages.
- Bad: report a hand-over as dispatched while the submission path put the
  message back, or settle a settled revision from a live view that cannot see
  the completion — either one leaves the queued message waiting for an event
  that will not come.
- Bad: show the manager's `<agent> session` placeholder on a row that is only
  waiting for its scheduled send, or keep that name after the send has landed.

### 6. Tests Required

`message_schedule_tests.rs` covers deadline boundaries, countdown validation,
the head-only queue selection, active-turn admission, edits,
reordering/send-now, draft consumption, the row's countdown shape, the name a
waiting schedule gives its session, and the persisted-entry round trip, plus
real dialog keyboard/pointer interaction including invalid input, confirmation,
dismissal, and removing a schedule. `app.rs` covers the fence's admission
matrix — pending submission, running turn, parked Agent, initializing session,
settled/closed/archived/untracked session — and the per-behavior admission of
`AfterCompletion`, `AfterInterrupt`, `Automatic`, `ForceNext` and `Scheduled`.
`team_tests.rs` drives the real dispatch path: a due head fires while a
schedule waits behind it, a settled session releases a fence without any probe,
a due schedule leaves even while another session's fenced turn still runs,
moving an ordinary message in front of a schedule sends it, a head with no
obtainable verdict is handed over instead of bouncing back, a refused hand-over
is not reported as dispatched, a schedule survives the workbench window being
closed to the tray and reopened — the stopped clock releases its handle, the
returning window re-arms it, and the deadline that passed meanwhile is released
— a live view settles a revision only for the
completion it can see, a loaded page never pins an unconfirmed stop to a settled
revision, an authoritative whole-list read wakes a waiting auto-send, and a
locally dispatched turn's own settle hands the queued auto-send over. The same
file covers the optimistic dispatch projection:
a settle the authority published answers the flag even while its submission is
still busy, a settle with no observed admission in between still answers it, a
snapshot from before the dispatch cannot, a dispatch that joins a
running turn is answered by that turn, and a session still `Initializing` keeps
the optimism. `desktop-model`
covers the persisted queue's normalization, its bounds, and the UI-state
encode/decode round trip. A source-level test asserts the row keeps the
scheduled mark ahead of the generic
state indicator, reads its name from the queue, and keeps the pause honored
where the head is dispatched.

### 7. Wrong vs Correct

```rust
// Wrong: restart a queued countdown each time the timer polls.
let due = MessageSchedule::After(seconds).deadline(now_ms)?;
// Correct: compare the deadline captured when the user submitted the message.
let due = message.scheduled_at_ms.is_some_and(|at_ms| at_ms <= now_ms);
```

```rust
// Wrong: remember the name a waiting schedule gives its session in a map that a
// restart empties, and keep applying it after the send, blocking the rename.
titles.insert(session_id.clone(), message_text);
// Correct: derive it from the persisted queue, and stop deriving it once the
// message has left the queue.
let title = scheduled_session_title(&self.composer_queue, session);
```

```rust
// Wrong: advance the queue when the submission is accepted, or when the head's
// own session is idle — the message in front may still be running in another
// session, and a failed submission would strand everything behind it.
if completed { self.dispatch_next_from_queue(); }
// Correct: the head may leave only when the turn the previous entry started is
// observed to have ended normally, and a submission that never landed releases
// the fence instead of holding the queue.
let fence_blocks = !explicit && self.composer_queue_fence_blocks();
```

## Scenario: Live Reasoning As Turn Progress

### 1. Scope / Trigger

- Trigger: an ACP Agent streams non-final reasoning while a conversation turn is
  running. The authoritative timeline persists that payload, while the turn view
  needs a replaceable loading label rather than a permanent process row.

### 2. Signatures

```rust
TimelinePayload::Reasoning(ReasoningPayload { text, is_final })

TimelineConversationTurn {
    live_status: Option<String>,
    process_rows: Vec<TimelineRow>,
    complete: bool,
}
```

### 3. Contracts

- `desktop-model` owns this projection. The GPUI renderer must not inspect ACP
  `session/update` or `agent_thought_chunk` payloads.
- The latest non-empty `Reasoning { is_final: false }` timeline item becomes
  `live_status` while the turn is incomplete and is removed from
  `process_rows`. Select from authoritative items rather than a merged row body,
  so multiple adjacent status updates do not accumulate in the loading label.
- A pending permission label takes precedence over `live_status`; otherwise
  `live_status` replaces the localized default `Thinking...` label.
- Treat `live_status` as Markdown-formatted provider text and project it through
  the shared Markdown parser before rendering the loading label. Progress labels
  render as plain text with exactly one ASCII `...` suffix.
- Empty, whitespace-only, or formatting-only progress text falls back to the
  localized `Thinking...` label. An incomplete turn with an empty streaming
  conclusion row must keep showing that fallback instead of rendering a blank
  response area.
- The projection is cleared when the turn completes, so non-final reasoning does
  not remain in conversation history.
- `Reasoning { is_final: true }` remains a historical process row. Tool, command,
  file, plan, and final Agent content keep their existing canonical renderers.

### 4. Validation & Error Matrix

- Empty or whitespace-only non-final reasoning -> ignore it and use the default
  loading label.
- Markdown-decorated or formatting-only reasoning -> render its parsed plain
  text, or the localized default when parsing produces no visible content.
- Empty streaming conclusion while the turn is incomplete -> keep the progress
  indicator visible with the localized default label.
- Multiple non-final reasoning segments -> show the latest item and
  retain no non-final reasoning process rows.
- Pending permission plus live reasoning -> show the localized waiting-for-
  confirmation label.
- Completed turn -> `live_status = None`; keep only final reasoning history.
- Authoritative last-session state is Idle/Error/Closed/Archived without final
  Agent text -> complete the turn and clear the loading label.

### 5. Good/Base/Bad Cases

- Good: `Planning targeted extraction` replaces `Thinking...` during the turn,
  then disappears when the final answer arrives.
- Base: an Agent that emits no reasoning keeps the localized default loading
  label.
- Bad: the View parses `agent_thought_chunk`, or completed history retains every
  transient reasoning status as a separate row.

### 6. Tests Required

- `vibex-desktop-model` asserts active projection, latest-status selection,
  process-row filtering, completion cleanup, and final-reasoning retention.
- `vibex-desktop` asserts progress suffix normalization and localized waiting
  copy.

### 7. Wrong vs Correct

#### Wrong

```rust
TimelineRowKind::Reasoning => render_process_row(row)
```

#### Correct

```rust
let label = turn.live_status.as_deref().unwrap_or(strings.agent_pending_response);
render_agent_thinking_indicator(&agent_progress_label(label), cx)
```

## Scenario: Stream The Conclusion After Collapsing Process Activity

- `AgentMessageDelta.phase` is the provider-neutral transition signal. Keep
  `Commentary` and unknown-phase Agent text in process history even when that
  text is the current turn tail. Do not collapse process activity for status
  updates, implementation notes, or other intermediate Agent descriptions.
- When the first `FinalAnswer` delta arrives, project that phase into a separate
  streaming `conclusion_row` and collapse process activity before rendering the
  text. Adjacent final-answer deltas append to that row through the bounded
  streaming cache.
- Do not wait for `AgentMessage { is_final: true }` to expose the conclusion.
  The final item reconciles and completes the final-answer row. Providers that
  cannot supply a trustworthy phase retain process presentation until the
  authoritative final item or completed-turn fallback arrives.
- Phase transitions fence Agent text compaction. A final-answer row must not
  include preceding commentary, and the renderer must never infer phase from
  message wording. Explicit commentary is never promoted by the completed-turn
  compatibility fallback; when a turn ends without a final answer, keep that
  text as completed process history and expose no conclusion row.
- An explicit user expansion overrides the collapsed default. Copy, fork, and
  timestamp actions remain hidden until the conclusion row stops streaming.
- Model tests cover commentary-at-tail, commentary-to-final transition, legacy
  fallback, and later-process behavior. Desktop tests cover collapse defaults,
  explicit expansion, and rejection of commentary by the conclusion fast path.

## Provider State

Provider state displayed in the UI should come from Vibex Provider Profiles,
session bindings, capabilities, and health records. Do not mirror native config
files directly into long-lived UI state. Native config import/export is an
explicit action with preview and rollback metadata.

New-session Agent selection is draft-local UI state until the session is
created. Switching an Agent chip on the new-session home may update local
`agentId`, provider profile, model, and command-context derivations, but it must
not immediately write to the global/current-session provider state. Commit the
selected provider only through the create-session draft.

## Derived State

Compute derived badges from server data:

- Project status: Agent running, terminal running, pending permission, Git dirty,
  or sync disconnected.
- Session status: state plus pending permission or failed turn.
- Provider status: selected profile plus latest health probe.

Do not store derived badges as independent mutable state unless there is a clear
cache invalidation path.

## Anti-Patterns

- Do not put authoritative backend data in a global presentation store; reconcile
  it through the injected Backend and domain Controller.
- Do not keep secrets in frontend persisted stores.
- Do not let mobile clients maintain their own session truth.
- Do not update multiple local stores from the same event with duplicated
  switch statements.

### GPUI Parent / Child Entity Updates

When a parent GPUI entity updates a child entity, the child update closure must
not synchronously `read` or `read_with` the parent. The parent entity is already
leased for update, so a reverse read panics at runtime. Snapshot every required
parent-owned value before entering the child update and pass those values into
the child method.

```rust
// Wrong: sync_controls reads workbench while workbench is being rendered.
self.settings.update(cx, |settings, cx| settings.sync_controls(cx));

// Correct: the parent passes an owned snapshot across the entity boundary.
let terminal = self.ui_state.terminal_preferences.clone();
self.settings.update(cx, |settings, cx| {
    settings.sync_controls(&terminal, cx)
});
```

Regression coverage for parent-driven control synchronization must assert that
the child method accepts the required state snapshots and contains no reverse
access to the parent entity.

Entity-backed component delegates follow the same rule. A `TableDelegate` is
called from inside the parent view's update whenever the table state is
created, refreshed, or rendered, so `columns_count`, `rows_count`, `column`,
`render_td`, and `cell_text` must serve data the delegate already owns
instead of upgrading and reading the parent view. Push an owned snapshot
(dimension, sort state, rows) into the delegate through the child entity
update, then re-derive the component from that snapshot — for example
`TableState::refresh` plus `cx.notify()` on the table entity. Safe update
points are the parent's own event handlers and async state transitions, not
`render`.

## Scenario: Interface And Code Font Preferences

### 1. Scope / Trigger

- Trigger: Desktop settings let users choose the workbench UI font and code
  rendering font from locally installed font families and tune numeric font
  size/weight for each surface.

### 2. Signatures

```text
appearance_list_system_fonts() -> string[]
localStorage["vibex.interfaceFont"] -> string
localStorage["vibex.interfaceFontSize"] -> numeric string
localStorage["vibex.interfaceFontWeight"] -> numeric string
localStorage["vibex.codeFont"] -> string
localStorage["vibex.codeFontSize"] -> numeric string
localStorage["vibex.codeFontWeight"] -> numeric string
documentElement.style["--vibex-code-font-family"] -> generated CSS font stack
documentElement.style["--vibex-code-font-size"] -> "<number>px"
documentElement.style["--vibex-code-font-weight"] -> numeric string
```

### 3. Contracts

- The Tauri command returns a best-effort sorted list of font family names. It
  must include safe fallback families so the UI still has options when platform
  font discovery is unavailable.
- The UI may store only one normalized font family name, not a raw CSS
  `font-family` expression. CSS stacks are generated by frontend helpers.
- Font size is stored as a bounded pixel number. Font weight is stored as a
  bounded numeric `font-weight`.
- Code font preferences are separate from interface font preferences. They
  apply to Markdown code, command/detail code blocks, xterm surfaces, and
  Monaco editor options. Plain UI text must keep using the interface font.
- Code font CSS variables are presentation outputs generated from normalized
  preferences. Do not persist CSS variable values as the source of truth.
- Legacy `inter/system/serif/mono` font values and
  `compact/standard/comfortable/large` size values should migrate in the
  read-path without breaking existing local preferences.

### 4. Validation & Error Matrix

- Missing font preference -> default interface font family.
- Missing code font preference -> default monospace font family.
- Empty, too-long, or control-character font family -> default interface font
  family or default code font family for code preferences.
- Missing size preference -> default size.
- Legacy size mode -> mapped numeric pixel size.
- Non-numeric or out-of-range size/weight -> normalized to the nearest valid
  bounded value or default when parsing fails.
- System font discovery failure -> fallback font list, not a settings dialog
  failure.

### 5. Good/Base/Bad Cases

- Good: user picks `Noto Sans` for interface, picks `JetBrains Mono` for code,
  sets code size `14px` and code weight `450`, reloads, and the workbench root,
  Markdown code blocks, terminal surfaces, and Monaco all apply normalized
  values.
- Base: platform font discovery fails; the settings dialog still shows fallback
  options plus the currently selected family.
- Bad: storing `Arial, sans-serif` or any arbitrary CSS string directly in
  localStorage and assigning it to `documentElement.style.fontFamily`.
- Bad: changing code font settings but only updating CSS `font-mono`, leaving
  xterm and Monaco at hard-coded font settings.

### 6. Tests Required

- Run `pnpm --dir apps/desktop typecheck` after settings preference changes.
- Run `pnpm check:frontend` after UI control changes.
- Manually smoke the settings dialog in desktop/browser mode when practical:
  open settings, change code font, code size, and code weight, then verify CSS
  variables/localStorage update and code surfaces remain readable.

### 7. Wrong vs Correct

#### Wrong

```typescript
window.localStorage.setItem("vibex.interfaceFont", "Arial, sans-serif");
document.documentElement.style.fontFamily = storedValue;
```

#### Correct

```typescript
const family = normalizeInterfaceFontFamily(storedValue);
window.localStorage.setItem("vibex.interfaceFont", family);
document.documentElement.style.fontFamily = interfaceFontFamily(family);
```

```typescript
const family = normalizeCodeFontFamily(storedValue);
window.localStorage.setItem("vibex.codeFont", family);
document.documentElement.style.setProperty("--vibex-code-font-family", codeFontFamily(family));
```

## Scenario: Desktop Compound Preview Layout State

### 1. Scope / Trigger

- Trigger: Desktop workbench features add pane/tab preview layouts for files,
  terminals, web pages, or future diff surfaces beside the Agent conversation.

### 2. Signatures

```text
PreviewTabTarget =
  file(path)
  terminal(terminalId)
  git_diff(path, staged)

localStorage["vibex-workbench"].state.previewTabs -> Record<string, PreviewTab>
localStorage["vibex-workbench"].state.previewRoot -> PreviewSplitNode
localStorage["vibex-workbench"].state.previewFocusedPaneId -> string | null
```

### 3. Contracts

- Preview state is local UI state in the workbench Zustand store. It is not
  authoritative file, terminal, Git, or browser state.
- Stable resources use deterministic tab ids: `file:<path>`,
  `terminal:<terminalId>`, and `git:<staged|unstaged>:<path>`.
- Terminal tabs opened in the compound preview are separate UI-owned shell
  surfaces from the Agent composer terminal mode. Do not let a shared terminal
  create mutation auto-select a global terminal id for both surfaces. Track
  composer-owned terminal ids as local UI state and pass filtered terminal
  lists to the composer vs. preview/workbench terminal panels.
- Preview file tabs distinguish three states: temporary preview, normal open,
  and pinned. A single click from the Files integrated panel creates or replaces
  one temporary file preview tab. A double click or explicit open action creates
  a normal open tab, not a pinned tab. Only the user's explicit tab context-menu
  pin action may set `PreviewTab.pinned = true`; pinned tabs remain protected
  from ordinary close, close-other, and close-all actions.
- Persist only lightweight layout and tab targets. File contents stay in the
  existing editor buffer flow; terminal output stays in terminal query state.
  Do not persist unpinned temporary file preview tabs.
- Restored file preview tabs whose editor buffer is missing must re-read the
  file for the current workspace before treating the tab as unavailable.
  Background read completions must be ignored after the user switches
  workspace or closes the restored tab.
- File preview routing must use `FileReadResponse.previewKind` after the file is
  read. Extension hints may select known native formats, but unknown extensions
  and extensionless files must still be read as text candidates; do not gate the
  editor behind a closed text-extension allowlist. A service result of `binary`
  remains binary even when the path has a text-like suffix.
- Preview state can grow large when users keep many tabs open. Components should
  subscribe to specific Zustand fields instead of the entire workbench store,
  avoid per-tab scans of the full tab record during render, and avoid
  synchronous large `localStorage` writes on high-frequency tab state updates.
- Preview tab drag state should keep the active tab id in React state while the
  drag is in progress. `dragover` handlers may use MIME type presence to accept
  local preview-tab drags, but must not depend on `dataTransfer.getData()` being
  readable until `drop`, because some browser/runtime combinations expose the
  payload only at drop time.
- Splitting a preview pane from a single tab may intentionally leave the source
  pane empty so `split right` / `split down` remains visible and actionable.
  Close, close-all, and tab move actions should prune empty panes; split actions
  should not immediately prune away the new layout.
- Tab context-menu close-other and close-all actions are scoped to the tab's
  current pane/group. They must not close matching unpinned tabs in sibling
  panes, while pinned tabs in the same pane remain protected.
- Hydration must normalize persisted tab and split records from `unknown`
  before rendering, dropping malformed targets and invalid pane references.
- Workspace changes must clear preview tabs, preview panes, selected file/Git
  path, selected terminal reference, and editor buffers so relative paths from
  one workspace cannot render in another.

### 4. Validation & Error Matrix

- Missing or malformed `previewTabs` -> empty preview tab record.
- Missing or malformed `previewRoot` -> default single empty pane.
- Pane references unknown tab ids -> drop those tab ids from the pane.
- Persisted tabs missing from all panes -> place them in the first valid pane.
- Focused pane id no longer exists -> focus the first valid pane.
- Empty preview tab record -> hide the preview region so Agent uses the space.
- Persisted file tab with no editor buffer after reload -> issue a workspace
  `file_read`; only show unavailable after the read fails or the tab is closed.
- Opening a second unpinned file preview -> remove the previous unpinned file
  preview from panes and preview tab records.
- Close other tabs from pane A -> close only unpinned pane-A siblings; pane-B
  tabs stay open.
- Close all tabs from pane A -> close only unpinned pane-A tabs; pinned pane-A
  tabs and all pane-B tabs stay open.
- Creating a preview terminal tab -> opens a terminal preview tab without adding
  that terminal to the Agent composer terminal id set.
- Creating an Agent composer terminal -> adds that terminal only to the composer
  terminal id set and keeps it out of preview/workbench terminal panels.

### 5. Good/Base/Bad Cases

- Good: reload restores a file tab and terminal tab in their split panes after
  normalizing the persisted layout, then hydrates the file tab content through
  the normal file-read buffer path.
- Good: clicking file A previews A, clicking file B replaces temporary A,
  double-clicking B opens normal B without pinning it, and right-clicking B to
  pin it protects B from later temporary preview replacement and ordinary close
  actions.
- Good: a preview terminal tab and an Agent composer terminal can run different
  shells/PTYs at the same time; typing in one does not affect the other.
- Good: splitting into two panes and choosing Close All Tabs in one pane leaves
  the other pane's tabs untouched.
- Base: corrupt persisted preview JSON falls back to an empty preview region
  without crashing the workbench.
- Bad: rendering persisted split nodes directly and letting invalid tab ids or
  pane ids reach React.
- Bad: switching projects leaves `file:src/App.tsx` open against the new
  workspace without a fresh file read.
- Bad: the shared `terminal_create` mutation writes directly to a global
  selected terminal field, making preview terminal tabs and composer terminal
  mode attach to the same PTY.

### 6. Tests Required

- Run `pnpm --filter @vibex/desktop typecheck` after changing preview state
  types or actions.
- Run `pnpm check:frontend` after UI wiring changes.
- Browser smoke should cover file tab open, terminal tab open, web URL submit,
  close-all auto-hide, and reload with persisted preview state.

### 7. Wrong vs Correct

#### Wrong

```typescript
const root = persisted.previewRoot as PreviewSplitNode;
renderPreview(root);
```

#### Correct

```typescript
const previewTabs = normalizePreviewTabsRecord(persisted.previewTabs);
const previewRoot = normalizePreviewRootRecord(persisted.previewRoot, previewTabs);
```

## Scenario: Desktop Workspace State Scope

### 1. Scope / Trigger

- Trigger: changing what a session restores when it is selected — the right
  rail, the integrated panel, the multi-tab preview — or adding or reading
  `WorkbenchUiState.workspace_state_scope`, `WorkspaceLayoutState`, or
  `PreviewUiState.layout_scopes`.
- The React/Zustand scenario above is pre-cutover history. This section is the
  current Rust contract: switching a scope parks its column instead of clearing
  it, and the setting decides what a scope is.

### 2. Signatures

```rust
WorkspaceStateScope { Project, Session } // WorkbenchUiState.workspace_state_scope

WorkspaceLayoutState {
    right_rail_visible: bool,
    right_rail_width: f32,
    right_rail_activity_id: Option<String>,
    preview_visible: bool,
    preview_width: f32,
}

DesktopUiStateV1 {
    workspace_layouts: BTreeMap<String, WorkspaceLayoutState>, // parked, by scope key
    preview: PreviewUiState,
    ..
}
PreviewUiState {
    layout: PreviewState,
    layout_scopes: BTreeMap<String, PreviewState>, // parked, by scope key
    ..
}

CodeWorkbenchPersistedState {
    preview: PreviewState,
    preview_layouts: BTreeMap<String, PreviewState>,
    ..
}

CodeWorkbench::sync_workspace(backend, workspace_id, root, state_owner: Option<String>, cx)
CodeWorkbench::restore_persisted_state(preview, state_owner, parked_previews, recovery, workspace_id, ..)
CodeWorkbench::reset_state_scopes(state_owner: Option<String>, cx)

VibexWorkbench::workspace_state_owner(session: &AgentSession) -> String
VibexWorkbench::switch_workspace_layout_owner(owner: Option<String>, cx)
VibexWorkbench::set_workspace_state_scope(scope: WorkspaceStateScope, cx)
```

### 3. Contracts

- One key scopes the whole right-hand column. In `Project` scope the key is the
  session's project checkout (`AgentSession::workspace_id`); in `Session` scope
  it is the session id. `None` means no session owns the column, and a
  workspace change then resets it instead of parking it.
- Project scope is per checkout, not per project. Preview tabs, expanded
  directories, and Git filters are relative to the checkout root, so a different
  worktree of the same project keeps its own column while the sessions of one
  checkout share it.
- Scoped state is: right rail visibility, width, and selected activity; preview
  panel visibility and width; the multi-tab preview layout; and the integrated
  panel presentation — selected file, Git, and terminal, the Git view mode and
  history filter, the Git change selection and expanded trees, the file-tree
  expansions and selected directory, and the file/Git list scroll offsets.
- The live values stay in the fields that already own them
  (`ui_state.workbench.right_rail_visible`, `ui_state.right_rail.selected_activity_id`,
  `ui_state.preview.layout`, `CodeWorkbench::preview`, ...). The parked maps hold
  the other scopes; `layout_scopes` never contains the live owner's key.
- Switching scope parks the live column under the outgoing key and adopts the
  incoming one. No tab is closed and no selection is dropped by the switch.
- `sync_workspace` compares the owner even when the workspace is unchanged,
  because two sessions can share one workspace and still switch scope.
- A column opened while no session owned it belongs to the workspace on screen:
  the first session of that workspace adopts it when it has nothing parked of
  its own, and a parked scope always wins over it.
- The startup restore installs the persisted column under the key the state was
  saved with. Project scope falls back to the persisted selected workspace
  because the session list is still empty on the first frame.
- Changing the setting re-keys. Parked columns were keyed by the previous scope,
  so none of them can be matched under the new one and they are dropped; the
  live column stays on screen and becomes the selected session's state.
- Parking clears `fullscreen_tab_id`: fullscreen is panel view state, not scope
  state.
- Loaded status, history, diffs, and file entries are **not** scoped. They belong
  to the workspace on screen and every scope looking at it shares them; a
  restored expanded directory only triggers its own listing load.
- Tab-keyed surfaces (diff and commit list state, reveal requests, preview
  errors) are cleared on every scope change. `schedule_restore_hydration`
  re-reads the adopted layout's files, diffs, commits, and terminals, and a
  hydration pass queued for a previous scope is discarded
  (`preview_layout_generation`) instead of opening the previous scope's files.
- An empty scope is not parked: a preview with no tabs and a panel with nothing
  selected, expanded, or scrolled is dropped, and a right-hand column with both
  panels hidden is dropped. Parked maps are bounded to `SCOPED_LAYOUT_LIMIT`.
- A parked preview remembers its workspace, so a file rename or delete updates
  the live preview and the parked previews of the current workspace only. The
  association is in-memory; a restored layout records it again when it is next
  parked.
- Persisting writes the live preview under its owner plus every parked preview,
  and every parked right-hand column, so a restart restores each scope.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Persisted state without `layoutScopes` or `workspaceLayouts` | Decode with empty maps |
| Parked key that is blank, a preview with no tabs, or a column with both panels hidden | Dropped during normalization |
| Parked preview with unpinned temporary tabs | Temporary tabs dropped on persist, as for the live layout |
| More parked layouts than `SCOPED_LAYOUT_LIMIT` | Drop the layouts whose newest tab is oldest |
| Parked preview references a deleted session or workspace | `cleanup_stale_ids` drops the layout |
| Parked preview references a deleted terminal | That terminal tab is dropped and the layout re-normalized |
| Parked column references a deleted session or workspace | `cleanup_stale_ids` drops the column |
| No selected session, workspace changes | Clear the live column; park nothing |
| Owner unchanged but the workspace changed | Keep the parked column for the next switch back and show an empty one |
| The scope setting changes | Drop every parked column, keep the live one under the new key |
| File renamed or deleted in the current workspace | Update the live preview and the parked previews of that workspace only |

### 5. Good/Base/Bad Cases

- Good: with Per project, two sessions of one checkout share the rail, the panel
  selection, and the preview tabs; with Per session, each session restores its
  own.
- Good: expanded directories, Git history filters, and list scroll offsets come
  back with the session that set them.
- Good: a file opened while no session is selected is still open after the first
  session of that workspace is selected.
- Base: a session that never opened the column shows the empty preview state and
  the default panels.
- Bad: resetting the column on every session switch; scoping loaded status,
  history, or diffs so two sessions of one workspace disagree about the
  workspace; re-keying parked columns silently when the setting changes; or
  carrying a column into another checkout.

### 6. Tests Required

- `cargo test -p vibex-desktop-model --locked` covers the scope enum, layout
  scope JSON round-trip and legacy decode, normalization and limits, and stale
  session/workspace/terminal cleanup.
- `cargo test -p vibex-desktop --locked --lib preview_layout` covers park/adopt
  across scopes, persisted state carrying every layout, unowned adoption, and
  rename and delete staying inside the parked previews of the current workspace.
- `cargo fmt --all -- --check` before commit.

### 7. Wrong vs Correct

#### Wrong

```rust
// Every session switch closes the previous scope's column.
self.preview = PreviewState::default();
self.ui_state.workbench.right_rail_visible = false;
```

#### Correct

```rust
self.park_state_layout();
self.state_owner = state_owner;
let parked = self.take_parked_state_layout();
self.preview = parked.preview;
self.apply_panel_presentation(parked.panel);
```

## Scenario: Seamless Runtime UI And Durable Composer Recovery

### 1. Scope / Trigger

- Trigger: Desktop or Remote lets a user change Agent/authentication-source/model/Effort/Mode
  while preserving one logical session and accepting ordinary messages during
  runtime preparation.
- Server selection, lifecycle snapshots, and durable submissions are separate
  authoritative projections. React state is presentation only.

### 2. Signatures

```text
RuntimeSelectionOverlay { idempotencyKey, desired }
RuntimeViewFence { sessionId, bindingId, activationGeneration }

mergeAuthoritativeRuntimeSelection(current, incoming) -> state
matchingRuntimeAttachment(snapshot, fence) -> attachment | null

SubmissionLocator {
  connectionScope, sessionId, messageIdempotencyKey,
  desiredRuntime, createdAtMs
}

Desktop history attach role -> viewer
Remote history attach role  -> viewer
```

### 3. Contracts

- A selector gesture immediately creates a complete desired selection overlay
  and one stable idempotency key. It never invents a revision, effective
  selection, binding, generation, or switch result.
- Authoritative merge accepts a greater `selectionRevision`, or the same
  selection revision with a non-older `sessionRevision`. CAS failure clears the
  matching overlay and refetches instead of displaying a technical conflict.
- Desktop keeps normal runtime preparation presentation-transparent: the
  selector shows the desired choice, while `WaitingForCurrentWork` and
  `Preparing` render no top status banner regardless of duration. Only
  `FailedUsingPrevious` may render an actionable recovery row, and it must not
  expose spawn/resume/bridge/commit internals.
- Current message/tool/permission projections are accepted only from the exact
  `sessionId + bindingId + activationGeneration` snapshot. A mismatch clears
  live state and triggers selection/snapshot recovery. Historical Timeline
  items remain valid logical-session history.
- Desktop uses event-assisted recovery plus bounded polling and a Viewer lease
  for selected-session history. Remote uses cursor polling and a Viewer lease.
  Message or command work materializes through the backend worker path; merely
  selecting history never requires runtime ownership. Stream reset or epoch
  change discards the cursor and refetches; push delivery is never correctness
  proof.
- Ordinary send calls the durable send API directly with the displayed desired
  runtime and a stable message idempotency key. It does not await the switch and
  is not disabled by another pending submission.
- When an ordinary Composer action enters durable send, Desktop immediately
  projects the captured user message and a presentation-only running Agent turn
  before spawning the durable send future. Runtime switching, Context Bridge
  preparation, Ready convergence, and prompt dispatch remain background work.
  The projection never mutates the authoritative Timeline: a matching persisted
  user row replaces it. A terminal send failure clears the local running state
  but retains the captured user projection so the error cannot swallow the
  message that caused it; explicit cancellation may still remove the projection.
- If the user interrupts that turn before initial runtime preparation reaches
  provider dispatch, Desktop removes the optimistic row and pending Agent state
  when the durable cancellation completes, without presenting the intentional
  `message_submission_interrupted_before_dispatch` outcome as an initial-message
  failure. Runtime preparation may continue independently for later prompts.
- Local/session storage may persist only the bounded locator and runtime client
  handle. Prompt text, attachments, tokens, secrets, raw errors, native ids,
  and live binding data must not be persisted there.
- Queued/sending/failed/ambiguous states render beside Composer, not as
  synthetic Timeline items. Ambiguous dispatch is never replayed
  automatically. Agent history attribution comes from the item's safe
  execution attribution, never the current selector.
- `InputEvent.inputType` is not guaranteed for autofill, automation, or every
  WebView synthetic event. Test its runtime type before string operations in a
  contentEditable `beforeinput` handler.

### 4. Validation & Error Matrix

- Same desired selection -> local no-op and no new switch request.
- Stale authoritative event -> ignored by revision merge.
- Snapshot binding/generation mismatch -> reject live projection and refetch.
- Cursor reset/stream id change -> clear cursor/snapshot, refetch selection,
  and reattach.
- Authentication-required failure -> retain effective runtime and open the
  selected source's login or Provider configuration recovery.
- Final transient failure -> retain effective runtime and offer an explicit
  retry when a target is remembered.
- Terminal message submission failure -> clear pending Agent state but keep the
  captured user message visible until an authoritative matching row replaces it
  or an explicit cancellation removes it. The projection store keeps one row per
  unsent submission rather than one row per session, because a refused send
  writes no authoritative `user_message` item: a later send in the same session
  replaces nothing, and the older row stays on screen until its own Retry or
  Discard. Retry, Discard and the `recoverable` test all address a row by its
  submission key, never by session id. A session's first message is projected
  under the same key its durable submission uses, and its locator is registered
  like any other send's, so a refused first message reaches the same row instead
  of an empty transcript and an unactionable notification.
- Terminal message submission status row -> every terminal outcome, `Failed`
  included, paints the refusal icon and its dismiss (and, when the optimistic
  draft is still held, retry) controls. A row that only offers `Cancelled` a
  close button leaves a refused send with a spinner and no way out. Once the
  row is observed terminal it also stops being polled: a terminal submission
  has nothing left to observe, and re-reading it re-added the dismissed row.
- Ambiguous message dispatch -> show uncertain delivery and never auto-resend.
- User interrupt before initial prompt dispatch -> clear the optimistic turn and
  show no failure notification; do not claim that the provider was interrupted.
- Missing `beforeinput.inputType` -> treat as an unclassified insertion event;
  do not throw or suppress input.

### 5. Good/Base/Bad Cases

- Good: a user selects another Agent, immediately sends two messages, reloads,
  and sees the selector, live activity, and ordered submission states converge
  from backend revisions without duplicate prompts.
- Base: a switch completes inside 400 ms and the UI moves directly from the old
  effective label to the new one without flashing a pending row.
- Bad: optimistic UI changes effective state, writes a fake authoritative user
  Timeline row, waits for runtime readiness before projecting the captured user
  turn, stores message text in localStorage, or applies an old attachment
  snapshot to the new generation.

### 6. Tests Required

- Shared unit tests cover revision ordering, overlay reconciliation, Catalog
  grouping, exact fence rejection, status presentation, locator sanitization,
  bounds, TTL, and deduplication.
- Desktop tests cover synchronous optimistic user-turn plus pending-Agent
  projection before the background durable send, authoritative replacement
  without duplication, failure retention, and explicit cancellation cleanup.
- Desktop/Web typechecks and builds cover generated contracts and controller
  wiring; lint must report no unsafe casts or suppressed errors.
- Browser checks exercise preparing, queued, settled, read-only, and recovery
  controls at desktop and 390 px widths, including dark mode, console errors,
  and horizontal overflow.
- Backend suites remain the authority for CAS, at-most-once prompt dispatch,
  authorization, error projection, and secret redaction.

### 7. Wrong vs Correct

#### Wrong

```typescript
setEffective(selection);
await switchRuntime(selection);
appendOptimisticTimelineMessage(text);
await sendMessage(text);
```

#### Correct

```typescript
setOverlay({ idempotencyKey, desired: selection });
setDesiredRuntime({ expectedRevision, expectedSelectionRevision, desired: selection });
registerSubmissionLocator({ sessionId, messageIdempotencyKey, desiredRuntime: selection });
projectOptimisticUserTurn({ sessionId, text, attachments });
sendMessage({ sessionId, messageIdempotencyKey, desiredRuntime: selection, text });
```

The backend revisions and durable submission state later replace presentation
overlays; no local state declares commit or delivery.

## Scenario: GPUI Agent Workbench Projection And Session Fencing

### 1. Scope / Trigger

- Trigger: the native GPUI desktop renders Agent project/session navigation,
  timeline rows, runtime controls, permissions, and Composer submission through
  the shared desktop runtime.
- This is a cross-layer contract: `desktop-model` owns deterministic projection,
  `desktop-runtime` exposes typed services, and the GPUI entity owns only
  view-lifetime tasks, focus, scrolling, and overlay state.

### 2. Signatures

```text
project_sidebar_rows(sessions, SidebarState, query) -> Vec<AgentSidebarRow>
SidebarState::move_row_relative(moving_id, target_id, after) -> bool
timeline_rows(items) -> Vec<TimelineRow>
timeline_conversation_turns(items, session_state, pending_turn_active)
  -> Vec<TimelineConversationTurn>
TimelineModel::replace_authoritative(session_id, items)
TimelineModel::apply_live(TimelineLiveEvent) -> changed
TimelineModel::mark_lagged()

MarkdownViewState::should_virtualize_blocks() -> bool
MarkdownVirtualFlow {
  outer_scroll_content_mask, estimated_total_height,
  measured_top_level_block_heights, overscanned_visible_range
}

AgentSessionViewCacheEntry {
  timeline, runtime_selection, timeline_follow, timeline_scroll,
  collapsed_timeline_rows, timeline_process_expansion
}

DesktopPollingPolicy {
  timeline_fallback_ms: 300,
  runtime_events_ms: 2000,
  attach_heartbeat_ms: 30000
}

MessageSubmissionCoordinator::submit(SendAgentMessageRequest)
AgentManager::get_session(session_id) -> AgentSession

Composer submission completion order:
  submit result -> authoritative AgentSession snapshot
                -> clear local pending -> recovery policy

RuntimeCascadeProjection::from_catalog(catalog, desired)
  -> RuntimeCascadeProjection

ComposerUiState {
  runtime_selections_by_agent:
    BTreeMap<AgentId, SessionRuntimeSelection>,
  runtime_selections_by_model:
    Vec<SessionRuntimeSelection> // max 256, identity = Agent/AuthSource/Model
}

ComposerGeometry {
  input_bounds, runtime_trigger_bounds
}

RuntimeMenuPlacement { anchor, height, trigger_offset }
```

### 3. Contracts

- GPUI must render stable virtual sidebar/timeline rows projected by
  `desktop-model`; GPUI entities must not become a second timeline, permission,
  ordering, or runtime authority.
- Selecting a session increments a view generation before starting fetch,
  polling, heartbeat, command discovery, or mutations. Every session-scoped
  completion checks that generation before changing the active timeline,
  runtime selection, error, Composer, focus, or pending state.
- A session switch clears view-local pending state from the previous generation.
  The durable backend operation may finish, but its stale completion cannot keep
  the newly selected session disabled or replace its state.
- Initial load starts generation-fenced sibling work for the Viewer lease,
  authoritative timeline, and runtime selection. Only the authoritative timeline
  controls `agent_loading`: Viewer heartbeat, runtime catalog/model probes,
  and terminal metadata must not delay persisted history. After the timeline is
  ready, merge live events with the 300 ms timeline fallback and 2-second runtime
  poll. Sequence gaps, lag, or cursor reset mark the model for authoritative
  refetch; push delivery alone is never correctness proof.
- The full-window GPUI startup brand overlay is one-shot local UI state, separate
  from `agent_loading`. Dismiss it as soon as the authoritative `DesktopRuntime`
  reaches `Ready`, or when runtime startup fails. Initial overview and complete
  authoritative timeline restoration continue under their workbench loading and
  error states; they must not retain or reopen the brand overlay. Later session
  switches must not reopen it either.
- Switching sessions detaches the previous Viewer and starts the configured
  30-second heartbeat for the selected session. Polling and heartbeat intervals
  come from `DesktopPollingPolicy`, not view-local constants.
- Correlation ids are not a streaming-text boundary: ACP chunks may omit them or
  assign a different provider correlation to each chunk. Adjacent deltas of the
  same stream type merge while execution attribution remains compatible; a User,
  another event type, or conflicting attribution fences the merge. An adjacent
  compatible final Agent message replaces the streaming body while retaining the
  first row id and the row's inclusive sequence range.
- An append-only live batch may update only the final projected Turn when the
  session identity, item identity, and sequence values are strictly contiguous
  and no authoritative refetch is pending. A missing sequence, reconnect marker,
  replacement, attribution change, or non-delta snapshot must abandon that fast
  path and rebuild from the authoritative timeline. A merged streaming row keeps
  at most its first and last source item ids; `turn_item_count` and the inclusive
  sequence range retain the count and navigation semantics without one heap String
  per token.
- One operation is one row in every row projection, not only inside a Turn. A
  provider narrates a tool call, command, file operation, or search as a run of
  items under one identity — the same call id with a growing payload — and
  `timeline_rows` folds them: the newest item supplies title, body, and status,
  the row keeps the place and first sequence it opened at, and `item_ids` stays
  bounded to the first and last source item. Folding is scoped to one turn,
  because an id is only unique inside the turn that issued it; a later turn that
  reuses an id keeps its own row. Without this a streamed tool call draws one row
  per chunk for every client that reads rows directly (the TUI builds its
  transcript from `TimelineModel::rows()`), and the chunk count inflates the
  collapsed-run `+N` summary.
- Streaming row height estimates keep a compact text-metrics accumulator. After
  the first full scan, each accepted delta updates only the appended chunk;
  replacement/final snapshots clear the accumulator before measuring the new body.
  The incremental estimate must remain equivalent to the bounded full estimator,
  including newline wrapping and workspace-link affordances.
- Turn projection treats a persisted `error` as the conclusion of a completed
  display turn. Later Agent/Provider output starts a continuation turn even
  when the provider used a hidden prompt and no new `user_message` exists.
  Permission resolutions remove their request id from the turn's pending set.
  Project each permission row's pending state from its own request id and the
  matching resolution, independently of the turn-level pending flag. The turn
  flag answers whether any request still blocks the turn; it must not keep an
  already resolved card actionable while a sibling request remains pending.
  Track the turn's boundary-error state incrementally as items are appended;
  rescanning the turn's already-collected items for every later item makes
  projection quadratic in the streaming item count.
- Timeline rows carry stable turn metadata (`turnId`, item count, failed,
  pending-permission, and conclusion) so virtual cards can expose conclusion
  and failure state without reparsing the full transcript in the renderer.
- `TimelineConversationTurn` owns the User bubble, compacted process rows,
  consistent execution attribution, conclusion, and completion state. GPUI
  virtualizes Turns, keeps an active Turn's process open, defaults completed
  process history closed, and never repeats Agent/Streaming attribution per
  delta row.
- Turn virtualization is not sufficient for one extremely tall Agent message or
  reasoning thought. Long `MarkdownPresentation::Agent` and
  `MarkdownPresentation::Thought` documents must additionally virtualize
  top-level Markdown blocks against the outer timeline content mask, retain a
  bounded overscan window, and converge estimated block heights to measured
  heights. The virtual flow reserves the complete document height and continues
  to use the timeline's one vertical scroll handle; it must not add an inner
  height cap or nested vertical scrollbar. Short Agent/Thought messages and
  non-streaming document surfaces (`MarkdownPresentation::Document`) keep the
  full-render path. Markdown above the synchronous parse budget parses in the
  background and applies only the latest generation.
- Copying a complete streaming Markdown source is throttled per row (time and
  byte thresholds) while deltas arrive; a final or non-streaming row refreshes
  immediately. The expanded live reasoning body has no `TimelineRow` and must
  share the same throttled snapshot window, keyed on its own stable identity, so
  an animated repaint or a fast delta stream cannot hand the whole growing
  thought to a `MarkdownView` on every frame. Markdown and tool-card projection
  caches are both bounded by an entry limit and a resident-byte budget, and a
  single oversized active value may remain as the sole cached entry without
  allowing older entries to grow unbounded.
- Collapsed reasoning previews and tooltips are derived once per stable row
  revision and reused across animated repaints. The expanded reasoning path
  delegates parsing to the keyed background `MarkdownView`; it must not parse
  the same source synchronously before deciding which disclosure state to show.
- A GPUI User bubble uses one full-width `flex + justify_end` wrapper and an
  intrinsic-width, non-shrinking bubble with a bounded maximum width. Keep its
  text body as an intrinsic child and do not apply
  `gpui_component::ScrollableElement::overflow_y_scrollbar`; a `size_full`
  wrapper around the body lets an auto-width bubble collapse to a padding-only
  vertical pill even while the virtual Turn reserves the expected height. Do
  not wrap the bubble in a second full-width horizontal flex either. Cap the
  body at the width the pill's content box settles on
  (`user_message_body_max_width`): the pill hugs its content, so an
  unconstrained body lets taffy resolve the pill's height from an intrinsic
  pass that wraps at a different width than the content box the text finally
  paints in, leaving the pill one wrapped line short and the library's content
  surface clipping it. A definite cap keeps `min(max-content, cap)` identical
  in both passes. Unknown widths — the first frame before the timeline reports
  its layout, and the child-agent panel, which owns its own width — stay
  uncapped.
- Opened sessions use a bounded 6-entry LRU presentation cache. Before a switch,
  snapshot the current `TimelineModel`, runtime selection, follow/scroll state,
  and disclosure state; restore a cached target synchronously with no loading
  blank, then replace it from the complete authoritative prefix in the
  background. A cache is display optimization only and never advances authority
  or bypasses generation fencing.
- The session presentation cache also enforces a total resident-byte budget. Its
  entries carry a precomputed weight from timeline/presentation strings and
  containers, so eviction does not serialize or rescan inactive conversations;
  an individual session over the budget is rendered from storage and is not
  retained in the cache.
- The desktop runtime event bridge drains a bounded batch of queued signals per
  GPUI update. Contiguous `DesktopEvent::Timeline` values for the selected
  session go through one `TimelineModel::apply_live_batch`; plan reconciliation,
  derived Turn projection, row-size rebuilding, follow-state updates, and root
  notification run once per batch. Non-timeline events fence batches so their
  original ordering remains observable. Background-session timeline events are
  discarded before projection and do not repaint the selected workbench. The
  runtime-to-GPUI channel is bounded and applies sender backpressure; if the
  upstream broadcast then reports `Lagged`, the existing authoritative-refetch
  path restores correctness instead of allowing queued event memory to grow.
- Root workbench layout must not observe or tracked-read the complete
  `CodeWorkbench` entity. The child emits a narrow `CodeWorkbenchEvent` only for
  parent-owned layout changes such as Preview fullscreen; the root mirrors that
  scalar state. Stable, fixed-size child entities (`CodeWorkbench`, right rail,
  Management, Usage, Terminal, PDF, and Office surfaces) render through GPUI
  `Entity::cached(StyleRefinement::default().size_full())` boundaries so child
  notifications do not rebuild unrelated parent element trees.
- Preview full screen must not re-host the editor panel. The panel keeps its
  docked slot and its right edge, and the slot widens over the workbench column,
  so the left seam is the only thing that travels — right-to-left on the way out,
  left-to-right on the way back in — and the editor is never painted twice. The
  slot takes whatever the columns beside it leave, so a sidebar or rail toggled
  while the panel is full screen cannot push the row past the window. While the
  seam travels, the page it passes is drawn at the column's own width under it and
  rides with the slot; a docked pane's animation state reports the end of its
  tween through a settle timer, which is what tells the shell to drop that page.
- The unfiltered sidebar project/workspace/session projection is cached behind
  an explicit revision and shared as `Rc<Vec<SidebarProjectProjection>>`.
  Authoritative workspace/session/context replacement, pin changes, and
  project/session ordering invalidate it. Rendering consumes projections by
  reference; query-filtered projections remain uncached because their input is
  transient.
- A vertical sidebar that uses GPUI `ScrollAnchor` for nested session rows must
  constrain the resulting `ScrollHandle` correction to the Y axis. GPUI's
  anchor computes both coordinates from the row origin, so sidebar padding can
  otherwise produce a negative X offset and clip the entire session list. When
  locating a row whose collapsed ancestors were just opened, defer the anchor
  request until the expanded layout has rendered, then restore the horizontal
  offset to zero.
- Editor keystrokes update the editor entity immediately but debounce the full
  recovery snapshot by 200 ms. Ordinary layout persistence reuses the last
  recovery snapshot and must not walk every dirty buffer. Recovery buffers use
  shared immutable storage when `DesktopUiStateV1` is cloned for the throttled
  writer, while serde preserves the existing JSON array contract. Successful
  save, force-close/discard, rename/delete, and workspace reset refresh recovery;
  app quit synchronously captures the latest buffers before the final flush.
- Embedded terminals poll only while visible. Preview activates the terminal
  selected in every visible split pane; Composer activates only its selected
  terminal while terminal mode is on. Hidden surfaces cancel polling and cursor
  blink tasks. A visible terminal polls at 16 ms while output changes, then
  backs off to 100 ms after four idle snapshots; repeated identical errors do
  not notify again.
- Timeline fallback polling resets its idle counter after content and backs off
  exponentially after repeated empty polls, capped at two seconds. Files and Git
  refresh loops use the actual rendered surface visibility: hidden surfaces skip
  normal refresh work and only perform the low-frequency 30-second check; opening
  a surface triggers an immediate refresh.
- Session full-text search builds its timeline index only for the open search
  dialog and clears the index/task while advancing its generation when the
  dialog closes, so a closed search cannot retain every session's message text
  or accept a stale indexing completion.
- Turn-preview summaries use a strict UTF-8 source budget (8 KiB), node budget,
  and workspace-resource budget. The full selected-session timeline remains
  authoritative; only the compact preview is truncated and bounded.
- A compact Turn preview rail derives one slot per user turn from the session's
  turn index (`FetchTurnIndexRequest`), not from the loaded window. The window
  is bounded, so numbering from it renamed turns on every scroll and could not
  show a turn the reader had not loaded; the index carries the turn count and a
  bounded label per turn, paged from the newest end and refreshed by one page
  once a turn newer than the index appears. Only turns anchored by a user
  message are numbered: a continuation turn — auto-continue, or an explicit
  continue after a failed turn — carries no user message and belongs to the user
  turn that triggered it, so the rail folds it into that turn instead of giving
  it a slot and a number of its own. Slots beyond the drawn bound are sampled,
  never truncated: a sampled slot keeps the real turn and number it stands for,
  so the strip still covers the whole conversation while its per-frame element
  cost stays bounded.
- Activating a slot scrolls the virtual list to that turn when the window holds
  it and marks the reader away from the bottom. A turn above the window is
  reached by paging history toward it — one bounded page per read, then the same
  scroll once it lands; the read is a reader gesture, so the bottom-follow
  prefetch gate does not refuse it. Activation must not mutate timeline items,
  turn grouping, or authoritative cursor state.
- A slot for a turn the window does not hold is labelled from the index and
  reads its prompt back on demand. The index label is one line, so it is used
  as the card's title and not repeated as its body; the body is the detail read
  for that turn's sequence.
- The rail reports the reader's position as well as the pointer's. Every slot
  whose turn the timeline viewport currently shows is lit, resolved from the
  scroll handle the virtual list tracks plus the row-height table — the same
  offset/padding pair the scroll anchor uses — so a viewport that straddles a
  turn boundary lights each turn it holds at once instead of only one. The
  hovered slot still outranks the reading emphasis for its own slot and owns the
  preview card, and the reading emphasis outranks the pointer's neighbourhood
  fade.
- The rail's preview card is mounted inside the hovered slot, so moving the
  pointer from one tick to the next remounts it under a different slot id. Its
  content is rebuilt for the newly hovered turn, but the card must not carry an
  id-keyed entrance transition: that oneshot restarts from transparent on every
  remount, so sweeping along the rail blinked the card out and back in instead of
  swapping its content. The rail's own reveal is the only entrance the card takes
  part in; a slot switch repaints the card at full opacity with the new turn's
  title, summary and files.
- Session-row rename/delete controls capture the target `VibexSessionId` before
  opening their dialog and call the typed manager mutation for that id. They must
  not silently retarget the currently selected session; successful non-selected
  mutations refresh the session list while preserving the active generation.
- A session row a mutation removed optimistically is hidden by an id set, not by
  the row being absent from the authoritative list, so the bookkeeping has to
  end with the mutation wherever the removal is provisional. Deleting is
  terminal: the id hides the row from every authoritative list, archived page,
  live snapshot, poll response and registry page while the mutation is in
  flight, and the answer that confirms the deletion promotes it to a
  process-lifetime tombstone. That tombstone must survive the reconciliation
  load which drops the optimistic mark, because reads issued around the deletion
  still describe the row and would otherwise rebuild it on the sidebar right
  after it was deleted. A deletion the runtime rejects restores the row: the id
  stops being hidden, and the load that follows puts it back. Archiving is
  reversible: its id is dropped the moment the archive settles, because the
  ordinary session list already omits archived rows and a mark left behind would
  also keep filtering out the restore that follows — the restored row would
  never reach the sidebar.
- The global short action lock is owned by the mutation operation, not by the
  selected-session view generation. Every taker — rename/delete (including
  optimistic batch delete), Composer/preview terminal create and teardown, shell
  switch, permission and elicitation resolution, session interrupt, and session
  fork — releases `agent_action_pending` unconditionally, before any
  `session_generation` or selected-session fence; generation fencing applies only
  to active-view data and error updates. A deletion can refresh the sidebar and
  select a replacement session before its backend completion arrives, and a fork
  navigates to the session it just announced inside the same operation, so that
  navigation must not strand the global lock or disable unrelated session,
  Composer, or new-session controls.
- Session-row context menus reuse those captured typed targets. Pin/unpin must call
  the same persisted `SidebarState` mutation as the inline pin button; menu actions
  must not maintain a second pin projection or infer the target from selection.
- A session-row fork follows the same target rule and forks the row's own
  session. A list row has no timeline position to cut at, so the item sends
  `ForkAgentSessionRequest::AT_TIP` and the authority resolves it to the
  source's current end sequence in the same read that copies the range; only
  the sentinel is resolved, so a caller that named a real out-of-range sequence
  still fails. A fork opens when it exists unless the user navigated away while
  it was being created, which is why the operation captures the selection and
  generation at request time instead of reading the row back afterwards.
- A session row sizes its trailing time/status column to its own content, so a
  long title ellipsizes as late as possible against the visible status. The
  hover action cluster is the only fixed-width slot, and it paints the row's
  live background so hovering covers the title's tail with the exact color the
  row paints at every frame of the hover wash. Do not reserve the action-slot
  width on the status column: that truncates long titles while the buttons are
  hidden and leaves dead space next to the title.
- A pinned session row keeps reporting its own state. The compact state mark —
  spinner while the Agent works, attention glyph while it is parked on the user,
  dot for the states a dot can carry — renders in the lane left of the pin mark,
  and the pin mark owns the column's trailing slot. Pinning a session must never
  hide whether it is still working. The wide members of the column (the state
  chip and the relative time) stay unpinned-only so the pin does not push them
  into the title. The whole column yields to the hover action cluster in every
  row, pinned included: that cluster's own pin button carries the pinned mark in
  the warning color while the pointer is on the row.
- Session-row drag/drop carries the typed session id, project id, and pin band. A
  direct row-to-row reorder may target only another session in the same project
  and pin band; a folder drop may change the parent only inside that same project.
  The deterministic `SidebarState.row_order` and sidebar-organization placement
  mutations own insertion, and the UI persists them only after a real move.
- A session absent from persisted `SidebarState.row_order` is newly discovered.
  Sort newly discovered sessions by recency ahead of manually ordered sessions in
  the same pin band, while pinned sessions remain above unpinned sessions.
- `SidebarUiState.session_order_anchored_at_ms` records the wall-clock of the
  last deliberate manual session arrangement. A session listed in
  `session_order` keeps its manual position only while inactive since that
  anchor; a listed session whose `last_message_at_ms` postdates the anchor
  re-sorts by recency above the frozen band, exactly like a newly discovered
  session. Without this promotion, a long-running conversation stays frozen at
  its stale manual position and appears to sink "to the back" while it runs.
  The serde default (`0`) promotes every persisted entry, so legacy state
  degrades to pure recency until the next deliberate arrangement. When a drag
  re-snapshots the manual band, rebuild it from the order the user currently
  sees (the projection order) instead of appending missing ids to a stale
  band tail — appending would demote the visible top cluster to the bottom.
- GPUI dispatches a typed `on_drag_move` callback to every rendered target that
  listens for that drag type. A row that does not contain the pointer must not
  clear the shared reorder target established by the row that does contain it.
  Keep the last valid preview order, widen row hit testing across the inter-row
  gap, and commit that preview from the drag source's inside/outside mouse-release
  handlers instead of requiring the animated target row to remain under the
  pointer. Project reordering may transiently collapse project children so target
  geometry stays fixed; restore the persisted collapsed state after release.
- When runtime selection is `failed_using_previous`, Retry re-enqueues the
  remembered desired selection through the durable selector, while Reset
  requests the effective selection. Neither action mutates effective state
  optimistically.
- Runtime controls derive an Agent → authentication source → Model → Reasoning
  Effort → Mode cascade from `SessionRuntimeOptionCatalog`. New-session UI may
  omit the Agent level, while current-session UI keeps it. Each visible choice
  maps back to a complete `SessionRuntimeSelection`; source summaries remain
  visible even when their model options are unavailable, and the selected
  request still goes through the durable runtime-selection service.
- Reasoning Effort selector names derive from the catalog value (`low` -> `Low`,
  `medium` -> `Medium`, `xhigh` -> `XHigh`), never from the explanatory
  description. Known levels render from lower to higher depth
  (`none/minimal/low/medium/high/xhigh/max/ultra`), followed by unknown values in
  deterministic order. Do not insert or retain a synthetic `Default` effort;
  `reasoning_effort = null` continues to mean the Adapter's converged default.
- Mode choices are exactly the values advertised by the runtime catalog. Do not
  inject a null-selection `Default`; an Agent-advertised mode whose id is
  `default` remains a normal real choice. ACP `SessionMode` exposes id, name,
  description, and opaque `_meta`, but no risk level. Do not infer danger from
  mode ids/names/descriptions or `_meta`, and do not apply warning colors until
  a provider-neutral typed risk field exists.
- `DesktopUiStateV1.composer.runtime_selections_by_agent` persists the most recent
  complete selection per Agent so Agent A -> B -> A restores the last route.
  `runtime_selections_by_model` additionally persists at most 256 selections by
  exact Agent/AuthSource/Model identity, so choosing a Model restores its own valid
  Effort/Mode/feature values even after selecting another Model. Explicit
  new-session choices and successful in-session runtime changes update both
  projections. Existing per-Agent values seed the per-Model collection during
  normalization for backward compatibility. Every restore is revalidated against
  the current catalog before it reaches a selector or mutation. Persist only
  catalog-backed Toggle/Select feature values; freeform String feature values may
  contain user content and remain view-local.
- Async in-session preference writes carry a per-Agent intent epoch. A completion
  persists only while its epoch is still current, so an older switch cannot
  overwrite a newer choice; activity for another Agent does not invalidate it.
- Above the compact breakpoint, the runtime trigger visibly renders
  `authentication source / Model`; compact icon-only triggers keep the same
  complete value in their tooltip. Rendering only the Model name is ambiguous
  when two sources expose similarly named Models.
- Composer terminal controls own only a filtered terminal-id list and selected
  id. Create goes through the typed desktop runtime terminal facade and persists
  metadata; switch changes the Composer selection without auto-selecting a
  preview/workbench terminal tab. Terminal metadata refresh is best effort and
  must not prevent the authoritative session timeline/runtime load. PTY/xterm
  rendering remains a native-surface responsibility.
- Image attachments remain typed Composer nodes. Image tokens use MIME/path
  detection for compact and Dialog previews, generate a bounded escaped
  `file://` Markdown reference on explicit insertion, and save collision-safe
  copies under the isolated desktop home without mutating the source file.
  Native image chooser results, clipboard image entries, dropped paths, and
  bounded HTML `data:image/*;base64` payloads converge through the same typed
  attachment path; unrecognized clipboard text remains ordinary Composer text.
- Inline attachment marker ranges contain only non-breaking word characters;
  insertion padding stays outside the marker and is removed from the submitted
  text. Root-level token overlays render only when the marker's buffer row is in
  `InputState::visible_row_range` and its bounds still overlap the textarea's
  viewport. It is a mistake to require the complete box to fit: the textarea
  paints marker text for every row with even one pixel in view, so a row clipped
  by the top or bottom edge would keep its raw `attachment_…_vbx` glyphs while
  losing the chip that covers them. Test overlap, not containment. Measure the
  box against the frame `range_to_bounds` reports in — `InputState::input_bounds`,
  which is the textarea's own unscrolled frame — not against a separately tracked
  wrapper slot, whose padding and scrolling make it a different origin. Never
  trust `range_to_bounds` alone for an offset above the visible prefix, and never
  let a marker range include a wrapping space. The opaque token covers the
  complete horizontal marker bounds without an inset, so raw marker glyphs
  cannot remain visible at either rounded edge.
- New-session text, attachments, workspace, Agent, and runtime options are one
  view-local draft. Navigating to an existing session hides but does not reset
  that draft; reopening restores it. Clear it only on explicit Cancel or after
  session creation is accepted. Prompt text and attachments remain excluded from
  persisted UI state.
- Runtime Popovers track their trigger. Choose the side with usable viewport
  space, cap menu height to that space, and keep the menu attached to the trigger
  with a fixed 4 px visual gap. Upward menus may overlay non-trigger Composer
  content; offsetting them beyond the complete Composer surface leaves an
  excessive gap from the control that opened them.
- GPUI mouse/key callbacks must not synchronously dispatch another action or
  keystroke through a `cx.listener` for the entity that owns the callback.
  `cx.listener` holds that entity's update while the dispatch can run focus or
  action listeners back through the same entity, which violates GPUI's update
  guard and can panic. Use a plain window callback for an independent target, or
  defer the dispatch until the active update has unwound.
- Native Composer cut and paste must use the history-recording InputState edit
  path. Calling a `*_silent` replacement from clipboard actions makes Ctrl+Z
  undo an older IME/text edit and prevents Ctrl+Y/Ctrl+Shift+Z from restoring
  the clipboard operation. Product-level Ctrl+V handling may explicitly call
  `InputState::paste_from_clipboard` after image/HTML attachment detection, but
  must defer that mutation out of the active key-dispatch borrow.
- Composer suggestion selection is a bounded model projection. Async refresh
  clamps the selected index, Up/Down wrap within the visible result count, Tab
  inserts the selected entry, and Escape dismisses the menu. While native IME
  marked text is active, these suggestion shortcuts perform no mutation.
- Composer submission snapshots text and attachments and calls the durable
  coordinator with the displayed desired runtime and an idempotency key. Clear
  the visible draft/attachments only after coordinator acceptance; validation,
  switch, dispatch, task, and recovery errors preserve them.
- A submission completion, including a provider failure, reloads the
  authoritative `AgentSession` before clearing the local turn-pending projection
  and evaluating session recovery such as auto-continue. Timeline live events
  update timeline content, not the sidebar/session-state snapshot; using the
  pre-submit `Idle` or `Running` snapshot can hide the continue affordance and
  skip recovery even though storage has already committed `Error`.
- The local turn-pending projection is an answer to one dispatch, not a state of
  its own, so the authority's own settle ends it. Arm it with the session
  revision the dispatch started from; a snapshot answers it once the authority
  has moved past that revision and reports a settled state (`Idle`/`Error`/
  `Closed`/`Archived`). The revision is the whole answer, and it has to be: a
  settled snapshot the authority wrote after the dispatch *is* the turn's
  boundary whether or not this client happened to see the `Running` revision in
  between — a fast turn, or a remote reader whose only session news is the
  authoritative list, routinely misses it. Requiring an observed admission
  (`Running`/`NeedsInput`) pinned the flag forever for exactly those clients,
  and because the flag is what holds the one global pre-send queue fence, one
  such session froze every other session's queued auto-sends with it. Waiting
  for the submission's future instead lets the flag outlive the turn whenever
  that future is slower than the settle, which is ordinary: the runtime
  publishes the boundary before it compacts a long turn's streamed rows, while
  the submission returns only after the compaction. A snapshot read before the
  dispatch must never answer it, and a session still `Initializing` has not
  admitted anything yet.
- After a successful submission reaches its turn boundary, automatic Composer
  queue dispatch may ignore a lagging sidebar `Running` snapshot. The local
  per-session turn-pending flag and an authoritative `NeedsInput` state remain
  hard fences, and the dispatch must still honor the global action lock, queue
  pause state, and Auto/Manual send mode. This same completion path applies to
  the initial prompt of a newly created Session: release the new-session action
  lock before advancing the queue and honor an explicit queued-message steer
  request.
- The Composer queue pause state means "the user interrupted this session": it
  is installed only by an explicit user interrupt that has queued messages, and
  it clears only through an explicit resume or a per-message send. An unobserved
  turn boundary, or one that stopped abnormally for any other reason, never
  pauses the queue — such a submission only skips that dispatch, leaving the
  message armed for a later normal completion. The completion probe re-arms the
  queue for a next-frame re-evaluation whenever the session revision changes or
  the probe answers, so a settled normal completion still advances the queue
  without user action. That background re-evaluation never clears the pause and
  never dispatches into a session whose snapshot is not `Idle`/`Error`; only the
  completion handoff may ignore a lagging `Running` snapshot, because it just
  cleared the local turn-pending fence. An explicit composer send while the
  session is idle advances the queue even after an abnormal stop, while still
  honoring Auto/Manual send mode.
- The Composer queue exposes native steering only as a capability-gated extra
  action. Probe `native_steering_supported(session_id)` once per runtime
  activation generation, cache the answer per session, and render the steer
  button only when the live Agent advertised it and a turn is running. Clicking
  it installs the optimistic user message and calls `steer_message`; an
  `Injected` outcome removes the queued row, while `PromptRequired` or any
  transport failure falls back to the universal interrupt + resend path. Never
  gate the affordance on an Agent id or version string.
- Auto-continue is a safe local preference persisted in `DesktopUiStateV1`,
  and it ships enabled. The settings switch writes one shell-wide default,
  `auto_continue_enabled_by_default`, which is on for a fresh state and for a
  file written before the field existed; an explicit saved `false` is the
  reader's own choice and stays off. The default covers every project —
  including projects and sessions created later — so a reader never has to
  repeat the choice per project. Store project defaults separately from
  per-session boolean overrides so an explicit session disable survives restart
  even when the shell-wide default is enabled. A project the reader turns off
  while the default is on is recorded in `auto_continue_disabled_project_ids`;
  an explicit project opt-in is recorded in `auto_continue_project_ids` and
  wins over the default, while a session override wins over both. Flipping the
  shell-wide switch re-derives the effective set and clears the project
  opt-in/opt-out lists, but it must not write per-session overrides: the rows
  that follow the default have to keep following it, or the switch could never
  be turned back off. Normalize and bound every collection, remove stale
  project/session ids during authoritative UI-state cleanup, and keep
  countdown/handled-turn bookkeeping transient. The default travels on the sidebar snapshot as
  `autoContinueDefaultEnabled`, and compact clients derive a row's mark and a
  new project's starting state from the same rules through the shared
  `SidebarOrganizationView` predicates rather than from the effective id list
  alone. The trigger is not limited to `AgentSessionState::Error`:
  after the latest session snapshot and authoritative timeline are reconciled,
  an enabled `Idle` or `Error` session starts the countdown whenever its latest
  conversational segment lacks an explicit final Agent message. A final Agent
  message suppresses the countdown even if the session state is `Error`.
  Starting any local send/continue turn invalidates the previous completion
  probe, handled-turn marker, and countdown immediately. Replacing an
  authoritative session snapshot also invalidates them when either state or
  `updatedAtMs` changes, so an `Idle -> Error` transition cannot reuse a normal
  completion cached in the same millisecond.
  A manual stop of a running turn pauses only that turn: the continuation that
  would have followed it is held back (`autoContinuePausedTurnSessionIds`),
  while the session's auto-continue preference stays on and the next turn is
  evaluated normally. The pause must survive the running revision it was set
  on and suppress the revision the turn settles into; only a new turn lifts it.
  The turn pause itself is transient, so the stop is also recorded in its own
  persisted set (`autoContinueStoppedSessionIds`) and restored as the turn pause
  on the next launch: a relaunch that forgot it re-judged the stopped turn as
  unfinished and continued it seconds later. Keep the two sets apart — the stop
  set carries no pause badge and no "Resume auto continue" entry — and lift both
  together when the reader resumes, switches auto-continue off, or starts a new
  turn.
  A session-level suspension is the reader's own action — pausing the countdown,
  or the row menu — and is persisted so a restart cannot silently resume it.
  Switching auto-continue off is the only thing that cancels the preference,
  and the project default must not re-enable it until the user explicitly does.
  A turn verdict is keyed to the session revision it judges, and only a verdict
  may settle one: a completion probe answer that carries no verdict may neither
  displace a cached verdict for the same revision nor cancel the probe still
  running for it. A timeline load is the ordinary source of an unjudged answer —
  its page is cut to a turn window and routinely ends mid-turn — so the load
  paths reconcile through that same cache rather than dropping the probe
  themselves. Cancelling the only outstanding probe while its attempt stayed
  recorded made the sync report an answer as on its way when nothing was
  coming, which left the selected session's restored unfinished turn without a
  countdown on startup; unselected sessions were unaffected because only the
  selected one loads a timeline at launch.
- Claude/Codex JSONL support in this surface is offline import only. Adding the
  offline import crates must not introduce a Native online runtime route or
  provider-specific timeline rendering.

### 4. Validation & Error Matrix

- Live sequence skips one or more items -> keep bounded presentation state,
  set `needs_authoritative_refetch`, and reload the selected session.
- A batch is not a strictly contiguous append, or a reconnect/replacement/final
  snapshot arrives -> discard streaming text metrics and rebuild the affected
  projection from the authoritative items; never append into a stale row.
- Runtime-to-GPUI delivery reaches its bounded capacity -> apply sender
  backpressure. If the upstream broadcast reports lag, mark the affected
  projection for authoritative refetch; never switch back to an unbounded queue.
- Async result generation differs from active generation -> ignore active-view
  mutations; a global list refresh may still reconcile durable changes.
- Any mutation completion arrives after navigation changed the session
  generation -> always release the operation's global short action lock, while
  suppressing stale active-view success/error updates.
- Session switches while send/runtime/permission/interrupt is pending -> the
  new view is usable and the old completion cannot clear or overwrite it.
- Runtime switches for the same Agent complete out of order -> only the newest
  intent may update the remembered Composer selection.
- Cached session selected -> render the cached Turn projection immediately,
  keep `agent_loading=false`, and refresh authoritatively in the background.
- Cached refresh fails -> retain cached content and surface the bounded error;
  do not replace the conversation with a loading or empty state.
- One inactive session exceeds the presentation-cache byte budget -> do not
  cache it; reload its authoritative prefix when selected again.
- Owner materialization or a runtime catalog probe remains pending -> render the
  authoritative timeline as soon as its fetch completes; runtime-dependent
  Composer controls may remain unavailable until their projection arrives.
- A non-empty User message projects into a zero/invisible-width bubble -> reject
  the layout; keep the single right-aligned wrapper and intrinsic bubble width.
- A long Agent Markdown view materializes every top-level block for each scroll
  frame, reports only the viewport height, or creates a second vertical scroll
  surface -> reject the layout. Keep the full estimated/measured extent while
  materializing only the content-mask range plus bounded overscan.
- Coordinator rejects or task join fails -> preserve Composer text and
  attachments and show the typed/bounded error.
- Provider dispatch fails after the backend commits session `Error` -> merge the
  latest `AgentSession`, clear local pending, then evaluate auto-continue once
  against the authoritative turn-completion snapshot. A failed snapshot reload
  still surfaces the submission error and must not infer `Error` from provider
  message text. The same reconciliation applies when an `Idle` session has
  user/Agent content without a normal final message.
- A new turn starts while its session still has the previous turn's timestamp,
  or an authoritative state transition reuses that millisecond -> discard the
  previous completion/handled cache and probe the current timeline; do not use
  timestamp equality as the sole turn identity.
- Runtime event stream lags -> keep fallback polling active and refetch the
  required authoritative projections.
- Session search closes while indexing -> advance its generation, cancel/drop
  the task, and clear all indexed documents; stale completions are ignored.
- Files, Git, or Terminal is hidden -> skip its normal refresh/blink work. The
  next visible transition performs an immediate refresh before normal polling.
- No sessions exist -> keep the global new-session action reachable and render
  an honest empty state rather than fabricating a runtime/session.
- Drag target is the same row, another project, or another pin band -> reject the
  target and do not persist a new order.
- Relative reorder is missing either id or already adjacent in that direction ->
  return `false`; do not schedule a persistence write.
- Remembered runtime selection is missing from the current catalog, unavailable,
  or contains a removed Effort/Mode/feature value -> ignore it for that catalog
  snapshot and show the first available option for the Agent. Do not overwrite
  the remembered value from automatic reconciliation: startup first publishes a
  provisional configured-model catalog, and later capability enrichment may make
  the preference valid again. Only an explicit user choice or a confirmed
  in-session switch replaces it.
- A catalog option publishes an empty Effort list, an empty Mode list, or no
  feature for a dimension the selection carries -> that dimension is *unknown*
  for this snapshot, not a rejection. Keep the remembered value; only a
  dimension the option actually populates may invalidate it. Treating the
  provisional catalog's silence as removal dropped the chosen Effort on the
  first frame, replaced the draft with the bare option, and created the session
  with no depth.
- Persisted runtime preference key does not match `selection.agent_id`, has an
  empty explicit Model, or exceeds bounded key/value/count limits -> drop that
  preference during `DesktopUiStateV1::normalize`; `AgentDefault` is valid and
  does not require a model id. Preferences never become runtime authority.
- A per-Model preference has the same Agent/AuthSource/Model identity as an earlier
  entry -> keep the latest normalized configuration in that slot. An invalid or
  257th distinct entry is dropped/evicted without affecting runtime authority.
- Catalog exposes no Reasoning Effort values, or only a `default` sentinel ->
  render no Effort choice; do not fabricate a level or a `Default` menu item.
- Catalog exposes no Mode values -> render no Mode choice. Catalog exposes a real
  `default` Mode -> render it once; never add a second synthetic choice.
- Attachment row is above/below the input viewport, including a stale
  `range_to_bounds` result mapped to the first visible line -> omit its overlay.
- Runtime menu cannot fit at full height on either side -> use the larger side
  and reduce its scroll viewport without crossing the trigger.

### 5. Good/Base/Bad Cases

- Good: 1,800 adjacent deltas with missing or per-chunk correlation ids project
  to one stable streaming row, then reconcile with a differently correlated
  final message without duplication.
- Good: switching A -> B -> A restores A's User/Agent Turns and runtime selection
  synchronously while an authoritative prefix refresh runs behind the cached view.
- Base: a two-character User message remains a readable right-aligned bubble,
  including when the idle turn has only streamed deltas and no final message.
- Good: a response with hundreds of Markdown blocks retains its full timeline
  height while the first frame and a later scroll position each materialize only
  a small viewport-relative block range.
- Base: a short response uses the normal full Markdown renderer, including its
  existing cross-block text selection and resource behavior.
- Good: switch from session A to B while A's runtime switch is pending; B loads
  its own selection and remains enabled when A finishes.
- Good: an enabled auto-continue session receives a provider 429 failure; the
  completion reloads its durable `Error` snapshot, starts one countdown, and
  continues without matching the human-readable error text in GPUI.
- Good: a Codex capacity failure is normalized to a Provider timeline error;
  even when the session transition shares a millisecond with the previous
  snapshot, stale final-message evidence is discarded and one countdown starts.
- Good: an enabled session becomes `Idle` after a delta-only or interrupted
  turn; the authoritative timeline has no final Agent message, so the same
  countdown and continuation path are offered.
- Base: an `Idle` or `Error` session whose latest segment ends with an explicit
  final Agent message does not show the continue banner or start auto-continue.
- Good: choose `high` for Codex and `low` for Claude, switch between their
  new-session chips, restart the desktop, and restore each choice only while its
  exact Profile/Model and advertised values remain valid.
- Good: choose Model A with high/Agent mode and Model B with low/Read-only mode;
  switching A -> B -> A restores both exact configurations after catalog
  validation.
- Good: type a new-session prompt with an image, open an existing session, then
  reopen New Session and recover the same prompt, attachment, and runtime options.
- Base: ACP advertises a real `default` mode named `Manual`; it appears once with
  the Agent-provided label and no inferred warning color.
- Base: a clean preview home has no sessions; the workbench renders its empty
  state while the shared runtime lifecycle remains healthy.
- Base: a remembered Model was disabled since the last run; the selector falls
  back to the first available option for that Agent while retaining the bounded
  preference until an explicit replacement is chosen.
- Bad: store raw `TimelineItem` merge logic in the GPUI render method, clear the
  draft before `submit` accepts, replace the active runtime from a stale task,
  label Effort choices with long descriptions, sort them alphabetically, show a
  synthetic `Default`, infer mode risk from a label, clear a hidden new-session
  draft, or remove polling because live events appeared healthy in one run.

### 6. Tests Required

- `desktop-model` tests cover all 17 timeline kinds, missing/different correlation
  delta/final reconciliation, attribution/event fences, process compaction,
  sequence-gap refetch, collapsed search, follow-bottom/unread, 5,000 rows, and
  bounded streamed-row aggregation.
- A run of tool-call updates under one call id projects to one row in both
  projections: `timeline_rows` and the Turn's `process_rows` see the same count,
  the row keeps the first sequence and both boundary item ids, and the newest
  status settles it. The same call id in a later turn stays a second row.
  `vibex-tui` streams the updates through `BackendEvent::Timeline` and asserts
  one transcript block whose summary is the call, not a half-parsed payload.
- Multiple permission requests in one turn resolve independently: after the
  first resolution, its row is non-pending while an unresolved sibling and the
  turn-level pending flag remain pending.
- Delta-only idle-turn regression tests include hidden system notices, a short
  User message, no final Agent message, and assert both the User row and merged
  fallback conclusion remain visible in the Turn projection.
- GPUI source-contract coverage keeps the User bubble non-shrinking and bounded,
  rejects `min_w_0` or `overflow_y_scrollbar` in its intrinsic body helper, and
  keeps runtime catalog/Owner attach calls outside the timeline loading task.
- A long Agent Markdown document must render inside the timeline's own scroll
  surface: the component text view fits its content and never opens an inner
  scrollbar, and the timeline keeps proving that a long answer does not gain a
  second scroll container.
- GPUI unit tests cover LRU recency/eviction and complete-prefix pagination; a
  cached session switch must not clear its Timeline or enter a loading state.
- GPUI unit/source-contract tests cover the session-cache byte budget, bounded
  runtime event channel, search-index release, and real Files/Git/Terminal
  visibility gates.
- Streaming tests assert historical Turns remain `Rc`-shared for append-only
  updates, sequence gaps reject the fast path, incremental height metrics equal
  full estimation, and a throttled Markdown snapshot keeps its source and
  revision paired while replacement/final snapshots refresh immediately.
  Desktop coverage also proves that an unchanged source is never re-handed to a
  retained text view, so a repaint of an expanded turn does not re-parse it.
- `desktop-model` runtime tests feed descriptions and shuffled Effort values,
  then assert value-derived names, semantic low-to-high ordering, deterministic
  unknown ordering, and no `Default` effort.
- UI-state tests cover per-Agent and per-Model preference normalization, legacy
  seeding, exact-identity deduplication, bounds, and atomic round-trip. GPUI tests
  assert Agent A -> B -> A preference isolation, Model A -> B -> A configuration
  restoration, provisional -> enriched catalog restoration, freeform feature
  exclusion, stale catalog fallback, out-of-order completion fencing, and visible
  `Provider Profile / Model` labels.
- GPUI tests assert Mode projection contains only catalog values, runtime menu
  placement stays adjacent to its trigger in both directions, hidden new-session
  navigation does not clear the draft, attachment markers do not own wrapping
  spaces or show glyphs beyond the opaque token, and off-viewport attachment
  bounds are rejected.
- GPUI contract probe asserts virtualization, authoritative/live merge,
  generation fencing, row drag reorder, durable submission, Owner heartbeat,
  native IME input, attachment drop, and permission actions.
- GPUI regression coverage asserts a failed submission reconciles the latest
  session snapshot before clearing per-session pending state and invoking the
  auto-continue decision. Auto-continue tests cover both incomplete `Idle` and
  `Error` snapshots, explicit final-message suppression, per-session timeline
  probe fencing, and session-update invalidation. They also prove that stopping
  a turn pauses only that turn: the session's preference stays on, the pause
  survives the running revision and suppresses the settle, and a new turn lifts
  it. Session-row context-menu tests
  assert the captured row id and checked state drive the same session-scoped
  toggle as the Composer. Session mutation completion tests cover rename,
  single/optimistic batch delete, terminal create/teardown, shell switch,
  permission and elicitation resolution, session interrupt, and session fork —
  including navigation changing the generation before the backend result and a
  fork that already announced its session; each completion must release the
  global short action lock without applying stale active-view state.
- `desktop-model` navigation tests assert before/after insertion plus missing-id
  and already-adjacent no-op behavior.
- Run targeted GPUI/model tests, `cargo check --workspace --all-targets --locked`,
  `cargo test --workspace --locked`, frontend/binding checks, Foundation capture
  verification, and `git diff --check` before commit.

### 7. Wrong vs Correct

#### Wrong

```rust
let result = switch_runtime(old_session).await?;
self.runtime_selection = Some(result);
self.composer.clear();
```

#### Correct

```rust
let generation = self.session_generation;
let result = coordinator.submit(snapshot.request).await;
if self.session_generation != generation {
    return;
}
match result {
    Ok(_) => snapshot.accept_and_clear(&mut self.composer),
    Err(error) => snapshot.preserve_and_report(&mut self.composer, error),
}
```

#### Wrong

```text
delta correlation A -> row A
delta correlation B -> row B
switch session -> clear Timeline -> show Loading session
attach Owner -> wait for provider restore -> fetch persisted timeline
```

#### Correct

```text
adjacent compatible deltas -> one stable row -> adjacent final replaces body
switch opened session -> restore bounded cache -> refresh authoritative prefix
fetch persisted timeline -> end loading; attach Viewer in the background
```

#### Wrong

```text
virtualize Turn -> render every block of its 100,000-character Agent message
long Agent message -> max-height container -> nested vertical scrollbar
```

#### Correct

```text
virtualize Turn -> reserve full Markdown height -> render content-mask blocks + overscan
large parse -> background generation fence -> latest document replaces prior render
```

#### Wrong

```rust
let label = effort.description.clone().unwrap_or(effort.value.clone());
let mut choices = vec![default_choice];
choices.extend(BTreeMap::from_iter(efforts)); // alphabetic, not depth order
```

#### Correct

```rust
let mut choices = reasoning_efforts
    .filter(|effort| effort.value != "default")
    .map(|effort| (reasoning_effort_rank(&effort.value), reasoning_effort_label(&effort.value)))
    .collect::<Vec<_>>();
choices.sort_by_key(|(rank, _)| rank.clone());
let preferred = persisted_by_agent
    .get(&agent_id)
    .filter(|selection| catalog_has_runtime_selection(catalog, selection));
```

#### Wrong

```rust
let mut modes = vec![RuntimeCascadeChoice::default_choice()];
let bounds = input.range_to_bounds(&attachment_range)?;
render_root_overlay(bounds); // may pin a scrolled-out marker to the first row
```

#### Correct

```rust
let modes = catalog_modes.map(RuntimeCascadeChoice::from_catalog).collect();
let remembered = persisted_by_model
    .iter()
    .find(|selection| runtime_selection_identity_matches(selection, &choice.selection))
    .filter(|selection| catalog_has_runtime_selection(catalog, selection));
let bounds = input.range_to_bounds(&attachment_range)?;
if visible_rows.contains(&buffer_row)
    && composer_attachment_bounds_are_visible(bounds, input_bounds)
{
    render_root_overlay(bounds);
}
```

## Scenario: Workspace-Less New Session Creation

### 1. Scope / Trigger

- Trigger: Desktop Agent session creation must remain reachable when no project
  or workspace has been opened yet.

### 2. Signatures

```text
workspace_ensure_temporary_session_root() -> string
CreateAgentSessionRequest.workspaceRoot -> string
CreateAgentSessionRequest.workspaceMode -> WorkspaceMode
```

### 3. Contracts

- "New session" is a global Agent action, not a workspace-scoped action.
- The sidebar new-session button must not be disabled just because the workspace
  list is empty.
- When the new-session form has no project path, the UI must call
  `workspace_ensure_temporary_session_root()` before `agent_create_session`.
- The returned path must be an existing directory; session creation continues
  through the normal `CreateAgentSessionRequest` contract.
- Existing workspace-scoped actions such as files, Git, and terminals should
  still guard on `workspaceId`.

### 4. Validation & Error Matrix

- No projects and no sessions after initial load -> show the new-session panel.
- Empty project path on create -> request a temporary session root, then create
  the session.
- Temporary root creation fails -> keep the panel open and render the mutation
  error in the form.
- User selects a project path -> use that path directly and do not request a
  temporary root.
- Temporary root becomes a project row -> resolve it to the reader's language
  ("Temporary session" / 临时会话), never to the directory name `sessions`, and
  draw it with the green sparkle default. Detection is
  `ProjectRecord::is_temporary()`, which matches the authority's
  `<temp>/vibex/sessions` root shape — never the project's stored name, because a
  reader's own `~/sessions` is an ordinary project.

### 5. Good/Base/Bad Cases

- Good: first app open with no projects lands on the new-session panel and the
  create action is enabled.
- Good: creating from an empty path creates a session backed by the temporary
  root and then selects the created workspace/session.
- Base: existing users with projects continue to see their selected workspace
  and can still choose another directory.
- Bad: disabling "New session" with `workspaces.length === 0`.
- Bad: passing an empty string as `workspaceRoot` to `agent_create_session`.

### 6. Tests Required

- Run `pnpm --filter @vibex/desktop typecheck` after Agent session creation UI
  changes.
- Run `pnpm check:frontend` after sidebar or new-session form changes.
- Run `cargo check -p vibex-desktop` when adding or changing the Tauri temporary
  root command.
- `vibex-core` covers the root-shape predicate (authority root true; `~/sessions`
  and a sibling `sessions-2024` false), and `vibex-tui` covers the localized
  project label including the ordinary-project case.

### 7. Wrong vs Correct

#### Wrong

```tsx
<SidebarQuickAction disabled={creatingSession || workspaces.length === 0} />
```

#### Correct

```tsx
<SidebarQuickAction disabled={creatingSession} />
```

## Scenario: Worktree-aware New Session And Sidebar Projection

### 1. Scope / Trigger

- Trigger: GPUI Desktop adds an optional managed Worktree to New Session, or
  presents Project/Workspace/Session identity and concurrent Agent status.
- `DesktopRuntime` remains authoritative for Git and Workspace creation.
  `desktop-model` owns pure form/projection state; `apps/desktop` owns Backend
  calls and GPUI composition. Mobile may consume read-only identity but does
  not gain local Worktree mutation.

### 2. Signatures

```rust
NewSessionWorkspaceState {
    project_id, origin_workspace_id, fixed_workspace,
    preference, location, eligibility, generation,
    base_ref, worktree_name, worktree_path,
    name_touched, path_touched, submission
}

NewSessionProjectTicket { generation, project_id, origin_workspace_id, project_root }
NewSessionLocation::{CurrentCheckout, NewWorktree}
SidebarHierarchyMode::{Compact, Detailed}
sidebar_project_projections(workspaces, sessions, contexts, ...) -> Vec<SidebarProjectProjection>
WorkspaceContextProjection {
    project_id, project_name, workspace_id, workspace_mode,
    workspace_root, branch, managed_worktree_id, git_dirty
}
```

Persisted additive/defaulted UI fields:

```text
SidebarUiState.collapsedWorkspaceIds
SidebarUiState.hierarchyMode = compact
SidebarUiState.projectLocationPreferences
SidebarUiState.organization = empty tree
```

### 3. Contracts

- The Project picker contains each Project once and never mixes branch or
  Workspace rows into that list. Location, base ref, and Worktree settings are
  independent controls that share one form model at every viewport width.
- A missing Project preference means `CurrentCheckout`. An explicit preference
  switch may persist `NewWorktree`, but the one-shot location control never
  writes that preference. A detailed Workspace-row `+` fixes that exact
  Workspace and ignores the Project preference.
- The Project picker answers with a Project or with no Project at all. The
  temporary-session row is fixed outside the filtered, scrolling Project rows,
  so a query that matches nothing still offers it, and choosing it clears the
  draft's Project, origin Workspace, Worktree form, and pending eligibility
  ticket instead of inventing a root. The authority resolves that root at
  submission, so the row is offered only while the Backend advertises
  `WorkspaceTemporarySessionRoot`.
- Eligibility results apply only when the full
  `{generation, projectId, originWorkspaceId, projectRoot}` ticket still
  matches. Programmatic input synchronization also compares the incoming value
  with the model value before setting `nameTouched/pathTouched`; delayed GPUI
  Change events must not turn automatic previews into custom input.
- Worktree submission uses the Backend capability and exact sequence:

```text
expected-revision/idempotent Worktree create
  -> authoritative WorkspaceReady
  -> Session create at returned root/mode
  -> SessionReady/select
  -> initial prompt
```

- If Worktree creation fails, the complete form draft remains. If Session
  creation fails after `WorkspaceReady`, retry reuses the stored authoritative
  Workspace and idempotency key instead of creating another Worktree. If the
  initial prompt fails after the Session exists, move the original text,
  attachments, and command selection to that Session composer; never create a
  duplicate Session to retry a prompt.
- Compact and Detailed sidebars are projections of the same stable IDs and
  selection. Compact renders one Project plus flattened Sessions and adds
  `Worktree · <branch>` identity only to Worktree Sessions. Detailed renders
  one Project, Workspace rows, and their Sessions; Workspace rows expose
  branch, mode, dirty state, Agent summary, and an explicit `+`.
- Title/current context uses `WorkspaceContextProjection`, not a Project-root
  guess. Agent, Terminal, Files, Git, Search, Diagnostics, and Preview continue
  to route through the selected Session's authoritative Workspace ID/root.
- Render Worktree mutation controls only when the Backend advertises
  `GitWorktreeCreate`. Read-only clients may still render branch/mode identity.

### 4. Validation & Error Matrix

| Condition | Required UI/model result |
| --- | --- |
| No preference or a new Project | Select `CurrentCheckout`; do not inspect active Agent count. |
| Eligibility is pending or failed | Keep current checkout usable; disable Worktree with a short localized reason/retry. |
| Project is non-Git, bare, unborn, or lacks a base ref | Disable Worktree from the typed reason; do not inspect `.git` in UI code. |
| Late eligibility result targets an old ticket | Ignore it without changing location, base, name, or path. |
| Automatic input emits a delayed Change event with the same value | Keep touched flags unchanged. |
| Name/path is empty, unbounded, controlled, or custom path is relative | Disable submit and retain the draft; Backend validation remains authoritative. |
| Worktree succeeds and Session create fails | Keep `created_workspace`, prompt, attachments, runtime, settings, and key; retry starts at Session create. |
| Backend lacks `GitWorktreeCreate` | Hide mutation controls; keep read-only Workspace identity. |
| Backend lacks `WorkspaceTemporarySessionRoot` | Disable the temporary row and explain the reason; Projects stay selectable. |
| Temporary row chosen, including after a Project was picked | Clear Project, origin Workspace, Worktree form, and eligibility error; keep the draft. |
| Hierarchy mode changes | Persist the mode while retaining selected Session/Workspace and workbench state. |

### 5. Good / Base / Bad Cases

- Good: rapidly select Project A then B; A's late Git result is ignored and B's
  manually edited Worktree name/path remain unchanged.
- Good: choosing the temporary row leaves the trigger reading the temporary
  name, hides the location control, keeps the prompt draft, and creation
  resolves the authority's own root.
- Good: two running Sessions share one Worktree; both retain independent state,
  while the detailed Workspace row aggregates two running Agents.
- Good: Worktree creation succeeds, Session creation fails, and retry creates
  exactly one Worktree, Workspace, and Session.
- Base: a workspace-less first launch still creates a normal temporary-root
  Session through the existing current-checkout flow.
- Bad: put Worktrees in the Project picker, infer mode from path text, change
  location based on active Agent count, or rebuild selection when hierarchy
  mode changes.

### 6. Tests Required

- Pure model tests cover preference versus one-shot selection, stale ticket
  rejection, touched fields, custom input bounds, retry Workspace reuse, one
  Project for multiple Workspaces, and independent Agent aggregation.
- UI-state tests decode older JSON without the new fields and normalize stale
  Project/Workspace references and bounded preferences.
- GPUI source/interaction tests assert separate Project/location/base/settings
  controls, capability hiding, authoritative `WorkspaceReady` before Session
  create, prompt-draft transfer, hierarchy persistence, Workspace `+`, Worktree
  tooltip, and title context.
- Runtime/Git tests use temporary repositories for custom/default paths,
  eligibility revisions, idempotent create, nested/linked worktrees, and path
  ownership boundaries.
- Run `pnpm check:rust` with incompatible AppImage `PYTHONHOME/PYTHONPATH`
  variables removed when ACP mock tests need the system Python installation.

### 7. Wrong vs Correct

#### Wrong

```rust
if active_agents > 0 { location = NewWorktree; }
let workspace_id = WorkspaceId::new();
create_session(project.root_path, WorkspaceMode::VibexWorktree).await?;
```

#### Correct

```rust
let ticket = form.select_project(&project, &checkout, saved_preference, ...);
let eligibility = backend.git().git_worktree_eligibility(checkout.id).await?;
if form.apply_eligibility(&ticket, eligibility) {
    let created = backend.git().git_worktree_create(mutation).await?;
    form.mark_workspace_ready(created.workspace.clone());
    create_session(created.workspace.root_path, created.workspace.mode).await?;
}
```

The Project sidebar groups a registered Worktree beneath the Project that owns
its authoritative Workspace. Legacy databases may contain a second Project and
Workspace for the same normalized Worktree root and mode; presentation may
fold those aliases into the Workspace owned by a Project with a current
checkout and aggregate their Sessions there. This compatibility projection is
non-destructive and must not delete or rewrite stored Workspace references.

## Scenario: Persisted Sidebar Organization Folders

### 1. Scope / Trigger

- Trigger: GPUI Desktop lets users classify and reorder Projects and Sessions
  with folders in the Agent sidebar.
- These folders are local presentation metadata. They do not create filesystem
  directories, change Project/Workspace/Session ownership, or become remote
  runtime authority.

### 2. Signatures

```rust
SidebarOrganizationState {
    folders: BTreeMap<String, SidebarFolderUiState>,
    placements: Vec<SidebarOrganizationPlacement>,
    collapsed_folder_ids: BTreeSet<String>,
}

SidebarFolderUiState { name, project_id: Option<String> }
SidebarOrganizationItem::{Folder, Project, Session}
SidebarOrganizationScope::{Root, Project(project_id)}
```

### 3. Contracts

- A root-scoped folder may contain Projects and other root-scoped folders. Moving
  a Project moves its sidebar subtree as one unit because its Sessions remain
  authoritative children of that Project.
- A Project-scoped folder may contain only Sessions owned by that exact Project
  and other folders with the same `project_id`. A Session or folder must never
  enter another Project, even when a stale or malformed persisted placement asks
  for it.
- Folder, Project, and Session rows support deterministic before/after movement;
  folders additionally divide the row into before/into/after drop zones and may
  return to their scope root. A typed drop handler at the scroll root must finish
  Project, Session, and folder drags so moving an already nested item does not
  depend on the source row remaining under the pointer. Reject self/descendant
  cycles and any move whose target depth plus the moving folder subtree exceeds
  32 levels.
- GPUI drag-move listeners must be attached to the concrete row or empty-root
  hitbox they represent and ignore positions outside that element's bounds before
  stopping propagation. Never put the root fallback target on the list ancestor:
  an ancestor callback can run after a valid child-row target and overwrite it.
- Folder names are unique among siblings within the same scope and parent. Compare
  trimmed names case-insensitively for create, rename, and cross-parent movement.
  Persisted legacy collisions are repaired deterministically during normalization.
- A localized default folder name is allocated as the first available numbered
  variant (`New Folder`, `New Folder 2`, ...), scoped to the destination parent.
  Creation immediately focuses/selects inline rename. Enter keeps empty or
  duplicate input in edit mode with a localized error; blur or a click elsewhere
  commits a valid value and exits, while invalid input exits without replacing the
  last persisted name.
- Tree projection returns only placements whose `parent_folder_id` matches the
  parent currently being rendered. An item with no placement may fall back only
  at its scope root; never append every remaining available item at nested levels,
  because that renders siblings and the folder itself as recursive children.
- Root-level Session placements remain aligned with the existing sidebar Session
  projection. Folder metadata must not replace `SidebarUiState.session_order` as
  the compatibility order for ordinary drag reordering, and a newly discovered
  Session keeps the existing new-before-manually-ordered default. A listed but
  re-activated Session (activity after `session_order_anchored_at_ms`) follows
  the same recency promotion.
- Project and Session drag previews reorder the rendered rows and animate toward
  the preview only when the source siblings are flat. A mixed folder tree keeps
  stable geometry and uses before/into/after indicators instead of applying a
  fixed row-height translation across variable-height subtrees.
- The sidebar header, empty/root context menu, Project context menu, and folder
  context menu expose the scoped create action. Row context-menu events stop at
  the row so a Project menu cannot also open the root menu; the Project action
  creates only a Project-scoped folder. Folder children retain visible indentation
  at every supported depth, and Project rows use a distinct Project icon rather
  than the folder glyph.
- Rename, collapse, placement, and ordering are persisted in the additive,
  default-empty `DesktopUiStateV1.sidebar.organization` field without changing
  schema version 1. Normalize bounded names/ids/counts, deduplicate items, repair
  invalid parents/cycles, and remove stale Project/Session references.
- Deleting a folder removes its complete classification subtree: the folder,
  nested folders, and every placement below them are removed together. The
  authoritative Project and Session records remain intact and become unplaced,
  so they are rendered again at their scope root rather than being deleted.
- Detailed hierarchy renders Sessions placed in Project folders only through the
  organization tree, not again below their Workspace. Locating the selected
  Session expands both Project/Workspace disclosure and every organization-folder
  ancestor before applying the scroll anchor.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Older schema-v1 JSON has no `organization` | Decode an empty organization tree. |
| Root Project is dropped into a root folder | Move the Project row and retain all of its Session children. |
| Nested Project/folder is dropped into another valid same-scope folder | Move it to that folder; do not require an intermediate move to scope root. |
| Nested Project/Session/folder is dropped on its scope root target | Clear its parent and append it at that scope root. |
| Project A Session/folder is dropped in Project B | Reject without changing or persisting placement. |
| Folder is dropped into itself or a descendant | Reject; never create a cycle. |
| Moving a subtree would exceed 32 levels | Reject the preview/drop and keep the original parent. |
| Deleting a folder with nested folders or placed items | Remove the entire local classification subtree; keep authoritative Projects/Sessions and show them at scope root. |
| Create or rename matches a sibling after trim/case folding | Reject it; keep the existing persisted name and placement. |
| Moving a folder would collide with a destination sibling name | Reject the move and keep the original parent. |
| Localized default name already exists | Allocate the first available numbered suffix in that parent. |
| Inline rename loses focus with valid input | Commit once and leave rename mode. |
| Inline rename loses focus with empty/duplicate input | Leave rename mode and keep the last persisted/default name. |
| A newly created empty folder is rendered | Show exactly one row with no recursive copy below it. |
| A Session is created after users manually ordered existing Sessions | Show the new Session before the manually ordered unpinned Sessions; retain their relative order. |
| A manually ordered Session becomes active again after `session_order_anchored_at_ms` | Surface it by recency above the frozen manual band; keep the relative order of sessions still inactive since the anchor. |
| Two ordinary root Sessions are reordered by drag | Rebuild the legacy `session_order` band from the currently rendered order, apply the move, and anchor the freeze clock to now; persist both the organization projection and `session_order`. |
| Folder is deleted | Promote direct children; preserve every Project/Session/folder id. |
| Referenced Project/Session no longer exists | Remove the stale placement during cleanup/reconcile. |

### 5. Good / Base / Bad Cases

- Good: create a root folder, rename it immediately, drag two Projects into it,
  then nest another folder and reorder the Projects around it.
- Good: create folders inside Project A and distribute its pinned and unpinned
  Sessions while Project B remains an invalid drop target.
- Good: manually reorder two root Sessions, create another Session, and keep the
  new Session ahead of the manually ordered unpinned pair without losing their
  relative order.
- Good: resume an old manually ordered Session so it starts running; it must
  surface above the frozen manual band while it is active, then sink back under
  newer activity only after the next manual arrangement re-anchors the band.
- Good: drag a nested Project back to the root or directly into a sibling folder;
  flat Project/Session siblings visibly exchange positions during the drag.
- Base: a user with pre-feature UI state sees the unchanged flat sidebar until
  they create or drag into a folder.
- Bad: infer folder scope from the current selection, reparent a Session across
  Projects, allow duplicate sibling folder names, animate mixed subtrees as fixed
  rows, delete runtime records with a folder, or persist a cyclic/deeper tree and
  rely on restart normalization to change what the user saw.

### 6. Tests Required

- Pure `desktop-model` tests cover cross-Project rejection, cycle and whole-subtree
  depth rejection, exact relative/into/root ordering, direct-parent-only
  projection with root-only unplaced fallback, manual root Session ordering plus
  new-Session insertion, sibling-name validation, destination collision rejection,
  deterministic default/normalization naming, delete-promotion repair, bounded
  normalization, and stale-reference cleanup.
- UI-state tests decode legacy schema-v1 JSON without the additive field and
  round-trip a populated organization tree.
- GPUI source/interaction coverage asserts scoped create/rename/delete menus,
  row-level context-menu isolation, blur completion, typed Project/Session/folder
  drags, root drop targets, flat-list reorder previews, mixed-tree preview guards,
  detailed-mode de-duplication, and selected-Session ancestor reveal.

### 7. Wrong vs Correct

```rust
// Wrong: a visual folder silently changes authoritative ownership.
session.project_id = target_project_id;

// Correct: ownership determines scope; only local placement changes.
organization.move_into(
    &SidebarOrganizationItem::Session(session.id.to_string()),
    target_folder_id,
    &session_projects,
);

// Wrong: placement insertion time silently replaces established sidebar order.
organization.reconcile(&project_ids, &sessions_in_snapshot_order);

// Correct: root placements align with the existing projected Session order.
let ordered_sessions = ordered_sidebar_session_projects();
organization.reconcile(&project_ids, &ordered_sessions);
```

## Scenario: GPUI Agent Authentication Projection

### 1. Scope / Trigger

- Trigger: a user selects an Agent in the Management Center and the detail
  surface must show the current ACP authentication methods.
- Trigger: discovery, environment save, native Agent login, terminal login,
  logout, and terminal exit can complete out of order while the user changes
  Agent or authentication scope.
- The Agent detail surface must keep authentication understandable without
  exposing runtime verification, runtime-option, or Provider projection
  implementation panels.

### 2. Signatures

```text
auth_scope = (agent_id: String, provider_profile_id: Option<String>)

ManagementCenter {
  agent_auth_generation: u64,
  agent_auth_scope: Option<auth_scope>,
  agent_auth_catalog: Option<AgentAuthCatalog>,
  agent_auth_inputs: Map<(method_id, env_name), InputState>,
  agent_auth_operations: Map<agent_id, {
    operation_id, scope, method_id, phase: Running | Cancelling
  }>,
  agent_auth_terminal: Option<TerminalAuthActionDescriptor>,
  agent_auth_terminal_state: None | Running | Succeeded | Failed
}

load_agent_auth(force) -> BackendFuture<AgentAuthCatalog>
authenticate_agent(method_id, operation_id) -> BackendFuture<(AgentAuthCatalog, terminal?)>
cancel_agent_authentication(agent_id, operation_id) -> BackendFuture<bool>
logout_agent() -> BackendFuture<AgentAuthCatalog>
```

### 3. Contracts

- The catalog is rendered from the Agent's dynamic `AgentAuthMethod` list.
  `Agent`, `Environment`, and `Terminal` kinds each have their own action and
  input treatment; the UI never creates a generic API-key field for an Agent
  that did not advertise one.
- An auth callback may mutate state only when its generation and exact scope
  still match. Selecting another Agent/auth scope clears inputs, errors, catalog,
  terminal surface, and the old temporary terminal.
- Environment inputs are keyed by an unambiguous `(method_id, env_name)` value,
  masked when `secret`, and show only `configured` for an existing secret.
  Empty masked input means preserve; Clear is an explicit action. Plaintext
  values are sent only in the single backend mutation and are never copied to
  snapshots, Debug, or notices.
- The Agent page renders authentication first, followed by Provider Profile
  configuration. Runtime verification, runtime-option catalogs, and Provider
  projection internals are not rendered in the Agent detail surface.
- Logout is rendered only when the catalog advertises `supports_logout`.
  Discovery/auth errors are structured status text; they do not expose raw ACP
  envelopes or credential values.
- A terminal method opens a shared PTY surface with a bounded fixed panel size,
  retains the final output, shows running/succeeded/failed state, and treats
  non-zero or signaled exit as authentication failure. The temporary terminal
  is killed on close, scope change, runtime disconnect, or stale callback and
  is excluded from persisted workspace terminals.
- The UI exposes refresh/retry, loading, unavailable, not-verified,
  authentication-required, authenticated, and terminal-pending states without
  making a hover-only primary action.
- Authentication and logout use the existing Agent-keyed mutation lane, never
  the global Management mutation slot. A pending login blocks conflicting
  actions only for its target Agent; other Agents and their sessions remain
  usable. The operation task is retained independently from the currently
  selected auth scope so navigation cannot detach the backend work.
- While an Agent/environment authenticate call is waiting, that method's action
  becomes an accessible danger Stop action. The first click changes its phase
  to `Cancelling`, disables repeat clicks, and invokes the typed cancel request.
  A running terminal method uses the same Stop action and kills its temporary
  PTY. Successful cancellation clears pending state without presenting an error,
  after which the original sign-in action is available again.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| No runtime or disabled Agent | disable auth actions and show the unavailable state. |
| Discovery completes for an old scope/generation | ignore it; keep the current Agent/auth-scope state. |
| Environment method has no Profile | keep the action disabled and show the Profile-required state. |
| Required credential is explicitly cleared | refresh catalog, mark authentication required, and do not invoke ACP authenticate. |
| Selected method has a Running auth operation | render Stop; keep other methods for that Agent disabled. |
| Stop is clicked | transition to Cancelling once, cancel by exact operation id, and wait for authoritative completion. |
| Backend returns `agent_authentication_cancelled` | clear Agent-keyed pending state, keep auth required, and allow restart without an error notification. |
| Terminal callback is stale or terminal was closed | kill/release the old terminal if still owned; do not alter current auth state. |
| Terminal exits non-zero or by signal | show failed state and the structured exit diagnostic only. |
| Logout is not advertised | do not render the logout action. |

### 5. Good / Base / Bad Cases

- Good: selecting a new authentication scope while discovery is in flight leaves the
  new Profile's catalog intact when the old request returns.
- Good: two methods both contain a variable named `TOKEN`; their input state
  remains independent because the method id is part of the key.
- Good: a terminal login remains visible while running, then reports its final
  output and refreshes auth status after exit.
- Good: Codex browser login remains waiting while another Agent can be toggled
  or used; the Codex action becomes Stop and returns to Sign in after cancellation.
- Base: an Agent advertises no methods; the page shows a compact unavailable
  state and still allows Provider Profile management.
- Bad: show runtime validation or projection debug cards beside auth methods,
  fill a configured secret into an InputState, or let a stale callback replace
  the selected Agent's credentials.
- Bad: store login in `ManagementCenter.mutation`, disable every Agent action,
  or make closing the settings window the only way to abandon browser login.

### 6. Tests Required

- Desktop Management tests assert that the Agent renderer includes dynamic
  method kinds and authentication, while internal runtime panels are absent.
- Input-key tests assert `(method_id, env_name)` cannot collide and that masked
  configured values are represented by a placeholder only.
- Generation/scope tests assert stale discovery, mutation, logout, and terminal
  monitor callbacks do not mutate current state.
- Agent-keyed mutation tests assert auth reports its target Agent rather than
  occupying the global lane; renderer tests assert Running/Cancelling actions
  expose Stop and invoke `cancel_agent_authentication`.
- Terminal tests assert bounded surface creation, final output retention,
  success/failure/signal classification, and temporary-terminal cleanup.
- Run the locked `vibex-desktop`, `vibex-desktop-runtime`, and `vibex-terminal`
  tests plus dark-mode/responsive checks for the Management Center.

### 7. Wrong vs Correct

#### Wrong

```rust
self.auth_catalog = response.catalog;
self.auth_inputs.insert(variable.name, input);
self.mutation = Some(ManagementMutation::AgentAuth(method_id));
```

#### Correct

```rust
if response.generation == self.agent_auth_generation
    && response.scope == self.agent_auth_scope
{
    self.agent_auth_catalog = Some(response.catalog);
    self.agent_auth_inputs
        .insert((method_id, variable_name), input);
}
self.agent_mutations.insert(
    agent_id.clone(),
    ManagementMutation::AgentAuth {
        agent_id: agent_id.clone(),
        action: method_id.clone(),
    },
);
self.agent_auth_operations.insert(
    agent_id,
    AgentAuthPendingOperation {
        operation_id,
        scope,
        method_id,
        phase: AgentAuthOperationPhase::Running,
    },
);
```

The view owns transient presentation state; `DesktopRuntime` and the ACP
adapter remain authoritative for authentication and credentials.

## Scenario: GPUI Authentication-Source Cascade And Default Account Login

### 1. Scope / Trigger

- Trigger: the Composer's two-in-one or three-in-one runtime selector must let
  a user switch between Provider Profiles and the selected Agent's one default
  logged-in account, then choose a model or the Agent's own default behavior.
- `DesktopRuntime`/Backend owns catalog and authentication state. GPUI stores
  only the selected view, pending presentation state, and bounded desired
  request; mobile consumes the same projection through the remote backend.

### 2. Signatures

```text
RuntimeCascadeProjection {
  agents[], auth_sources[], models[], reasoning_efforts[], modes[]
}

ComposerRuntimeMenuView = Agent | AuthSource | Authentication | Model

RuntimeAuthSourceSummary {
  source, agent_id, label, kind, auth_source_revision,
  availability, account_hint?, model_catalog_status, supported_actions[]
}

RuntimeModelSelection = Explicit { model_id } | AgentDefault

New-session selector: AuthSource -> Model -> Effort -> Mode
Current-session selector: Agent -> AuthSource -> Model -> Effort -> Mode
```

### 3. Contracts

- The catalog's `auth_sources` list is independent of `options`. A source with
  no models, a stale catalog, or `RequiresAuthentication` must still render a
  stable source row and its status/action affordance.
- New-session menus skip the Agent level because the selected Agent is already
  implied by the surrounding composer. Current-session menus keep the Agent
  level and filter sources to that Agent. Both paths use the same
  `RuntimeCascadeProjection` and complete `SessionRuntimeSelection` values.
- Source rows show Provider Profile or AgentAccount semantics with distinct
  icon/label treatment. An AgentAccount row is the sole default account for
  that Agent, may show a bounded account hint, and must not expose Add account,
  Duplicate, account list, or account deletion controls.
- `Available` sources enter the model view. `RequiresAuthentication` opens the
  authentication view; `Verifying`/`DiscoveringModels` keeps the same row size
  with a progress state; temporary failure exposes retry; unsupported/config
  states remain actionable where the backend advertises an action.
- Browser/Agent-owned methods can complete in the popover. Terminal and
  Provider-required methods open Config Center, which owns PTY/environment
  input and the full login lifecycle. A successful login/verify returns to the
  model view only after the catalog is refreshed.
- If a source has no concrete model evidence, the model view shows the semantic
  label “Selected automatically by Agent”. The projection key is
  `agent-default`, but `RuntimeModelSelection::AgentDefault` is preserved in
  the request and no model sentinel is sent to ACP.
- Selecting a new source/model creates a complete desired selection with the
  catalog revision and stable idempotency key. It never locally changes
  effective state. Desired/effective differences render “Preparing”, “Waiting
  for current work”, “Needs sign-in”, or “Still using previous source”.
- Active turns are not reconfigured in place. The backend waits/rejects per its
  active-work policy; the UI does not disable unrelated Agents or fabricate a
  successful switch when the target fails.
- Context revision/catalog refresh invalidates old explicit model and effort
  choices. The UI clears an unavailable choice or asks for a fresh selection;
  it does not silently substitute a Provider or another account.
- Remote clients receive the same source/model projection and revisions. A
  read-only client may inspect but cannot authenticate or change the source;
  all permission checks remain server-side.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Source absent from current catalog | reject click/no mutation; refetch catalog. |
| Catalog revision changed after menu opened | backend CAS conflict; clear overlay and rebuild choices. |
| AgentAccount requires authentication | open authentication view; preserve old effective source. |
| AgentAccount has no model list | expose `AgentDefault`; never use `"default"` as a model id. |
| Login/verify changes context revision | refresh catalog and discard old model/effort selection. |
| Browser/terminal auth callback is stale | ignore it by auth generation and exact source/context id. |
| Runtime switch fails | keep old effective label and show actionable retry/login/configure state. |
| Read-only remote client attempts source/auth mutation | backend returns permission denial; local disabled state is convenience only. |
| Long label/account hint exceeds row width | truncate within a stable row; tooltip carries the bounded full label, never raw path. |

### 5. Good / Base / Bad Cases

- Good: new session opens the two-level menu, shows “Codex · default CLI
  account · Sign in”, completes browser login, refreshes models, and returns to
  the model list without creating a Provider Profile.
- Good: current session opens Agent -> AgentAccount -> AgentDefault, then later
  switches back to a Provider Profile; desired/effective feedback remains tied
  to the same logical session.
- Base: a Provider Profile exposes eight models while the Agent account exposes
  only AgentDefault; both source rows remain visible and independently usable.
- Base: terminal login routes to Config Center and returning to the composer
  preserves the selected Agent/source but reloads its status and catalog.
- Bad: hide an account source because its model list is empty, render a second
  account row for a relogin, set effective state optimistically, or silently
  fall back to a Provider after authentication failure.

### 6. Tests Required

- Shared GPUI model tests cover source grouping, AgentDefault projection key,
  model filtering by exact source, stable ordering, and revision invalidation.
- Desktop app tests cover two-level new-session and three-level current-session
  navigation, source status labels/icons, login subview, Config Center routing,
  and one-account-per-Agent rendering.
- Async generation tests cover stale catalog/auth callbacks, login completion,
  model refresh, failed switch feedback, and desired/effective reconciliation.
- Remote/client tests cover identical DTO projection, legacy capability
  filtering, read-only rendering, and permission-denied mutation handling.
- Responsive/dark-mode checks cover fixed menu row dimensions, long account
  hints, compact layout, and no overflow at desktop and phone widths.

### 7. Wrong vs Correct

#### Wrong

```rust
set_effective(selection);
let model_id = source.models.first().unwrap_or("default");
hide_source_when_models_empty();
```

#### Correct

```rust
let source = catalog.auth_sources_for(agent_id).find(source_id)?;
set_desired_runtime(catalog.revision, source, RuntimeModelSelection::AgentDefault);
render_status(source.availability);
// Backend commits effective state only after the source-specific switch is ready.
```

## Scenario: GPUI Management Section Lifetime

### 1. Scope / Trigger

- Trigger: a native management center contains independent dense forms and an
  Automation graph draft while async refreshes and mutations may finish out of
  order.

### 2. Signatures

```text
ManagementNavigation::switch(section, discard_dirty_current) -> bool
ManagementCenter::refresh() -> generation-fenced snapshot
AutomationGraphDraft::to_definition_request() -> Result<..., issues>
InputEvent::{Change, Focus, Blur, PressEnter { .. }}
```

### 3. Contracts

- Section entities live for the management center lifetime; switching sections
  does not recreate form state, pending mutation state, or retry context.
- A dirty section blocks navigation until an explicit discard confirmation. Each
  accepted switch increments a generation, and stale refresh completions are
  ignored.
- Management form subscriptions mark a draft dirty only for `InputEvent::Change`.
  `Focus`, `Blur`, and `PressEnter` are interaction events, not evidence that
  the input value changed; treating them as edits creates false discard prompts
  and can incorrectly mark credentials as touched.
- The graph draft is a pure model. Canvas controls only dispatch reducer actions;
  runtime/DB services execute and persist automation.
- Pairing, diagnostics, backup, and plugin projections contain bounded display
  values and never become a second source of durable state.

### 4. Validation & Error Matrix

- Dirty current section plus no confirmation -> switch returns `false`.
- Focus, blur, or submit without a value change -> keep the section clean.
- Value change -> mark the owning section dirty and preserve the draft until it
  is saved or explicitly discarded.
- Refresh completion with an old generation -> discard without mutating active
  section data.
- Invalid graph title/node/edge -> render validation issues and do not submit.
- CAS conflict -> keep the draft dirty and show reload/recovery guidance.

### 5. Good/Base/Bad Cases

- Good: editing a provider form, switching away, and returning preserves the
  input until the user confirms discard.
- Good: a refresh that completes after a section switch cannot replace the new
  section's visible error or draft.
- Base: a clean section can switch immediately and keeps authoritative data.
- Bad: subscribing to every `InputEvent` and marking the section dirty when a
  field merely receives focus.
- Bad: rebuilding a section entity on every tab click or clearing a form when a
  background query enters loading.

### 6. Tests Required

- Model tests cover blocked/confirmed section switches and generation increments.
- A GPUI event test emits `Focus` and asserts the section remains clean, then
  emits `Change` and asserts that the section becomes dirty.
- GPUI tests cover stale refresh fencing, dirty graph confirmation, and redacted
  Provider draft debug/serialization.
- Run the narrow layout/accessibility checks plus frontend and binding checks for
  any generated or state-contract change.

### 7. Wrong vs Correct

#### Wrong

```rust
self.active_section = next;
self.form = Default::default();

cx.subscribe(&input, |this, _, _: &InputEvent, _| {
    this.navigation.mark_dirty(section, true);
});
```

#### Correct

```rust
if self.navigation.switch(next, confirmed_discard) {
    self.generation = self.generation.saturating_add(1);
}

cx.subscribe(&input, |this, _, event: &InputEvent, _| {
    if matches!(event, InputEvent::Change) {
        this.navigation.mark_dirty(section, true);
    }
});
```

## Scenario: GPUI Desktop UI-State Persistence After Tauri Retirement

### 1. Scope / Trigger

- Trigger: changing GPUI desktop startup, persisted preferences, UI-state schema,
  corruption recovery, shutdown flushing, or backup behavior after the Tauri
  importer has been removed.
- The active contract is entirely Rust-owned. Browser storage, Tauri commands,
  generated import DTOs, and a retained exporter are not current inputs.

### 2. Signatures

```rust
UiStateStore::load_read_only(&self) -> Result<UiStateLoad, UiStateError>
UiStateStore::load_or_default(&self, now_ms: i64) -> Result<UiStateLoad, UiStateError>
UiStateStore::save(&self, state: &DesktopUiStateV1) -> Result<(), UiStateError>
UiStateStore::backup_snapshot(&self, backup_dir, now_ms)
    -> Result<UiStateBackupMetadata, UiStateError>
ThrottledUiStateWriter::queue(&mut self, state: DesktopUiStateV1, now_ms: i64)
ThrottledUiStateWriter::flush_if_due(&mut self, now_ms: i64)
    -> Result<bool, UiStateError>
ThrottledUiStateWriter::flush(&mut self) -> Result<(), UiStateError>
DesktopRuntime::ui_state_path(&self) -> PathBuf
```

### 3. Contracts

- `DesktopUiStateV1` in `<runtime-home>/desktop-ui-state.json` is the only
  persisted desktop presentation state. It contains bounded, non-secret
  preferences and references; SQLite remains authoritative for business data.
- Before `DesktopRuntime::start` acquires the selected home lock, the first frame
  may call only `load_read_only`. That path never writes, renames, quarantines,
  or prunes files.
- After runtime start owns the home lock, call `load_or_default`. Only a successful
  post-lock load may install `ThrottledUiStateWriter`; an unsupported schema or IO
  failure leaves persistence disabled so defaults cannot overwrite unknown data.
- Invalid JSON or invalid current-schema content is quarantined only by the
  post-lock load, with a bounded corrupt-backup set, then replaced in memory by
  normalized defaults. A future schema is returned as an error and is not
  quarantined.
- `save` normalizes a clone, writes a private temporary file, flushes it, atomically
  replaces the destination, and syncs the parent directory. Failed writes remove
  the temporary file best-effort and preserve the last valid destination.
- `backup_snapshot` copies the versioned UI-state file beside the business-data
  backup and returns bounded basename, size, schema, and SHA-256 metadata. It does
  not expose file contents or restore browser-storage values.
- Release rollback restores a published artifact and compatible backup. It never
  calls `desktop_ui_state_import`, reconstructs `DesktopUiStateImportRequest`, or
  reintroduces a Tauri/localStorage exporter.

### 4. Validation & Error Matrix

- Missing file -> normalized `DesktopUiStateV1::default()` with no recovery flag.
- Invalid JSON/current-schema value before lock -> defaults for the first frame,
  no filesystem mutation; quarantine remains pending.
- Invalid JSON/current-schema value after lock -> bounded corrupt backup plus
  defaults and `recovered_corrupt_state=true`.
- Unsupported future schema ->
  `validation/desktop_ui_state_version_unsupported`; do not write or quarantine.
- Normalization failure -> `validation/desktop_ui_state_invalid`; do not publish
  the temporary file.
- File IO or atomic replacement failure -> `storage/desktop_ui_state_io`; retain
  the previous destination and report a bounded persistence note.
- Home already owned -> `desktop_runtime_home_locked`; do not create a writer or
  start a second authoritative runtime.

### 5. Good/Base/Bad Cases

- Good: the first frame reads state without mutation, runtime startup acquires the
  home lock, performs the authoritative load, and then enables a throttled writer.
- Base: no UI-state file exists; defaults render and the first post-lock change
  creates the versioned file atomically.
- Bad: quarantine during first-frame preload, enable a writer after a future-schema
  error, treat UI references as business truth, or import deleted WebView storage.

### 6. Tests Required

- `cargo test -p vibex-desktop-model ui_state --locked` covers v0 migration,
  normalization, read-only behavior, corrupt quarantine/pruning, atomic save,
  throttled flush, and redacted backup metadata.
- `cargo test -p vibex-desktop-runtime --lib --locked` covers exclusive home-lock
  ownership and shutdown release.
- `cargo check -p vibex-desktop --locked` proves current shell wiring.
- `pnpm check:legacy-cutover` proves retired import DTOs, commands, paths, and
  dependencies do not return to active source.

### 7. Wrong vs Correct

#### Wrong

```rust
let load = UiStateStore::new(path).load_or_default(now_ms)?; // no home lock
let writer = ThrottledUiStateWriter::new(UiStateStore::new(path), 200);
```

#### Correct

```rust
let preload = UiStateStore::new(ui_state_path(&config.home_dir)).load_read_only()?;
let runtime = DesktopRuntime::start(config).await?; // owns the home lock
let load = UiStateStore::new(runtime.ui_state_path()).load_or_default(now_ms)?;
let writer = ThrottledUiStateWriter::new(
    UiStateStore::new(runtime.ui_state_path()),
    200,
);
```

## Historical Evidence: Retired Tauri UI-State Export

> **Retired at Checkpoint 2 (2026-07-29).** The complete scenario below records
> the one-time pre-cutover bridge. Its files came from the former Tauri shell that
> once occupied `apps/desktop`; those files, TypeScript signatures, Tauri commands,
> import DTOs, and test commands no longer exist and must not be implemented or
> used for rollback. The active replacement is the Rust-only persistence scenario
> above.

### 1. Scope / Trigger

- Trigger: the final Tauri shell must hand off persisted desktop preferences to
  the isolated GPUI Preview/RC shell during the release observation window.
- This is a frontend/backend boundary: browser storage is read in React, but
  Rust owns interpretation, validation, persistence, and rollback safety.

### 2. Historical Signatures (Retired)

```typescript
collectFrozenDesktopUiStateEntries(localStorage, sessionStorage)
  -> DesktopUiStateStorageEntry[] // exactly 25 frozen keys
exportTauriDesktopUiState(options?) -> Promise<DesktopUiStateImportResult>
api.desktopUiStateImport(DesktopUiStateImportRequest)
```

```text
localStorage/sessionStorage -> typed Tauri command -> desktop-ui-state.json
```

### 3. Contracts

- `FROZEN_DESKTOP_UI_STORAGE_KEYS` is the single frontend inventory. Every key
  is emitted even when its value is `null`; the exporter never calls
  `removeItem` and never scrapes WebView storage files.
- Transport shapes come only from the canonical `crates/core` DTOs. The request carries import
  schema, source shell/version, export timestamp, entries, mode, and optional
  checksum/reference fields; UI code does not redefine them.
- `first_import` may be retried idempotently for the same checksum. A changed
  snapshot returns `reimport_available` until an explicit `reimport` is chosen;
  `reset` is explicit. Session runtime ids, submission locators, and secrets are
  observed for checksum/inventory purposes but are not restored as durable GPUI
  state.
- Preserve the frozen keys' real encodings: `vibex.sidebarSessionOrder` is a
  workspace-to-session-order object, the legacy right-rail order uses
  `files|git|terminal`, and `vibex.rightRailPluginOrderMigrated` uses `"1"` as
  its completed marker. The Rust adapter maps these to canonical GPUI state.
- Browser fixture mode uses the same typed API/mock shape, while real Tauri
  runtime invokes the command. Migration errors keep the existing Tauri UI and
  legacy storage intact; status/error text is bounded and actionable.
- Before the runtime home lock exists, GPUI may only call
  `UiStateStore::load_read_only`; that first-frame preload cannot quarantine,
  replace, or flush a file. Import, corruption quarantine, authoritative SQLite
  reference lookup, and writer creation happen only after
  `DesktopRuntime::start` owns the selected home lock. A future-schema/read
  failure leaves the writer disabled so defaults cannot overwrite the file.
- GPUI channel selection is explicit and compiled into packaged artifacts.
  Preview and RC use isolated homes; a runtime variable cannot change an
  already packaged channel. An unchannelled development binary may opt into RC,
  but Stable requires an artifact built with `VIBEX_CHANNEL=stable` after
  transfer approval and uses the `desktop-stable` copy. No frontend
  selector may infer stable ownership.

### 4. Validation & Error Matrix

- Non-Tauri exporter call -> reject before reading storage.
- Missing/duplicate/frozen-key or medium drift -> typed backend validation error;
  no localStorage mutation occurs.
- Browser storage value is malformed -> Rust falls back by section and returns
  `invalidKeys`; the whole workbench is not discarded.
- Tauri command failure -> preserve the current browser state and expose a
  bounded retry/status path; never surface raw paths, secrets, or provider text.
- Unknown optional keys -> report in `ignoredKeys` and keep known preferences.
- Packaged/runtime channel mismatch -> `release_channel_override_rejected`;
  runtime-only Stable selection -> `stable_channel_requires_release_build`.

### 5. Good/Base/Bad Cases

- Good: a Tauri startup exports all 25 entries, leaves legacy keys untouched,
  and a typed RC import restores theme, widths, ordering, selected ids, and
  valid preview targets after stale references are removed while the isolated
  home lock is held.
- Base: a missing optional value yields a GPUI default while the other sections
  import successfully.
- Bad: copy only the Zustand blob, delete localStorage after export, cast an
  `unknown` payload in a component, or let a browser id list decide database
  existence.
- Bad: import or quarantine before `DesktopRuntime::start`, construct a writer
  before the lock is held, or let a runtime environment variable upgrade an RC
  artifact to Stable.

### 6. Tests Required

- Typecheck the desktop app and run binding drift after request/response changes.
- Assert the exporter inventory count/uniqueness and no `removeItem` calls.
- Browser mock tests exercise first import, reimport-required, reset, ignored
  keys, and command failure without starting a provider.
- Rust migration tests remain authoritative for checksum, atomicity, stale-id,
  corruption, and business-database non-mutation guarantees.
- Assert read-only preload leaves corrupt bytes untouched; runtime/GPUI tests
  assert post-lock reload, channel mismatch rejection, and Stable build-only
  selection.

### 7. Wrong vs Correct

#### Wrong

```typescript
const state = JSON.parse(localStorage.getItem("vibex-workbench") ?? "{}");
await invoke("desktop_ui_state_import", { state });
localStorage.clear();
```

#### Correct

```typescript
const request: DesktopUiStateImportRequest = {
  export: { schema, sourceShell: "tauri", sourceAppVersion, exportedAtMs, entries },
  mode: "first_import",
  expectedChecksum: null,
  references: emptyReferenceFixture
};
return api.desktopUiStateImport(request);
```

## Scenario: Shared Agent/File/Git Workflow Controller And Safe Remote Projection

### 1. Scope / Trigger

- Trigger: the native desktop and the native mobile client need the same Agent
  timeline, approval, file editor, and Git review behavior over either
  `NativeBackend` or `WebRemoteBackend`.
- The shared controller lives in `vibex-ui`; it may depend on
  `desktop-model` projections but must not depend on `DesktopRuntime`, HTTP
  envelopes, React, or provider-native payloads.

### 2. Signatures

```rust
AgentFileGitController::from_facade(&BackendFacade)
AgentWorkflowController::begin_session_load(session_id) -> AgentSessionLoadTicket
AgentWorkflowController::load_session(ticket) -> BackendFuture<AgentSessionSnapshot>
FileWorkflowController::begin_save_active() -> FileSaveOperation
FileWorkflowController::save_file(operation) -> BackendFuture<FileSaveOutcome>
FileWorkflowView { selected_path, active_file, editor_content, editor_base_revision, status, conflict }
GitWorkflowController::request_commit_confirmation(message, paths)
GitWorkflowController::begin_confirmed_commit() -> GitMutationOperation
```

### 3. Contracts

- `AgentSessionLoadTicket` carries a monotonic view generation and session id;
  stale completions cannot mutate the active view. Timeline restore pages from
  sequence `0` until `has_newer=false`, with a bounded 20,000-item projection.
- Timeline live events are sequence/session fenced; gaps mark authoritative
  refetch, and reconnect/disconnect is represented separately from RPC failure.
- Pending approvals are derived from authoritative timeline items. Resolution
  requests must match an allowed response and are coalesced by request id;
  duplicate authoritative request rows project one approval surface.
- Every file selection advances the workflow generation. A read completion is
  accepted only for that generation/workspace/path, and an edit/save may use a
  buffer only when its path still matches the active file. This prevents a late
  text read or a previous text buffer from becoming active after selecting a
  binary/image file. Reopening a cached dirty path uses `observe_external` and
  projects `{editor_content, editor_base_revision}` separately from the server
  snapshot, so a read never silently overwrites local edits.
- File saves send both `FileWriteRequest.expected_revision` and the mutation
  idempotency/revision envelope. A conflict retains local text and exposes a
  redacted-metadata comparison plus an explicit server reload action.
- Shared file editing accepts only UTF-8 text up to 1 MiB. Binary, truncated,
  and larger files are read-only/unsupported in this workflow.
- Git v1 exposes only status, diff, stage, unstage, and explicitly confirmed
  commit. Push, revert, branch/worktree, and history-rewrite actions are not
  represented by the shared controller.
- Git queries and mutations are fenced before backend execution and again when
  applying the response. Mutation identity is
  `{workspace_id, view_generation, operation_id}`; matching only the workspace
  is insufficient because a late completion can otherwise finish a newer
  mutation in the same workspace. Diff/status/commit responses must also match
  the requested path/staged flag or workspace.
- `AgentFileGitCapabilities` filters the backend snapshot for this v1 surface;
  remote capability discovery also omits file move/delete. Server authorization
  remains authoritative and is never replaced by client visibility.
- Shared workflow state/view, save outcome, approval, and commit-operation
  `Debug` implementations expose ids, phases, counts, byte lengths, and stable
  error codes only. Timeline text, file contents, diff lines, approval details,
  paths selected for commit, and commit messages must not enter logs/evidence.

### 4. Validation & Error Matrix

- View generation differs -> ignore result and keep the current projection.
- Timeline page/session/sequence mismatch -> `agent_timeline_page_invalid` or
  `agent_timeline_session_mismatch`; do not render the page as authoritative.
- Timeline exceeds the bounded projection -> `agent_timeline_limit_exceeded`.
- Permission is already resolved or has a disallowed response ->
  `agent_permission_not_pending` / `agent_permission_response_not_allowed`.
- File content exceeds 1 MiB -> `file_edit_too_large`; no local mutation is
  applied.
- File CAS mismatch -> `Conflict/file_revision_conflict`; never overwrite the
  server version silently.
- File read/save response generation, workspace, or path mismatch -> ignore the
  stale read or record `file_save_response_mismatch`; never activate the wrong
  file/buffer.
- File save operation no longer matches the active generation/path/pending save
  id -> `file_save_generation_stale`; do not call the backend write, and clear
  only that inactive buffer's pending marker when its stale outcome is observed.
- Git commit without confirmation -> `git_commit_confirmation_required`.
- Stale/non-current Git query or mutation -> `git_query_generation_stale` /
  `git_mutation_generation_stale`; no backend mutation is started for the stale
  operation.
- Git diff/status/commit response target mismatch ->
  `git_diff_response_mismatch` / `git_status_response_mismatch` /
  `git_commit_response_mismatch`; clear only the matching pending operation.
- Filtered dangerous operation -> `<operation>_unsupported`, even when a wider
  native facade has that capability for another desktop surface.

### 5. Good / Base / Bad Cases

- Good: the same `AgentFileGitController` is constructed from a Native or Remote
  facade; only the backend implementation changes, while view models and
  generation rules remain identical.
- Base: runtime-selection metadata is unavailable but the authoritative Agent
  timeline still loads and renders.
- Good: selecting a binary file after a text file leaves the prior buffer cached
  but not editable, and the active status becomes `Unsupported`.
- Bad: a stale file read replaces the newly selected file, a prior Git operation
  id completes a newer mutation, a conflict retries with a new revision, or a
  Compact UI calls `delete_path` directly.

### 6. Tests Required

- Controller tests assert stale generation rejection, complete timeline paging,
  sequence-gap refetch, approval prominence/deduplication, and session mutation
  fencing.
- File fixture tests assert tree/search bounds, 1 MiB enforcement, CAS conflict,
  local/server comparison, explicit reload, stale open rejection, and binary
  read-only status. A stale-save fixture must prove the backend file was not
  written and the old pending marker was released.
- A temporary real Git repository test asserts status/diff/stage/unstage and
  confirmed commit; the test must leave no changes in the developer worktree.
- Git model tests forge a stale operation id/workspace and mismatched diff path;
  they must be rejected without reaching the backend or changing the current
  mutation.
- Sentinel Debug tests format workflow state, approval, file conflict/save, and
  commit models and assert user text/file contents/diffs/messages are absent.
- Native mobile checks compile the controller graph; remote capability tests assert file
  move/delete are not advertised; Native desktop checks exercise the same
  facade construction path.

### 7. Wrong vs Correct

```rust
// Wrong: a view calls a provider/runtime, retries a stale save blindly, or
// applies a mutation using only the workspace as its fence.
runtime.files().write(&request).await?;
send_again_with_a_new_revision_after_timeout().await?;
if operation.workspace_id == active_workspace { apply(result); }

// Correct: the controller preserves CAS and the complete mutation identity.
let operation = files.begin_save_active()?;
let outcome = files.save_file(operation.clone()).await?;
files.apply_save_outcome(&operation, Ok(outcome));
if operation.generation == generation
    && pending_operation_id == operation.operation_id
{
    git.apply_paths_mutation(&operation, result);
}
```

## Scenario: Shared Terminal And ManagementCenter Workflow

### 1. Scope / Trigger

- Trigger: the native desktop and the native mobile client need one recoverable
  Terminal surface and one compact ManagementCenter over Native/Remote Backend
  facades.
- Portable ANSI presentation is owned by `vibex-terminal-ui`; PTY/process and
  socket ownership remain in the backend. The shared controller consumes raw
  `TerminalFrameBatch` bytes and never treats provider/config payloads as UI state.

### 2. Signatures

```rust
TerminalWorkflowController::refresh(workspace_id)
TerminalWorkflowController::attach(terminal_id)
TerminalWorkflowController::poll() -> BackendFuture<bool>
TerminalWorkflowController::send_input(TerminalInput)
TerminalWorkflowController::resize(rows, cols)
TerminalRawBuffer::apply_batch(&TerminalFrameBatch)
ManagementWorkflowController::refresh()
ManagementWorkflowController::create_pairing_offer(request)
ManagementWorkflowController::cancel_pairing_offer(offer_id)
ManagementWorkflowController::revoke_device(request)
```

### 3. Contracts

- Terminal output remains raw bytes until the shared emulator consumes it. Frame
  sequence, terminal id, `reset_required`, dropped-frame count, and generation are
  all fenced before presentation; a gap/rewind clears the incremental buffer and
  rebuilds from the returned batch rather than appending across a discontinuity.
- Raw frame memory is bounded by both frame count and byte budget. Eviction is
  represented in metadata and never exposes output bytes through `Debug`.
- Terminal `list/create/attach/input/resize/close` operations require the filtered
  capability snapshot. A read-only paired device can attach and render but cannot
  send input, and a disconnected/reconnecting state never invents a local shell.
- Compact key-bar actions include Esc, Ctrl, Tab, arrows, Enter, and Backspace;
  every action has a >=44px target and is not hover-only. Ctrl latch state belongs
  to the controller, so keyboard blur does not lose the modifier.
- Host safe-area and keyboard insets reduce the visible terminal viewport. The
  controller keeps the recent output region inside that bounded visible height.
- ManagementCenter v1 projects only Agents, redacted Provider profiles, health,
  Relay status, paired devices, audit count, and short-lived pairing offers.
  Provider secrets, raw config, public keys, launch challenges, and raw audit
  payloads are not retained in shared state/debug output.
- Management section switches preserve long-lived state and require explicit
  discard when the current section is dirty. Refresh and mutation completions are
  generation/operation fenced; stale responses cannot replace a newer section.
- Pairing offers are server-generated and short-lived. Cancel/revoke actions are
  capability-gated and delegated to the authoritative runtime; Compact displays
  them as explicit touch actions.
- Remote clients may list redacted Provider profiles and health when authorized,
  while profile selection, device administration, and pairing creation remain
  unavailable unless the backend advertises the corresponding operation.

### 4. Validation & Error Matrix

- Terminal target/sequence mismatch -> `terminal_frame_target_mismatch` /
  `terminal_frame_sequence_gap`; do not append the batch.
- `reset_required` or dropped-frame increase -> rebuild the emulator before
  applying returned bytes; never claim a contiguous incremental stream.
- Raw frame count/bytes exceed budget -> evict oldest complete frames and retain
  bounded metadata.
- Input on a read-only or unavailable capability -> structured permission or
  unsupported error; no backend write is attempted.
- Dirty Management section without explicit discard -> switch returns `false`.
- Pairing/device response from an old operation -> `management_operation_stale`;
  retain the current offer/device list.
- Debug/evidence containing terminal bytes, pairing fragment/challenge, public
  key, provider secret, or raw audit text -> fail the redaction gate.

### 5. Good / Base / Bad Cases

- Good: Native and Remote controllers receive identical raw frame batches and
  produce the same provider-neutral view; only the backend transport differs.
- Good: a slow client reaches a dropped-frame gap, rebuilds, and resumes with a
  bounded raw buffer and no duplicated bytes.
- Base: Remote profile selection is unavailable and the UI renders a structured
  capability state rather than opening a local config file.
- Bad: convert terminal output to lossy UTF-8 before the emulator, create a local
  mobile shell, expose a pairing challenge in `Debug`, or let a stale health/device
  response overwrite a newer ManagementCenter generation.

### 6. Tests Required

- Portable emulator tests cover ANSI/CJK/frame projection on native and the
  platform-neutral fallback compiles without `polling`, `home`, PTY, or runtime crates.
- Terminal controller tests cover contiguous replay, rebuild/gap, bounded raw
  memory, read-only input rejection, key-bar touch discoverability, and keyboard
  viewport math.
- Management model tests cover dirty-section confirmation, capability filtering,
  profile/device/health redacted projections, pairing cancel/revoke fencing, and
  sensitive `Debug` output.
- Remote backend tests assert redacted profile/health capabilities and that device
  administration/profile selection are not advertised when unsupported.
- Run the locked Terminal/UI/Remote tests, native mobile gate, and
  workspace Rust quality gate before commit.

## Scenario: Current-Worktree Changes Lifecycle And Conflict Projection

### 1. Scope / Trigger

- Trigger: GPUI Changes or sidebar code renders managed Worktree readiness,
  merge/lifecycle actions, a target-owned conflict, or Agent assistance.
- `GitWorktreeLifecycleSnapshot` is the single authoritative input for both the
  detailed Changes surface and compact Workspace/Session identity. The view
  never owns a second operation state or infers Git completion from a toast.
- Desktop is the mutation surface. Mobile may render negotiated read-only
  lifecycle state but never expose local Worktree mutation controls.

### 2. Signatures

```text
WorktreeLifecycleView {
  workspaceId,
  managed: GitManagedWorktreeRecord?,
  readiness: GitWorktreeReadinessRecord?,
  operation: GitWorktreeOperationRecord?,
  targetOwned: bool,
  state: Working | Reviewing | Ready | Queued | Merging |
    NeedsResolution | Aborting | Archiving | Archived | Restoring |
    Discarding | Discarded | Failed | NeedsAttention
}

WorktreeLifecycleView::from_snapshot(workspaceId, snapshot)
  -> WorktreeLifecycleView?

WorktreeLifecycleConfirmation =
  Merge(GitWorktreeMergePlan)
  | Archive { request, preflight }
  | Restore { request, preflight }
  | Discard { request, preflight }
  | Continue(GitWorktreeOperationRequest)
  | Abort(GitWorktreeOperationRequest)

WorkspaceContextProjection {
  workspaceId, workspaceMode, workspaceRoot, branch,
  managedWorktreeId, gitDirty, worktreeLifecycleState
}
```

Capability contract:

```text
GitWorktreeRead             -> fetch/render lifecycle snapshot
GitWorktreeLifecycleMutate  -> readiness, merge, conflict, archive/restore/discard controls
```

### 3. Contracts

- Code Workbench loads lifecycle state on Workspace activation and with Git
  refresh. Results are fenced by the Workspace generation. If a refresh is
  already running, set one reload request and fetch again after completion;
  concurrent polling must not drop the newest state or spawn an unbounded task
  set.
- Every lifecycle snapshot, plan/preflight query, readiness update, and mutation
  completion captures the exact `{workspaceId, generation}` before dispatch and
  may change pending/error/confirmation/snapshot state only while that fence
  still matches. A Workspace switch resets the task slots and pending state;
  the old completion is ignored rather than applied to the new Workspace.
- `WorktreeLifecycleView::from_snapshot` first selects a visible operation owned
  by the current target Workspace, then a source operation. A normal checkout
  therefore has no managed header, while the same checkout still receives a
  persistent conflict/needs-attention banner when it owns the target operation.
- The Changes header shows managed branch, fixed target, readiness, dirty state,
  exact-head summary, and concrete lifecycle actions. Confirmation state stores
  typed plans/preflights, not reconstructed labels or booleans. Changed plan
  facts clear stale confirmation and require another review.
- `Queued` remains visibly actionable through `Review merge`, which requests a
  fresh typed merge plan. Reaching the front never auto-executes the previously
  confirmed plan; changed target facts require another explicit confirmation.
- Conflict rows are derived from the target-owned operation and render before
  ordinary Changes. Their typed category and binary state come from Core DTOs.
  Active conflict paths are removed from the ordinary tree and generic
  stage/commit selection; target/source version selection and stage use the
  operation-scoped Backend methods.
- Continue stays disabled until the authoritative operation has no unmerged
  entries. Continue and Abort each show a named confirmation. Abort copy states
  that only the target resolution scene is discarded and the source Worktree is
  unchanged.
- Merge conflict/needs-attention completion focuses the target Workspace's
  Changes surface. Agent assistance creates or reuses the operation-associated
  target Session, injects bounded structured context with a deterministic key,
  and uses its own task slot. It must not set global `agent_action_pending` or
  prevent unrelated Sessions from running.
- Sidebar detailed rows and compact Worktree icons consume
  `WorkspaceContextProjection.worktreeLifecycleState`. Pending/running Archive,
  Restore, and Discard keep their own labels instead of appearing as Merge.
  Unknown/ambiguous states render NeedsAttention and remain actionable through
  the detailed Changes surface.
- Rendering `GitWorktreeRead` without `GitWorktreeLifecycleMutate` is valid:
  branch/readiness/conflict state remains visible, while every mutation and its
  confirmation entry point is absent, including conflict resolution, staging,
  and Agent-assistance controls. Read-only users may still inspect conflict
  diffs and open a terminal. Capability hiding is presentation only; the Backend
  still rejects unsupported calls.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Lifecycle response belongs to an older Workspace generation | Ignore it; preserve the current Workspace snapshot. |
| Lifecycle plan/readiness/mutation completes for another Workspace ID or generation | Ignore the entire completion, including pending/error/confirmation changes; the current Workspace owns its own task state. |
| Refresh is requested while one is loading | Coalesce one follow-up load; do not lose it or run parallel unbounded loads. |
| Current checkout is neither managed nor a target | Render ordinary Changes with no lifecycle header/banner. |
| Current checkout owns NeedsResolution/NeedsAttention | Render the persistent target banner and conflict rows even without a managed source record. |
| Conflict path also appears in ordinary Git status | Show it only in the typed conflict section; exclude it from generic selection. |
| Backend loses `GitWorktreeLifecycleMutate` | Remove mutation controls/confirmation; retain read-only projection when `GitWorktreeRead` remains. |
| Merge/preflight returns stale-plan error | Clear old confirmation, refresh lifecycle, and require a new plan. |
| A queued merge reaches the front or its target facts change | Keep a visible merge-review action, fetch a fresh plan, and require explicit confirmation before execution. |
| Assistance operation/Session fence is invalid | Show the stable Backend error; do not fall back to another Workspace or global Agent lock. |
| Continue/Abort succeeds or conflict is returned | Refresh status and lifecycle, refresh sidebar projection, and focus target Changes when attention is required. |
| Lifecycle state is unknown | Render NeedsAttention; never treat it as Working, Ready, or success. |

### 5. Good / Base / Bad Cases

- Good: a managed source is marked Ready, reviews an exact merge plan, enters a
  conflict, and the UI moves to the target Changes surface where typed conflict
  rows precede ordinary changes.
- Good: the user asks an Agent for help; the associated target Session opens,
  other Sessions keep running, and only the explicit Continue confirmation can
  finalize the merge.
- Good: a remote read-only client displays `Archived` or `NeedsResolution`
  without showing Archive, Discard, Continue, or Abort controls.
- Base: a CurrentCheckout Workspace with no managed or target-owned operation
  behaves exactly like the ordinary Git Changes surface.
- Bad: keep a page-local merge status after navigating away, infer conflicts
  from `GitChangeKind` alone, stage active conflicts through generic selection,
  reuse `agent_action_pending` for assistance, or render a disabled mutation
  control on a client that cannot call it.

### 6. Tests Required

- Desktop-model tests assert target-operation precedence, source/target projection
  from one snapshot, full lifecycle-state ordering, and distinct
  Archiving/Restoring/Discarding labels.
- Git Workbench model tests assert conflict paths precede ordinary rows and are
  excluded from generic select-all, stage, and commit path sets.
- GPUI source-contract tests assert managed header, persistent target banner,
  typed conflict actions, named confirmations, stale-plan refresh, exact
  Workspace ID/generation fences for reads and mutations, queued merge review,
  capability gates, and Agent assistance's dedicated task/deterministic message
  contract.
- Backend fixture tests keep Native, disconnected, and Remote Git trait surfaces
  exhaustive; remote tests assert read capability never implies lifecycle
  mutation.
- Run Desktop/model/UI tests and `pnpm check:rust`. When visual review is
  deferred, the spec statement must explicitly say `model_passed_visual_pending`
  rather than claiming a passed screenshot review.

### 7. Wrong vs Correct

#### Wrong

```rust
self.merge_state = Some("conflict".into());
self.git.select_path(conflict_path, false);
self.agent_action_pending = true;
render_merge_button_even_when_remote();
```

#### Correct

```rust
let view = WorktreeLifecycleView::from_snapshot(&workspace.id, &snapshot);
self.git.set_lifecycle_conflict_paths(target_conflict_paths(&view));

if capabilities.git.supports(BackendOperation::GitWorktreeLifecycleMutate) {
    render_typed_lifecycle_actions(view);
}

start_operation_assistance_task_without_blocking_other_agent_sessions();
```

## Scenario: Desktop Sidebar Session Filter

### 1. Scope / Trigger

- Trigger: changing what the left column keeps on screen, the toolbar's filter
  menu, or how a narrowed column interacts with batch selection, drag, and
  "locate current session".

### 2. Signatures

```rust
enum SidebarSessionFilter { All, Running, WaitingForYou, Unread, Failed, Pinned }

fn sidebar_session_matches_filter(
    session: &AgentSession,
    filter: SidebarSessionFilter,
    display_state: AgentSessionState,
    unread: &BTreeSet<String>,
    pinned: &BTreeSet<String>,
) -> bool;

fn VibexWorkbench::sidebar_filtered_groups(&mut self) -> Rc<Vec<SidebarProjectProjection>>;
fn VibexWorkbench::set_sidebar_session_filter(
    &mut self,
    filter: SidebarSessionFilter,
    cx: &mut Context<Self>,
);
```

### 3. Contracts

- The filter is presentation state on the shell, not part of the persisted
  sidebar arrangement. It disappears on restart, and the remote sidebar
  projection never learns about it.
- `sidebar_filtered_groups` narrows the cached projection instead of compiling
  the predicate into `sidebar_project_projections_with_workspace_order`: the
  cache still holds every row, and switching the filter walks sessions rather
  than rebuilding workspaces, agent summaries, and the organization tree.
- The predicate reads the same `display_state` the status column draws
  (`sidebar_session_display_state` plus `session_awaits_user_input`), so a row
  is never hidden for a reason it does not also show. `Initializing` counts as
  running, `NeedsInput` as waiting for the reader.
- That `display_state` starts from `AgentSession::display_state`, the one shared
  projection, never from `session.state` directly. A terminal-mode session's
  persisted state only answers "is this session open"; its Agent's observed
  activity is what every list reports. Reading the lifecycle state here put a
  working terminal Agent in the `All` bucket and out of `Running`.
- A project — and, in the detailed hierarchy, a worktree — with no visible row
  leaves the column. Its `agent_summary` stays authoritative wherever the card
  still paints, exactly as it does for a search that narrows rows.
- A group's members are drawn from the organization tree rather than the
  projection, so `render_group_navigation` asks
  `sidebar_session_visible_under_filter` for the same answer.
- A narrowing filter prunes the batch selection and the shift/ctrl selection to
  the rows it leaves visible, and drops the selection anchor with them. "Select
  all" and the batch bar's total count describe the painted rows, never the
  runtime's complete list.
- "Locate current session" clears the filter when it would hide the open
  session, because the button promises to bring that row into view.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Filter is `All` | The cached projection is returned untouched |
| Filter hides every session of a project | The project card leaves the column |
| Filter hides every session of one worktree | That worktree card leaves the detailed column |
| Empty column while a filter is on | Names the filter, offers "Show all sessions" |
| Filter changed while a batch selection is held | Hidden rows leave the selection and the anchor |
| Open session hidden by the current filter | Row stays hidden until the filter changes or Locate clears it |
| Group member hidden by the filter | The group row does not paint that member |

### 5. Good/Base/Bad Cases

- Good: choosing "Unread" leaves exactly the sessions whose rows carry the
  unread dot, and the funnel reads as selected until the filter is cleared.
- Base: no filter is on, so the column paints the projection the cache already
  holds and costs one `Rc` clone.
- Bad: hiding rows by editing the persisted organization tree, counting hidden
  sessions in "Select all", or filtering a row by a state the row does not draw.

### 6. Tests Required

- `sidebar_session_matches_filter` tests cover every filter, the initializing
  and needs-input equivalences, and the unread/pinned shell sets.
- A source-inspection test asserts the setter prunes both selections against the
  filtered projection, that the renderer paints it, and that the empty row names
  the filter with a way out.

### 7. Wrong vs Correct

#### Wrong

```rust
// Filtering by rewriting the persisted tree, and counting hidden rows.
self.ui_state.sidebar.organization.retain_visible(filter);
self.sidebar_state.selected_ids = self.sessions.iter().map(id).collect();
```

#### Correct

```rust
let groups = self.sidebar_filtered_groups();
let visible = groups.iter().flat_map(|group| &group.compact_sessions);
self.sidebar_state.selected_ids.retain(|id| visible.any(|session| session.id == id));
```

## Scenario: Terminal Agent Status Reports (OSC 7501)

### 1. Scope / Trigger

- Trigger: any change to how a native terminal Agent's state is observed, or to
  the PTY host that sits between the CLI and Vibex.

### 2. Signatures

```rust
// vibex-terminal-ui
pub enum ProgramState { Idle, Working, Done, Blocked, Error, Clear }
pub struct ProgramStatus { pub state: ProgramState, pub kind: Option<String>, pub id: String, pub app: String }
pub struct ProgramStatusScanner { /* ... */ }
impl ProgramStatusScanner {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<ProgramStatus>;
}
pub const PROGRAM_STATUS_PROBE: &[u8];        // ESC ] 7501 ; ?
pub const PROGRAM_STATUS_PROBE_REPLY: &[u8];  // ESC ] 7501 ; ? ESC \
pub fn probe_length(bytes: &[u8]) -> Option<Option<usize>>;
pub fn is_probe_prefix(bytes: &[u8]) -> bool;
```

### 3. Contracts

- The protocol is the Agent CLI stating its own state; it is not scraped from
  the screen. It outranks every bottom-of-screen rule in
  `crates/desktop-runtime/src/terminal_observation.rs`.
- **A terminal must answer the capability probe.** A CLI that reports its state
  sends `ESC ] 7501 ; ? ESC \` first and emits nothing if the terminal does not
  echo it back. Parsing reports without answering the probe is a terminal that
  never receives one — the bug this contract exists to prevent.
  `TerminalCompatibilityResponder` answers it on the PTY reader thread, before
  the bytes reach any screen, and consumes the probe so it is never drawn.
- State reports themselves are not consumed: they must reach the emulator, which
  parses and swallows them (they carry no printable content).
- The state words are the program's. `idle` and `done` both read as `Idle`;
  `working` as `Working`; `blocked` as `Waiting`; `error` as `Failed`; `clear`
  withdraws the record, after which the screen rules are the evidence again. An
  unknown word is ignored, never guessed at.
- Only the root record (`id` empty) describes the session. A record a program
  opens for one of the things it runs must not paint the row.
- A report is not damped: `working -> idle` waits for
  `IDLE_CONFIRMATIONS` agreeing *scans*, because a blank TUI frame is not a
  finished turn. A report is a turn boundary the program asserted.
- Source is `TerminalActivitySource::Hook` whenever the reading came from a
  report, so a reader can tell a confident answer from a screen guess.
- The PTY byte tap queues its update; the runtime sweep is the single publisher.
  The tap runs on the reader thread and must not touch the store or the event bus.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Probe `ESC ] 7501 ; ?` (either terminator, any read boundary) | Reply echoed once, probe not drawn |
| Report split across reads | One report, no duplicate |
| `state=working` / `state=idle` / `state=done` | `Working` / `Idle` / `Idle`, source `Hook` |
| `state=blocked` | `Waiting` at once, source `Hook` |
| `state=error` | `Failed`, projects to `Error` |
| `state=clear` | Record dropped; screen rules take over |
| `state=bogus` | Ignored |
| Report with a non-empty `id` | Ignored for the session state |
| Screen says `Press Ctrl-C again to exit` | `Exited` still wins over a stale report |
| Report body never terminated | Buffer bounded, dropped |

### 5. Good/Base/Bad Cases

- Good: Claude Code starts, the host echoes the probe, and the first
  `state=idle`/`state=working` pair reaches the sidebar without any screen rule
  matching.
- Base: an Agent that does not speak the protocol is unaffected — its screen
  rules run exactly as before.
- Bad: implementing the report parser without the probe reply (the CLI stays
  silent), treating `done` as `Unknown` (the completion is lost), or letting a
  child record settle the session.

### 6. Tests Required

- `vibex-terminal-ui`: split reports, both terminators, unknown word, child
  record, `clear`, the probe not being a report, bounded buffer.
- `vibex-terminal`: every responder case plus one end-to-end child that writes
  the probe and checks the bytes it reads back.
- `vibex-desktop-runtime`: report outranks the screen, `blocked` publishes at
  once, `error` is `Failed`, `clear` falls back to the rules, the exit notice
  still wins, a tap update is published by the next sweep.

### 7. Wrong vs Correct

#### Wrong

```rust
// The reports are parsed, but the program was never told the terminal can
// receive them, so it never sends any.
let reports = scanner.push(bytes); // always empty
```

#### Correct

```rust
// The PTY host answers the handshake, so the program starts reporting.
if let Some(Some(length)) = vibex_terminal_ui::probe_length(remaining) {
    writer.write_all(vibex_terminal_ui::PROGRAM_STATUS_PROBE_REPLY)?;
    index += length;
}
```

## Scenario: Terminal Session Display State

### 1. Scope / Trigger

- Trigger: any surface that reports a session's state — a sidebar row, a session
  group tab, a workspace card or project badge, a phone row, a TUI row — and any
  change to how a terminal-mode session's Agent activity is observed.

### 2. Signatures

```rust
impl AgentSession {
    pub fn is_terminal(&self) -> bool;
    pub fn terminal_activity(&self) -> Option<TerminalActivity>;
    pub fn display_state(&self) -> AgentSessionState;
}
```

### 3. Contracts

- `display_state` is the one projection. Every list resolves a session through
  it; no layout re-derives the answer from `session.state`.
- A terminal-mode session's persisted `state` only answers "is this session
  open". What the row exists to report — working, parked on the reader, settled
  — is the observation in `session.terminal`.
- `Unknown` and a missing observation keep the lifecycle state. `Unknown` is a
  real answer, not "idle": claiming idle while the CLI waits on an approval
  prompt is a claim the reader would act on. A failed launch keeps `Error`,
  which is also not an observation.
- The projection lives on `AgentSession` in `vibex-core`, and `vibex-ui`'s
  `display_state` delegates to it, so the shared UI contracts, the workspace
  aggregates in `vibex-desktop-model`, and the clients cannot drift apart.
- Aggregates count what their rows report. A workspace card, a project badge, a
  collapsed group and a Tab order all take `display_state`, never the raw
  lifecycle state.
- The observation is sidebar shape: `session_snapshot_sidebar_changed` compares
  `display_state` and the terminal completion clock `session_completion_at_ms`
  (a terminal session's `completed_at_ms`, and `0` for everything else), so a
  terminal Agent that starts, stops or finishes a turn invalidates the cached
  sidebar projection. An ACP completion is already a compared sequence. Freshness
  ticks (`observed_at_ms`) are not shape and must not rebuild it.
- A terminal session's unread mark is raised from its own completion clock, not
  from a timeline item it never has: `mark_terminal_completions_unread` inserts
  into the same `unread_agent_completion_session_ids` the ACP path uses, guarded
  by the same per-session watermark so a replayed snapshot cannot raise a dot for
  a turn the reader watched end.
- `completed_at_ms` is stamped only when the activity leaves `Working`. An idle
  reading on its own is not a completion — it is also the first thing a CLI
  reports — and a steady idle screen must not keep re-raising the mark.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| ACP session, any state | `display_state == session.state` |
| Terminal session, activity `Working` | `Running` (row pulse, aggregate running) |
| Terminal session, activity `Waiting` | `NeedsInput` (attention glyph, aggregate waiting) |
| Terminal session, activity `Idle` | `Idle` |
| Terminal session, activity `Failed` | `Error` (danger dot, aggregate failed) |
| Terminal session, activity `Unknown` | `session.state` |
| Terminal session with `terminal: None` | `session.state` |
| Terminal Agent starts or stops working | `session_snapshot_sidebar_changed` is true |
| Observation timestamp only advances | `session_snapshot_sidebar_changed` is false |

### 5. Good/Base/Bad Cases

- Good: a native-terminal Claude session whose CLI blocks on an approval prompt
  paints the attention glyph in the drawer, counts as waiting on its workspace
  card, and matches the "Waiting for you" filter.
- Base: an ACP session is unaffected — the projection returns its lifecycle
  state, so no existing layout changes behavior.
- Bad: reading `session.state` in a row or an aggregate (the terminal row then
  reads idle forever), keeping a second terminal-only mark builder beside the
  shared gate, or treating `Unknown` as `Idle`.

### 6. Tests Required

- `vibex-ui` asserts its `display_state` equals `AgentSession::display_state`
  for every activity, and that an ACP session keeps its lifecycle state.
- `vibex-desktop-model` asserts a terminal `Working`/`Waiting`/`Failed` session
  counts in `WorkspaceAgentSummary`, and that `project_sidebar_rows` emits the
  projection.
- `vibex-desktop` asserts a changed observation makes
  `session_snapshot_sidebar_changed` true while a freshness-only tick does not,
  and that a newly stamped completion is shape.
- `vibex-terminal-ui` asserts the OSC 7501 scanner parses split reports, ignores
  an unknown state word and never treats a child record or the capability probe
  as the session's state.
- `vibex-terminal` asserts the PTY host answers `ESC ] 7501 ; ?` over a real
  child, because a CLI that speaks the protocol stays silent when it is not
  answered.
- `vibex-desktop-runtime` asserts a report outranks the screen, that `blocked`
  publishes at once, that `error` reads as `Failed`, that `clear` falls back to
  the rules, and that an update queued by the byte tap is published by the next
  sweep.

### 7. Wrong vs Correct

#### Wrong

```rust
// The terminal row and the aggregate both read the open row, not the Agent.
let state = session.state;
match session.state {
    AgentSessionState::Running => summary.running += 1,
    _ => {}
}
```

#### Correct

```rust
let state = session.display_state();
match state {
    AgentSessionState::Running | AgentSessionState::Initializing => summary.running += 1,
    AgentSessionState::NeedsInput => summary.needs_input += 1,
    _ => {}
}
```
