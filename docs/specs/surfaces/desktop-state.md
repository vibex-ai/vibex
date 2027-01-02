# Desktop State & Preferences

Surface state is split into authoritative server state, local UI state,
streaming presentation buffers, and persisted preferences. Keep this separation
strict so remote reconnect and multi-device control remain reliable.

GPUI Desktop and native clients use Backend-driven Controllers and versioned
Rust UI state (`vibex-desktop-model` + `DesktopRuntime`).

## State Categories

Server state:
- Projects, workspaces, sessions, timelines, files, Git state, terminals,
  Provider profiles, MCP, Skills, devices, audit logs, and health checks.
- Owned by `DesktopRuntime` and projected through `NativeBackend` / `WebRemoteBackend`.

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
- Native Shell (`nsh`) polls remote terminal subscriptions on the process Tokio
  runtime, not on the renderer's executor. Deliver batches to the mounted
  emulator through a bounded channel, cancel the old stream on reattach, and
  forward the last measured grid size even if layout ran before the remote
  terminal was ready.
- For `nsh` mobile terminal input, the fixed keyboard button focuses a native
  input independent of the emulator grid. Convert committed edits to PTY bytes
  (`DEL` for deletion and `CR` for Return); keep a one-character seed so
  Backspace is observable even before any text is typed. Never forward the
  seed or intermediate IME composition. In regression tests, press the
  keyboard button and assert outgoing bytes, not just visible emulator output.

Sidebar revisions are content hashes, not increasing counters. Clients may
pass a displayed revision as a precondition for relative moves, but must not
discard a returned snapshot because its hash is numerically smaller. The `nsh`
client serializes snapshot reads and mutations and preserves the latest local
hierarchy choice while its absolute mutation is in flight.

Persisted preferences:
- Theme, layout sizes, sidebar collapsed state, recent projects, local display
  settings, and safe non-secret UI preferences.
- Interface font and code font settings are local UI preferences.
  Store a selected font family name from the locally detected/fallback option
  list plus bounded numeric font size and font weight values. Do not store
  arbitrary CSS strings or backend-synced configuration.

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

For cross-entity callbacks, window activation (`defer_window_activation`), and
owned-window removal (`defer_window_removal`) that can synchronously re-enter a
leased entity via `observe_window_activation` or `on_window_closed`, follow the
full re-entrancy contract in
[Desktop Components — Entity Update Reentrancy](./desktop-components.md#entity-update-reentrancy).

## Scenario: GPUI Desktop UI-State Persistence

### 1. Scope / Trigger

- Trigger: changing GPUI desktop startup, persisted preferences, UI-state schema,
  corruption recovery, shutdown flushing, or backup behavior.
- The active contract is entirely Rust-owned. Browser storage and retired
  migration exporters are not current inputs.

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
  calls retired browser-storage import commands or reconstructs retired import
  DTOs.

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
  error, treat UI references as business truth, or import legacy browser storage.

### 6. Tests Required

- `cargo test -p vibex-desktop-model ui_state --locked` covers v0 migration,
  normalization, read-only behavior, corrupt quarantine/pruning, atomic save,
  throttled flush, and redacted backup metadata.
- `cargo test -p vibex-desktop-runtime --lib --locked` covers exclusive home-lock
  ownership and shutdown release.
- `cargo check -p vibex-desktop --locked` proves current shell wiring.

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
  the scrollbar rule in the desktop component guidelines).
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
vibex_locale::Locale::from_system_tag(Option<&str>) -> Locale // crates/vibex-locale/src/locale.rs, re-exported by crates/vibex-ui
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
  native platform's first preferred locale during Native Shell (`nsh`) host
  bootstrap before rendering the first native screen, then use that locale for
  startup, pairing, session, approval, and workspace copy.
- Platform detection belongs in the app crates; shared classification lives in
  `crates/vibex-locale/src/locale.rs` (`Locale::from_system_tag`) and is
  re-exported by `crates/vibex-ui`. Do not make shared locale or UI crates
  depend on an OS runtime API.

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

- `cargo test -p vibex-locale --locked` and `cargo test -p vibex-ui --locked`
  cover BCP-47/POSIX classification and non-Chinese fallback.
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
