# TUI Client Architecture

The character-grid client (`crates/vibex-tui`, binaries `vibex`,
`vibex-server tui`, `vibex-desktop tui`) is a **client**, not a second runtime.
These rules are enforced by tests in `crates/vibex-tui/tests/contracts.rs`; a
change that breaks one of them is a design change, not a lint fix.

For user-facing interaction, visual language, composer/paste workflows, page
descriptions, environment variables, and the testing command table, see
[Vibex TUI](README.md).

## 1. Positioning

`crates/vibex-tui` is the third client alongside the desktop app and the native
mobile app. It consumes the same domain traits and the same workflow
controllers, so it cannot develop its own interpretation of a session, an
approval, or a capability grant.

```text
desktop GUI ─┐
             ├─► DesktopRuntime (sole authority) ─► RemoteGateway ─► remote clients
vibex-server ┘          ▲                                              (desktop-remote / mobile / TUI)
                        └── NativeBackend / BackendFacade ──► in-process clients
```

### Hard dependency boundary

| Allowed | Forbidden |
| --- | --- |
| `vibex-core`, `vibex-backend` (traits only), `vibex-desktop-model`, `vibex-ui` (`default-features = false`), `vibex-terminal-ui`, `vibex-brands`, `ratatui`, `crossterm`, `rustix` (Unix only, descriptor plumbing) | `gpui`, `gpui-component`, `vibex-desktop-runtime`, `vibex-db`, `vibex-agent-acp`, `vibex-browser`, `vibex-content` |

The TUI library never starts a runtime and never decides which runtime to talk
to. Both are the composition root's job:

| Root | File |
| --- | --- |
| Standalone client | `apps/tui/src/seat.rs` |
| `vibex-server tui` | `apps/server/src/main.rs` |
| `vibex-desktop tui` | `apps/desktop/src/main.rs` |

## 2. Seats

Exactly one runtime may own a home (`DesktopHomeLock`, flock-exclusive), so a
client is in one of two seats:

| Seat | Reachable when | Consequences |
| --- | --- | --- |
| **Authority** | the home lock is free | the client owns the runtime; native steering, client-local recovery and self-update are available |
| **Remote** | another process owns the home, or an explicit link/code was given | the client is a network peer; steering degrades to interrupt + resend; recovery runs on the authority |

Seat selection is visible in the status bar. When the home is locked and the
runtime is not accepting local clients, the client must print the endpoints it
tried and the three ways out (turn on Settings → General → Vibex TUI, quit the
desktop app, or `vibex connect`) rather than a bare connection error.

### Local bootstrap trust model

The local-machine bootstrap mints a device credential for the runtime that owns
the home. Its trust anchor is **the filesystem**, not the loopback interface:

1. the runtime identity public key is read from
   `<home>/relay/desktop-identity.json`;
2. the certificate the runtime terminates TLS with is derived from that same
   identity, so a pinned route needs no operator-supplied link;
3. a pairing code is minted against the same database the running runtime uses
   (safe because the database runs in WAL mode with a busy timeout, and
   `vibex-server pairing-code` already does exactly this);
4. the claim pins the identity public key, so a different local process cannot
   impersonate the runtime;
5. the credential is written to `<home>/local-clients/tui-credential.json` with
   mode `0600` at creation.

A desktop serves same-machine clients on its pinned-certificate Gateway narrowed
to the loopback address, and that listener is **not** part of Remote Access: it
is on by default and switched from Settings → General → Vibex TUI. The Direct
listener is dialled only as a fallback for a desktop that predates the
local-client listener.

Plain HTTP is only acceptable as an explicit, loopback, bootstrap fallback.
Pinned TLS is preferred whenever the runtime advertises a certificate, and a
pinned route requires HTTPS on a numeric local address — a hostname cannot carry
a pin.

## 3. Threading and event model

Draft, request, editor, and transcript ownership follow the
[TUI Session State contract](../specs/surfaces/tui-session-state.md). A
navigation change does not transfer an in-flight operation to the new page.

One process, two execution domains:

```text
main thread                          tokio worker
  crossterm events                     RPCs through BackendFacade
  pure intent → effect reduction       BackendEventSubscription read loop
  dirty-frame scheduling               terminal frame pump
  mpsc try_recv drain            ◄──── results as AppMessage
```

