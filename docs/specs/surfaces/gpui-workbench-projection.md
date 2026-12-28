# GPUI Agent Workbench Projection & Session Fencing

## 1. Scope / Trigger

- Trigger: the native GPUI desktop renders Agent project/session navigation,
  timeline rows, runtime controls, permissions, and Composer submission through
  the shared desktop runtime.
- This is a cross-layer contract: `desktop-model` owns deterministic projection,
  `desktop-runtime` exposes typed services, and the GPUI entity owns only
  view-lifetime tasks, focus, scrolling, and overlay state.

## 2. Signatures

```rust
project_sidebar_rows(sessions, SidebarState, query) -> Vec<AgentSidebarRow>
SidebarState::move_row_relative(moving_id, target_id, after) -> bool
timeline_rows(items) -> Vec<TimelineRow>
timeline_conversation_turns(items, session_state, pending_turn_active)
  -> Vec<TimelineConversationTurn>
TimelineModel::replace_authoritative(session_id, items)
TimelineModel::apply_live(TimelineLiveEvent) -> changed
TimelineModel::mark_lagged()

// apps/desktop/src/markdown.rs — re-exported from gpui_base::text (gpui_kit)
pub use gpui_base::text::{RangeHighlight, RenderedText, TextView, TextViewState};
pub(crate) fn update_timeline_text(
    state: &mut TextViewState,
    previous: &str,
    source: &str,
    streaming: bool,
    cx: &mut gpui::Context<TextViewState>,
);

// apps/desktop/src/app/types_and_constants.rs — bounded session-view presentation cache
const AGENT_SESSION_VIEW_CACHE_LIMIT: usize = 20;
const AGENT_SESSION_VIEW_CACHE_MIN_VIEWS: usize = 3;
const AGENT_SESSION_VIEW_CACHE_BYTES: usize = 128 * 1024 * 1024;
struct SessionViewBudget { limit: usize, max_bytes: usize }
fn insert_bounded_session_view_with_pins<T>(
    cache: &mut BTreeMap<String, T>,
    lru: &mut VecDeque<String>,
    key: String,
    entry: T,
    budget: SessionViewBudget,
    weight: impl Fn(&T) -> usize,
    pinned: &BTreeSet<String>,
);

DesktopPollingPolicy {
    timeline_fallback_ms: 300,
    runtime_events_ms: 2000,
    attach_heartbeat_ms: 30000,
}

MessageSubmissionCoordinator::submit(SendAgentMessageRequest)
AgentManager::get_session(session_id) -> AgentSession

// Composer submission completion order:
//   submit result -> authoritative AgentSession snapshot
//                 -> clear local pending -> recovery policy

RuntimeCascadeProjection::from_catalog(catalog, desired)
  -> RuntimeCascadeProjection

ComposerUiState {
    runtime_selections_by_agent: BTreeMap<AgentId, SessionRuntimeSelection>,
    runtime_selections_by_model: Vec<SessionRuntimeSelection>, // max 256, identity = Agent/AuthSource/Model
}

ComposerGeometry { input_bounds, runtime_trigger_bounds }
RuntimeMenuPlacement { anchor, height, trigger_offset }
```

## 3. Contracts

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
- Desktop Markdown renders through `gpui_kit`'s `TextView` / `TextViewState`
  (`apps/desktop/src/markdown.rs`). The component text view owns background
  parsing, incremental `push_str` updates, layout, selection, code highlighting,
  tables, and images. Long Agent/Thought bodies must continue to fit inside the
  timeline's one vertical scroll surface (no inner height cap or nested vertical
  scrollbar); do not add a second Markdown renderer or a parallel block-height
  cache in the app.
- Copying a complete streaming Markdown source into a retained `TextViewState`
  is throttled per row (time and byte thresholds) while deltas arrive; a final
  or non-streaming row refreshes immediately. The expanded live reasoning body
  has no `TimelineRow` and must share the same throttled snapshot window, keyed
  on its own stable identity, so an animated repaint or a fast delta stream
  cannot hand the whole growing thought to `TextViewState` on every frame.
  Markdown surface and tool-card projection caches are bounded by both an entry
  limit and a resident-byte budget, and a single oversized active value may
  remain as the sole cached entry without allowing older entries to grow
  unbounded.
- Collapsed reasoning previews and tooltips are derived once per stable row
  revision and reused across animated repaints. The expanded reasoning path
  delegates parsing to the keyed retained `TextViewState`; it must not parse the
  same source synchronously before deciding which disclosure state to show.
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
- Opened sessions use a bounded LRU presentation cache enforced by
  `insert_bounded_session_view_with_pins` with `SessionViewBudget`
  (`AGENT_SESSION_VIEW_CACHE_LIMIT = 20`, `AGENT_SESSION_VIEW_CACHE_BYTES = 128 * 1024 * 1024`,
  `AGENT_SESSION_VIEW_CACHE_MIN_VIEWS = 3`). Pinned views (the selected session
  and any session visible in a group workspace) are never evicted. Before a
  switch, snapshot the current `TimelineModel`, runtime selection, follow/scroll
  state, and disclosure state; restore a cached target synchronously with no
  loading blank, then replace it from the complete authoritative prefix in the
  background. A cache is display optimization only and never advances authority
  or bypasses generation fencing.