Rules:

* the main thread never `.await`s;
* the first frame does not wait for I/O — the skeleton is painted first;
* a write does not trigger a full reload; incremental `apply_*` is used;
* a stale result is dropped, never applied (each request carries a generation);
* `BackendEvent::Lagged` forces an authoritative refetch — the client never
  advances a cursor across a gap and never auto-resends a prompt after a
  reconnect;
* **A settled turn reaches a remote client as a re-read, never an event.** The
  authority publishes a session's state change as a sidebar invalidation, so
  the reads that invalidation triggers are the only copy of the state a remote
  client gets. The root list therefore settles the open session's own copy
  (`reconcile_open_session`, under the recency rule a pushed update obeys), and
  a branch page settles the worker it names through
  `App::sync_open_session_from_tree`, because a worker is absent from the root
  list. Without both paths, a finished turn continues to draw as running
  (spinner, elapsed clock, `Steer` placeholder) until manually re-opened.
* **A message carries the session's own runtime selection.** A send's
  `desired_runtime` is authoritative, so filling it with the client's preferred
  catalogue entry moves the session onto another Agent as a side effect of
  typing into it. The worker reads the session's durable selection
  (`AgentBackend::runtime_selection`) and only falls back to the catalogue —
  filtered to the Agent the session already records — for a session that
  predates runtime-selection state. The same state rides in the session
  snapshot, so the client names the Agent and model a message will actually go
  to instead of guessing from `options.first()`.
* **A runtime switch is a compare-and-set, never a blind write.**
  `SetDesiredAgentSessionRuntimeRequest` carries the expected session and
  selection revisions; the durable state is read first and a stale expectation
  is refused. Sending zero revisions only succeeds on a session that has never
  moved.

### Console ownership invariants