- The session presentation cache enforces its total resident-byte budget via
  precomputed weights from timeline/presentation strings and containers, so
  eviction does not serialize or rescan inactive conversations; an individual
  session over `AGENT_SESSION_VIEW_CACHE_BYTES` is rendered from storage and is
  not retained in the cache.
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
  scroll handle the list tracks plus the row-height table — the same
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

## 4. Validation & Error Matrix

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
- One inactive session exceeds `AGENT_SESSION_VIEW_CACHE_BYTES` -> do not cache
  it; reload its authoritative prefix when selected again.
- Owner materialization or a runtime catalog probe remains pending -> render the
  authoritative timeline as soon as its fetch completes; runtime-dependent
  Composer controls may remain unavailable until their projection arrives.
- A non-empty User message projects into a zero/invisible-width bubble -> reject
  the layout; keep the single right-aligned wrapper and intrinsic bubble width.
- A long Agent Markdown `TextView` introduces an inner height cap or a second
  vertical scroll surface -> reject the layout. Keep the full rendered extent
  inside the timeline's one scroll surface and drive incremental updates through
  `TextViewState` (`update_timeline_text`).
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

## 5. Good/Base/Bad Cases

- Good: 1,800 adjacent deltas with missing or per-chunk correlation ids project
  to one stable streaming row, then reconcile with a differently correlated
  final message without duplication.
- Good: switching A -> B -> A restores A's User/Agent Turns and runtime selection
  synchronously while an authoritative prefix refresh runs behind the cached view.
- Base: a two-character User message remains a readable right-aligned bubble,
  including when the idle turn has only streamed deltas and no final message.
- Good: a long Agent Markdown response renders through a retained `TextView` /
  `TextViewState` inside the timeline's one scroll surface and appends deltas
  incrementally via `push_str` without dropping selection or opening an inner
  scrollbar.
- Base: a short response renders through the same `TextView` / `TextViewState`,
  preserving cross-block text selection and resource behavior.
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

## 6. Tests Required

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
  surface: the `TextView` fits its content and never opens an inner scrollbar,
  and the timeline keeps proving that a long answer does not gain a second
  scroll container.
- GPUI unit tests cover `insert_bounded_session_view_with_pins` LRU
  recency/eviction, `SessionViewBudget` limits (`AGENT_SESSION_VIEW_CACHE_LIMIT`,
  `AGENT_SESSION_VIEW_CACHE_BYTES`, `AGENT_SESSION_VIEW_CACHE_MIN_VIEWS`),
  pinned-view protection, and complete-prefix pagination; a cached session
  switch must not clear its Timeline or enter a loading state.
- GPUI unit/source-contract tests cover the session-cache byte budget, bounded
  runtime event channel, search-index release, and real Files/Git/Terminal
  visibility gates.
- Streaming tests assert historical Turns remain `Rc`-shared for append-only
  updates, sequence gaps reject the fast path, incremental height metrics equal
  full estimation, and a throttled Markdown snapshot keeps its source and
  revision paired while replacement/final snapshots refresh immediately.
  Desktop coverage also proves that an unchanged source is never re-handed to a
  retained `TextViewState`, so a repaint of an expanded turn does not re-parse it.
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
  it. Session-row context-menu tests assert the captured row id and checked
  state drive the same session-scoped toggle as the Composer. Session mutation
  completion tests cover rename, single/optimistic batch delete, terminal
  create/teardown, shell switch, permission and elicitation resolution, session
  interrupt, and session fork — including navigation changing the generation
  before the backend result and a fork that already announced its session; each
  completion must release the global short action lock without applying stale
  active-view state.
- `desktop-model` navigation tests assert before/after insertion plus missing-id
  and already-adjacent no-op behavior.
- Run targeted GPUI/model tests, `cargo check --workspace --all-targets --locked`,
  `cargo test --workspace --locked`, and `git diff --check` before commit.

## 7. Wrong vs Correct

### Wrong

```rust
let result = switch_runtime(old_session).await?;
self.runtime_selection = Some(result);
self.composer.clear();
```

### Correct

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

### Wrong

```text
delta correlation A -> row A
delta correlation B -> row B
switch session -> clear Timeline -> show Loading session
attach Owner -> wait for provider restore -> fetch persisted timeline
```

### Correct

```text
adjacent compatible deltas -> one stable row -> adjacent final replaces body
switch opened session -> restore bounded cache -> refresh authoritative prefix
fetch persisted timeline -> end loading; attach Viewer in the background
```

### Wrong

```text
long Agent message -> replace full TextViewState source on every delta (drops selection & incremental parse)
long Agent message -> max-height container -> nested vertical scrollbar
```

### Correct

```text
long Agent message -> retained TextView / TextViewState inside the timeline's one scroll surface
streaming delta -> update_timeline_text uses push_str when prefix matches; set_text only on edits/corrections
```

### Wrong

```rust
let label = effort.description.clone().unwrap_or(effort.value.clone());
let mut choices = vec![default_choice];
choices.extend(BTreeMap::from_iter(efforts)); // alphabetic, not depth order
```

### Correct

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

### Wrong

```rust
let mut modes = vec![RuntimeCascadeChoice::default_choice()];
let bounds = input.range_to_bounds(&attachment_range)?;
render_root_overlay(bounds); // may pin a scrolled-out marker to the first row
```

### Correct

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