See [Terminal ownership](README.md#terminal-ownership) for user-facing behavior.
Architectural invariants in `crates/vibex-tui/src/console.rs`:

* `stderr` diversion into the spill file (`VIBEX_TUI_LOG`, default
  `$TMPDIR/vibex-tui-<pid>.log`) is installed **before** `EnterAlternateScreen`,
  never after;
* it is released by the same `TerminalGuard` that restores the screen and by the
  panic hook, so panic output remains visible; non-empty spill paths are named
  on exit and empty spills print nothing;
* the PTY layer asserts that bytes written while the interface owns the screen
  never reach the terminal;
* `DISAMBIGUATE_ESCAPE_CODES` + `REPORT_ALTERNATE_KEYS` are pushed optimistically
  (never probed over the live input queue) and popped paired with the screen.

## 4. Layout & Frame-Region Invariants

See [Screen composition](README.md#screen-composition) and
[Visual language](README.md#visual-language) for the band stack and visual
design. Structural invariants enforced in code:

* **`layout::compute` is pure data.** `Chrome::shed` and `SHORT_TERMINAL_ROWS`
  shed optional bands and padding down to 1×1 without a minimum-size refusal;
  `run.rs` has no size branch.
* **Duplicate and off-page bands yield to zero height.** While the dock is open,
  `band_request` gives the plan and queue bands zero height. Session-only bands
  (plan, queue, turn status, dock) are gated on `page_owns_session` so neither
  the session list nor the composing page (`is_composing_page`) wears a
  background session's chrome. The shortcut band gets zero height on
  `is_session_page` pages.
* **The renderer owns the transcript wrap width.** `view::transcript_width`
  mirrors `layout::compute` and is asserted by tests at multiple sizes. The
  gutter is reserved from the transcript's right edge only when width ≥
  `MIN_TRANSCRIPT_FOR_GUTTER`.
* **Composer height is measured in wrapped rows, not newlines.** `render`
  computes the frame once for band width, measures `display_row_count(width)`
  via `wrap_source_text` (capped at `MAX_COMPOSER_DRAFT_ROWS`), and recomputes;
  scroll offset is published as `FrameRegions::composer_scroll` for pointer
  mapping.
* **List columns are measured in display cells (`unicode-width`), never
  characters.** Every structural glyph comes from `crate::glyphs` with a fixed
  width invariant across UTF-8 and ASCII fallbacks.
* **Per-frame hit regions (`FrameRegions::begin_frame`).** `FrameRegions`
  publishes only what the mouse needs for the current frame (`scrollback`,
  `ListRegion`, `RowActionRegion`, composer rows, `queue_rows`, `dock_rows`,
  turn rail ticks, `device_tabs`, shortcut hints, `KeyHintRegion`, banner,
  modal close control) and drops all of them at `begin_frame`. `run.rs` only
  hit-tests; clicks dispatch the same intent or `KeyEvent` (`Chord::from_hint`)
  as the keyboard, so the mouse cannot grow a divergent command set.
* **Band rows are published, not counted.** `FrameRegions::queue_rows` and
  `dock_rows` map each drawn line directly to its item so scrolling never
  desyncs hit testing.
* **Sub-surfaces reserve rows rather than overlay.** The sticky prompt header
  (`MAX_STICKY_ROWS` + gap) and transcript search bar subtract from the
  transcript rect before publishing `FrameRegions::scrollback`, so chrome is
  never hit-tested as content.
* **Single banner owner.** `BannerPriority` (`transient < tip < mode < warning`)
  gates `App::set_banner`; `refresh_banner` re-derives active conditions each
  loop so cleared conditions withdraw automatically.
* **Devices page contracts.** Tab strip (`FrameRegions::device_tabs`) separates
  Pair, Paired devices, and read-only Remote access (gated independently on
  `DevicePairingPublications`). Unavailable pairing rows are omitted rather than
  disabled; multi-route offers switch locally via `[`/`]`; open offers are
  polled and **cancelled on the runtime** whenever the panel closes or the user
  leaves the pairing half.

## 5. Rendering & Performance Invariants

The transcript is the performance-critical surface and obeys four rules:

1. a block caches its rendered lines **and** its height;
2. only dirty blocks are re-measured;
3. a streaming update rewrites exactly one block;
4. blocks outside the viewport are estimated, never rendered.

Measured contract: with no input and no events the loop produces **zero frames**
(`an_idle_interface_writes_nothing`). Folding happens *before* wrapping, so a
collapsed block never pays for lines it will not show.

* **Animation clock ownership.** `App::chrome_animating` and `App::is_animating`
  answer for every animated mark currently visible on the active page — running
  turns (`turn_reads_running`), waiting prompts, composing-page mark, running
  session-list rows (`sessions::session_state_turns_ring`, shared between row
  and clock), saving config records, device requests, and dock rows. Every
  predicate returns `false` when its surface is off-screen so idle pages stay at
  zero frames. Before suppressing quiet repaints on animation completion, paint
  the final resting mark or settled text (see
  [TUI Session State](../specs/surfaces/tui-session-state.md)).
* **Streaming Markdown frozen prefix.** `StreamingMarkdown` keeps a *frozen
  prefix* ending at top-level block boundaries (blank line after paragraph,
  heading, or closed fence — never inside lists, quotes, tables, indented lines,
  or unclosed fences) and re-renders only the unfrozen tail into a single
  buffer. One renderer lives per streaming block and is dropped on completion so
  streamed output equals a full reload at every chunk boundary. No live caret
  glyph is appended to streamed prose.
* **Push-time render, frame-time layout.** Streaming deltas advance the
  renderer on worker-message arrival and invalidate only that block's height and
  rows; deltas are drained in batches and repaints are capped at one per
  `FRAME_INTERVAL`.
* **Style-preserving wrap vs source-preserving wrap.** Transcript prose uses
  `wrap_text` matched character-by-character back onto styled spans (tables,
  diffs, and fenced code take a hard-wrap preformatted path with display-width
  column padding). Composer drafts use `wrap_source_text` so every visual row is
  a verbatim byte slice of the draft (ASCII controls render 1:1 as space, and
  `floor_boundary` guards UTF-8 boundaries) so caret, selection, and chip byte
  offsets never panic.
* **Shared timeline projection & density sync.** Tool-call updates for the same
  call ID are folded by the shared projection before reaching the transcript.
  Runs of ≥ `MIN_GROUP_RUN` (3) collapsed activities fold via
  `vibex_ui::timeline::ActivitySummary`; expanded, failed, approval-pending, and
  typed running operations break the run. Plan updates and approval resolutions
  are omitted from transcript blocks; `App::todo_progress` derives from the
  underlying plan timeline row, never from drawn transcript blocks. Every
  density and folding decision must stay in sync with `estimate_height`. See
  [Timeline Presentation](../specs/surfaces/timeline-presentation.md).
* **Settling stale streaming flags.** `transcript_rows` ensures only the last
  turn can read as live while session state (or an accepted send) is active.
  Because remote state changes arrive via sidebar/tree re-reads rather than
  timeline events, `sync_transcript_liveness` compares the transcript's built
  state every loop and rebuilds on transition alongside `sync_turn_clock`.
* **Reasoning live window.** Defaults follow desktop preferences (Latest at
  bottom, default expansion off, Window mode). Live windows clip to
  `STREAMING_WINDOW_LINES` (`vibex_ui::timeline::REASONING_WINDOW_LINES`, 6
  rows), bounded identically in `estimate_height`. Stale provider reasoning
  flags are settled through the shared conversation projection; only the
  trailing live thought windows. Animated rail phase changes invalidate rendered
  rows without re-measuring.
* **Pre-resolved palettes & literal classification.** `MarkdownPalette` and the
  syntax palette resolve once per theme (never per frame or delta).
  `classify_literal` partitions code spans (versions/counts, paths/globs, other)
  with test-asserted hue distinctness across every shipped theme. Colour
  degrades `truecolor → ansi256 → 16 → none` (`NO_COLOR` > `VIBEX_TUI_COLOR` >
  detection > truecolor).
* **Clamped scroll offset.** Keyboard and wheel scrolling share one clamped path
  measured against the drawn transcript band; tail-follow keeps the offset
  anchored to the bottom so the first upward scroll steps from the displayed
  bottom rather than jumping to an old offset.

## 6. Interaction, State & Sync Contracts

### Binding table & dispatch invariants

* One binding table per scope drives **dispatch, the key bar, and `?` help**
  simultaneously so they cannot drift. `label == None` marks a hidden alias.
  Overrides live in `~/.vibex/tui-keys.toml` (`Keymap::load`), refusing
  duplicate chords within a scope because dispatch takes the first match.
* Uppercase letters and unshifted+`Shift` protocol events fold on ingress so
  shift-only bindings cannot be shadowed. Newline binds both `Shift+Enter` and
  `Ctrl+J`; send stays `Enter`.
* Text-entry states (composer, list filter, transcript search bar, settings
  filter/editor) consume printable keys (excluding `Ctrl`/`Alt`) before the
  binding table; all transitions are reducer methods on `App`.
* Global chords unused by text fields (`Ctrl+P`, `Ctrl+Q`, `Ctrl+G`, `Esc`)
  remain reachable with the composer focused; completion navigation uses
  `Alt+↑`/`Alt+↓` (and arrows while open), never `Ctrl+P`.
* `Esc` walks back innermost sub-mode first (selection highlight → completion /
  search / settings chooser → `App::page_history`, capped at
  `PAGE_HISTORY_LIMIT`) and never cancels a running turn. `Ctrl+C` owns
  clear-draft / interrupt (transcript page only) / quit-confirm.
* Every popup renders through `crate::modal` with sizing presets (`palette`,
  `prompt`, `picker`, `large`, `document`, `card`) and `ModalSizing::compact`.
* **Containment-guarded arithmetic.** Mouse coordinates frequently fall outside
  bands; never evaluate subtractions inside eager `then_some` / `map_or`
  arguments — guard with `then(|| …)` / `rect_contains` / `saturating_sub`.

### Runtime switcher & page-target invariants

* `App::page_shows_session()` (session page with selected session) and
  `App::page_owns_session()` decide the target of `Ctrl+G`, run options, and
  session-scoped reads — never "is a session selected in the background?".
  `App::page_runtime_selection()` returns the open session's durable selection
  when shown, otherwise the composing page's choice (`new_session_runtime`) or
  `default_runtime_selection` (first available, else first published).
* Run options come from the shared `RuntimeCascadeProjection`, shown in a
  second view (`RuntimePickerView::Choices` ↔ `RuntimePickerView::Options` via
  `Tab`, held in `RuntimePickerState::working` and read through
  `App::picker_selection()`). Changing an option validates against the catalogue
  and sends immediately via `Effect::SwitchRuntime` (or stores in
  `new_session_runtime` on the composing page).
* Sending from the composing page requires a named runtime when the backend can
  publish a catalogue (`App::runtime_options_reading` tracks in-flight reads),
  projects `PendingSend { session_id: None }` immediately, clears prior session
  state (`enter_creating_session`), and hydrates via `App::open_session_effects`
  once the creation answer returns.

### Session list, viewport, ownership tree & auto-continue

* **Line-based manual viewport (not `ListState`).** Because session rows can
  vary in height (1-line, 2-line echo, or expanded detail card), the session
  list lays out all visible rows into lines and renders a manual `Paragraph`
  slice driven by `App::session_scroll` (`session_scroll_manual` distinguishes
  viewport paging/wheel from cursor movement via `set_selection`, snapping to a
  row's first line). The frame publishes per-row heights and top row index in
  `ListRegion` for `list_row_at` hit testing, and per-row hover/selected buttons
  in `RowActionRegion` (moving the cursor to the clicked row before dispatching
  `App::list_session_target()`). Ratatui's `ListState` is used only for
  modal/picker lists, not the session list.
* **Delegated session tree.** The root list omits delegated children; the list
  merges root sessions with `children::ChildSessions` (`Effect::LoadSessionTree`
  → `AgentBackend::session_tree`), falling back once via
  `ChildSessions::mark_unsupported`. Folded child branches persist locally in
  `tui-sidebar.json` (`SidebarArrangement::collapsed_child_ids`), never in the
  authority's arrangement. `DockSection::Children` and `Alt+Left`/`Alt+Right`
  walk the tree in both directions, gated on `App::ownership_key_applies` for
  advertised hints.
* **Auto-continue.** Reuses the desktop predicates
  (`agent_session_turn_requires_continuation`,
  `latest_timeline_turn_ended_normally`), 5-second countdown, per-turn dedup,
  and sidebar arrangement fields including `autoContinueDefaultEnabled`. Local
  suspensions stay local because the protocol only carries enable/disable.

### `SidebarBackend` revision & fingerprint

* `SidebarBackend` reads `RemoteSidebarOrganizationSnapshot` and walks rows with
  the shared `sidebar_root_items` / `sidebar_project_items_for_workspace` /
  `sort_sidebar_sessions` helpers. Mutations (`p`, heading fold, reorder) send
  `MutateSidebarOrganization` with the rendered revision; the authority must
  reply with the fingerprint of the saved tree (re-reading after save) so the
  next edit does not race.
* An empty arrangement (no folders, no order, no pins) is rejected as a tree
  source; the client falls back to client-owned `SidebarState` persisted in
  `~/.vibex/tui-sidebar.json` (path injected via `AppOptions` for test
  isolation). Authority and fallback arrangements are never mixed.

### Cross-window authority publication

The TUI and Desktop are two windows on one runtime; session lifecycle mutations
must converge across both:

* **Unread mark (`SetSessionsUnread { session_ids, unread }`).** Bidirectional
  value mutation carrying **no expected revision** (so concurrent tree edits
  never reject a read/unread mark) and returning `AlreadyApplied` when already
  set. Stored in `App::authority_unread_sessions` independently of arrangement
  adoption and ORed with optimistic `App::unread_sessions` (`session_is_unread`).
  Snapshots must reconcile the optimistic set **down as well as up**
  (`apply_sidebar_organization`): any ID dropped from the authority's previous
  set is cleared from both sets, while IDs the authority never held remain while
  their write is in flight.
* **Session deletion (`SessionsRemoved`).** Published only after DB commit via
  `subscribe_session_removals` → `DesktopEvent::SessionsRemoved` /
  `BackendEvent::SessionsRemoved`. Clients drop rows, open pages, and
  per-session state (`forget_removed_sessions`); in-process Desktop seats drive
  deletion through the same tombstone so racing reads cannot resurrect the row.
  Remote clients re-read on the companion sidebar invalidation.
* **Session archive teardown.** Archived rows remain in SQLite but leave the
  sidebar (`archived_at_ms IS NULL`). Because `SessionUpdated` delivers live
  snapshots outside the root list, in-process Desktop seats must tear down any
  snapshot failing `deleted_at_ms.is_none() && archived_at_ms.is_none()` through
  the same removal teardown before insertion or delegated parking; unarchiving
  restores it cleanly.
* **Session creation & `announce_created_session`.** Committed creations emit
  `DesktopEvent::SessionUpdated` + sidebar invalidation. In-process clients that
  cannot place a new session mark the root page stale and wake the ownership
  pass (`delegated_refresh_wake`). Delegated/agent-created children suppress
  initial announcement and call `announce_created_session` only after the
  ownership edge commits so no client misclassifies a child as a root. Tree
  pages never file parentless nodes among delegated rows — unknown roots trigger
  a root-list refresh instead. Lagged fan-out streams re-read the root list
  (`load_agent_overview`), and remote seats handle sidebar invalidations before
  lossy event mapping.

### Timeline recovery, paging & optimistic sends

* **Gap recovery (`App::refresh_timeline`).** Starts a generation-scoped session
  load from sequence zero when a gap is reported, suppressing duplicate
  in-flight loads. Applying the snapshot updates the projection in place without
  navigating, transferring drafts, or resending prompts. Worker-result draining
  uses a per-tick time budget so bursts cannot starve frame painting.
* **Optimistic send & per-session queue.** `PendingSend::row` (serial ID, never
  wall clock) projects the user's message and sets `turn_reads_running` until
  confirmed by matching timeline echo, refusal, or timeout. `sync_turn_clock`
  derives the clock from state. Queued messages carry their owning session ID
  (`queued_for_active` filters UI/actions to the open session) and drain when
  that session's turn ends even while viewing another session.
* **Bidirectional history paging (`FetchTimelineRequest`).** Carries either
  `after_sequence` or `before_sequence` (never both; `after` wins). `has_older`
  gates backward fetches; the controller enforces one in-flight ticket,
  validates every backward item is strictly older than the cursor (disabling
  paging permanently against older backends that ignore `before_sequence`), and
  trims prepends from the *newest* end at the item budget.
* **Block-ID viewport anchoring.** `sync_transcript` re-anchors only when a
  prepend occurred, locking onto the block ID previously on the first visible
  line so inserting older rows never shifts what the reader is viewing.

### Composer, clipboard, preferences & search invariants

* **Paste chips & attachments.** Pastes above `PASTE_CHIP_LINES` /
  `PASTE_CHIP_BYTES` and images (`[Image #N]`, capped at `IMAGE_CAP`, shared
  `Arc` bytes for undo) are atomic `Chip` spans in `ComposerBuffer` (selections
  widen to whole chips). Bracketed paste and clipboard reads funnel through
  `App::insert_pasted_text`. Outgoing attachments carry UTF-16
  `inline_text_offset` computed by `outgoing()`: absolute `file://` URI for
  local/authority files (including clipboard images materialized on disk so
  Desktop can render them) and `data:` URLs for remote seats. Both live rows and
  `PendingSend` reconstruct inline markers via `attachment::with_attachments`.
* **Clipboard I/O boundary.** Host clipboard reads run off the reducer via
  `Effect::ReadClipboard` (`spawn_blocking` with deadline and type negotiation);
  host writes use OSC 52 only (no clipboard crate dependency). Over SSH when the
  host clipboard is empty, the event loop drives `terminal_clipboard::Probe`
  (kitty OSC 5522: DECRQM capability check → media type list → payload read,
  preserving `Ctrl+C` and distinguishing `TerminalClipboard::Refused`).
* **Preferences & search.** `InterfacePreferences` (`~/.vibex/tui-interface.json`,
  path via `AppOptions`) has one writer (`apply_setting_value`), separate
  light/dark theme slots, forward-compatible optional fields, and precedence:
  CLI/root option > env (`VIBEX_THEME`, `VIBEX_TUI_ICONS`) > file > detection
  (saved language outranks `LANG`). Composer mode derives from text via
  `sync_composer_mode`. `crate::search` runs smart-case regex over rendered
  lines; mouse selection extracts from `Transcript::plain_lines` and copies via
  OSC 52.

## 7. Notifications (`crate::notify`)

`crate::notify` is the out-of-band layer for sessions not currently shown. It
paints nothing — every escape and child process leaves *after* the frame through
one exit in the run loop — across two channels:

| Channel | Carrier | Reaches |
| --- | --- | --- |
| Terminal escapes | `BEL`, `OSC 2` / `9` / `777` / `99` / `1337` | the reader's terminal, including across `ssh` |
| Desktop popup | `notify-send` (Linux/BSD) or `osascript` (macOS) | local host only, never a remote `ssh` seat |

Contracts:

* **Detection, never probing.** `TerminalProfile::detect_from` chooses the
  sequence from environment (`TERM_PROGRAM`, `TERM`, `KITTY_WINDOW_ID`,
  `WT_SESSION`, `VTE_VERSION`, …); unknown terminals fall back to `OSC 2`.
  Vibex's own terminal tab declares its capabilities honestly via
  `vibex_terminal_ui::child_environment` (`TERM=xterm-256color`,
  `COLORTERM=truecolor`, `VIBEX_TUI_IMAGE=off`, outer terminal IDs cleared).
* **Multiplexer hygiene.** Inside `tmux` / `screen`, default is `BEL`; explicit
  OSCs wrap in tmux passthrough so missing `allow-passthrough on` degrades
  silently instead of printing stray text.
* **Double-fenced popups & single-channel routing.** Popups require opt-in AND a
  local seat (no `SSH_CONNECTION` / `SSH_TTY` / `SSH_CLIENT`), reaped on a
  dedicated thread. `Notifier::popup_carries` routes each real event to one
  channel (terminal escape when focused, popup when unfocused if available;
  escape in both states when no popup can fire). Focus comes from DECSET 1004,
  defaulting to focused when unsupported.
* **Desktop peer deference.** When attached to `RemoteServerKind::Desktop`
  (`App::set_runtime_kind`), `NotifyPreferences::light_when_desktop` (default
  on) pins terminal notices to title-only and yields popups to the desktop
  without ever turning `Off` louder.
* **Acceptance, dedup & privacy.** `accept` requires master switch on, a live
  channel, event kind enabled, and the session not currently open in a focused
  terminal. Dedup keys on `(session, source_event_id)` in a bounded ledger
  consumed at `accept`. `NotificationMessage` carries no Agent prose — only
  localized kind + Agent name (plus session title if `includeSessionTitle` is
  set), sanitized against control characters (`SystemDelivery::OsaScript` joins
  lines with AppleScript `linefeed`).
* **Single settings writer & test delivery.** `NotifyPreferences`
  (`~/.vibex/tui-notify.json`, path via `AppOptions::notify_path`) shares
  `apply_setting_value` with the Settings UI; unknown transport IDs fall back to
  detection. The Test button bypasses focus suppression (not master switch) and
  fires every live channel with toast feedback.

## 8. Security

| Rule | Requirement |
| --- | --- |
| R1 | No API key, token, private key or stored provider secret is ever written to TUI configuration, logs, diagnostics or scrollback exports. A one-time pairing code is shown once, on the pairing panel that minted it, and never persisted. Leaving that panel — or the pairing half of the page — cancels the offer on the runtime. A status read answers with the offer's summary and never with the code. |
| R2 | Stored credentials are never rendered back. The credential form is masked, explains that the value replaces the stored one, and clears the value after submission. |
| R3 | Destructive actions carry an audit row on the authority; the client only references ids. |
| R4 | Every mutation carries an `idempotency_key`; a conflict is surfaced as "already executed with different content", never swallowed. |
| R5 | Screen contents and terminal bytes are as sensitive as a prompt: never logged at `info`. |
| R6 | Permission levels (`ReadOnly` / `ApproveOnly` / `FullControl`) only *hide*; authorisation is the server's `remote_permission_denied`. The current level is always visible. |
| R7 | The client never opens the runtime database, except for the documented local bootstrap path. |
| R8 | Non-loopback transport is HTTPS/WSS. Pinned TLS is preferred; plain HTTP only on loopback with an explicit opt-in. |

## 9. Verification

See [Vibex TUI § Testing](README.md#testing) for the five test layers (Reducer,
Render, Tiny terminal, Contract, PTY) and exact `cargo test` commands. The PTY
idle assertion (`an_idle_interface_writes_nothing`) is load-bearing: after
startup notices and the initial landing-mark greeting settle, an idle client
with no events must write zero bytes to the terminal.
