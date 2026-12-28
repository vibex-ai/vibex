# Session Timeline Scrolling

## 1. Scope / Trigger

Read this before changing the desktop transcript's scroll container,
`sync_timeline_list_rows`, `scroll_timeline_to_latest`, scroll-anchor capture,
follow behavior, bottom control, scrollbar overlay, disclosure layout on the
bottom edge, or sidebar virtualization.

## 2. Current Ownership

The desktop main transcript (`SessionView::timeline_scroll`) is a
`gpui::ListState` driving `gpui::list` inside a per-session
`TimelineSurfaceView`, paired with `ScrollbarOverlay`
(`apps/desktop/src/gpui_ext/mod.rs`) and the per-turn `timeline_row_sizes`
table.

`gpui::list` carries `gpui-fast`'s full list-layer path (`begin_list` /
`paint_row` / `end_list`), while `ScrollbarOverlay` paints the scrollbar in its
own view so the scrollbar fade's `Window::request_animation_frame` does not
attribute `owner_animating` to `TimelineSurfaceView`. Measured on the real
transcript surface, this composites **11 of 12 scrolled frames** without
forking or patching `gpui-component` (required by
[Rust Dependency Sources](../runtime/rust-dependencies.md)).

### Why the main transcript uses `gpui::list` directly instead of `MessageScroller`

`MessageScroller` wraps `gpui::ListState` but does not expose the low-level
scroll controls the transcript needs:

| Capability | `ListState` API used by the main transcript |
| --- | --- |
| Exact intra-turn restore | `ListState::scroll_to(ListOffset)` + `ListState::logical_scroll_top()` |
| Search & permission reveal inside tall turns | `ListState::scroll_by` + `ListState::viewport_bounds` |
| Unified scrollbar / follow coordinates | `ListState::scroll_px_offset_for_scrollbar` / `max_offset_for_scrollbar` via view-level accessors |
| Unmeasured row height hints | `ListState::reset_with_uniform_height` and `ListState::with_uniform_item_height` |
| Split-pane isolation | One `ListState` per `SessionView`, mounted in one `TimelineSurfaceView` per session |

Five non-obvious `gpui::list` constraints that the desktop transcript enforces:

| Constraint | Required desktop behavior |
| --- | --- |
| `gpui::list` row builder receives only an index | Reach the workbench through a `WeakEntity` and `Entity::update`. |
| Row renderer runs inside the list's layout borrow | Nothing inside a row may read `ListState`. Resolve scroll-derived flags (e.g. whether rows hang from the bottom edge) before building the element and cache them on `SessionView`. |
| Unmeasured rows contribute `0px` without a hint | Seed hints via `reset_with_uniform_height` (or `with_uniform_item_height` after `splice`) from the table's mean height; without hints the scrollbar reads a collapsed document. |
| `scroll_px_offset_for_scrollbar` includes list padding while `max_offset_for_scrollbar` does not | Always read both through `timeline_scroll_offset` / `timeline_max_scroll_offset` so comparisons share one coordinate system. |
| `scroll_to_end` anchors past the last row | Only anchor at the end when content overflows (`scroll_timeline_to_latest`); a transcript that fits drops the end anchor. |

### Where `MessageScroller` and `gpui::list` belong elsewhere

- **Child Agent rail**: read-only, no per-turn anchor table, no intra-turn
  search reveal. It uses `MessageScroller` with one `MessageScrollerState` per
  child session (`VibexWorkbench::child_agent_timeline_scrollers`), opening each
  tab at the top and remembering its place.
- **Dynamic-height settings/editor lists** (e.g. Providers → Models tab): never
  use a fixed-size virtual list whose heights are guessed up front. Use GPUI's
  measured `gpui::list` with a view-owned `ListState` inside a definite-height
  container and re-measure when panels open or close.

## 3. One Transcript Surface Per Session

`TimelineSurfaceView` mounts `gpui::list` and renders during the paint pass,
after the pane loop has returned borrowed views. A shared surface would paint
whichever session happens to be focused over another pane's `ListState`.

- Create one `TimelineSurfaceView` per session (`timeline_surface_views`, keyed
  by session id) and borrow that session during render via
  `with_session_view_for_render`, matching `ComposerView`.
- Drop the surface with its session view and clear it with the panes it is
  mounted beside.
- `notify_timeline_surfaces` notifies each surface by name: a pane view only
  mounts its surface and does not forward notifications to it.

## 4. Row Synchronization, Splicing, Seeding & Width Changes

`sync_timeline_list_rows` (`apps/desktop/src/app/delegation_and_stall.rs`) reconciles `ListState`
against `timeline_list_synced_turn_ids` and `timeline_row_sizes`. Every row
mutation must preserve the reader's position and avoid resetting measured rows
unnecessarily:

| Mutation / Condition | Exact rule | Why |
| --- | --- | --- |
| **Pure append** (`turn_ids[..count] == previous[..]`, `rows > count`) | `timeline_scroll.splice(count..count, added)` followed by `with_uniform_item_height(hint)` computed from `&timeline_row_sizes[count..]`. | Preserves every already-measured row above the reader and leaves the anchor untouched. `with_uniform_item_height` fills only `size_hint: None` entries, so existing rows keep their exact heights while appended rows gain real extent. |
| **Pure prepend** (`turn_ids[rows - count..] == previous[..]`, `rows > count`) | `timeline_scroll.splice(0..0, added)` followed by `with_uniform_item_height(hint)` computed from `&timeline_row_sizes[..added]`. | Inserts older rows and shifts every anchor by `added`, keeping every existing measurement intact. Crucially, `splice` inserts `size_hint: None` (`0px` in the `SumTree`): without `with_uniform_item_height`, zero overdraw causes `SumTree::find(Height(0), Bias::Right)` to skip past the `0px` rows back to `item_ix = added`, permanently trapping upward wheel scroll at the old top boundary. |
| **Mid-window replacement / reset / width-settled re-seed** | Capture `held_anchor = (!following_bottom).then(|| logical_scroll_top())`, call `reset_with_uniform_height(rows, mean_hint.max(1px))`, then restore `scroll_to(anchor)` or `scroll_to_end()`. If `rows <= TIMELINE_MEASURE_ALL_MAX_ROWS`, call `measure_all()`. | Uses the **mean** height (so `count * hint == table total`, unlike the median). Measuring small windows in one pass avoids first-pass anchor renormalization jumps when scrolling up. |
| **Width changing (including initial layout or pane-width animation)** | `gpui::list` wipes every item to `Unmeasured { size_hint: None }` whenever width or padding changes. Do not record `timeline_list_hint_width` on a width-changing frame; wait until width settles, then seed once. | Prevents re-seeding on every frame of a session-opening or docked-panel width animation (`seeds` climbing while `width` walks). |
| **Pending scroll vs pending anchor order** | Run `apply_pending_timeline_scroll` (bottom follow) **before** `sync_timeline_list_rows`, and `apply_pending_timeline_anchor` **after** it. | Bottom follow must win over a stale anchor, while an anchor restore must land on the row table installed by the sync rather than being wiped by a reset. |

## 5. Anchors, Live Edge & Streaming Stability

### Row anchor is the reader's identity

- `capture_timeline_scroll_anchor` reads `ListState::logical_scroll_top()`
  (row index + offset inside that row) on every render frame while the reader
  is not following the bottom.
- `apply_timeline_scroll_anchor` restores via `scroll_to(ListOffset)`, never
  through a pixel offset (`set_offset_from_scrollbar`), which injects list
  padding bias.
- Test fixtures that park the reader must park the list by `(row, offset)`, not
  by a pixel offset derived from `timeline_row_sizes`.

### End anchor and live-edge representations

- `scroll_to_end()` anchors *past* the last row (`offset` reports a full
  viewport past the travelable max). Capture it as the bottom of the last row
  and exclude it from clamp guards.
- The end anchor paints by walking back from the last row, while a row anchor
  includes list padding (~30px difference). Keep the list in tail mode at the
  live edge, leave tail mode when the reader scrolls away, and pause tail mode
  while composer height changes so a taller composer lifts the composer rather
  than bouncing the conversation.
- Residual, accepted behavior: the ~30px padding band appears once when
  crossing into or out of the live edge, and `TLSCROLL` traces may report
  `unexplained` for wheel events the list ignores at the document boundary.

### Streaming row growth & smooth streaming motion (`timeline_motion.rs`)

- A streaming last row holds its height until its turn finishes (when scrolled
  up; see §6 for the live-edge disclosure interaction) so a shorter Markdown
  reparse does not pull content below it upward mid-read. All other rows accept
  measurements immediately.
- **Damped bottom-follow & smooth jump (`TimelineSmoothScroll`)**:
  - When the trailing turn grows while `following_bottom == true` (and
    `!reduced_motion`, `!pauses_while_inactive`, `live_label_frame_gate.animating()`,
    no disclosure is animating/settling, and content overflows),
    `apply_pending_timeline_row_heights` pauses `FollowMode::Tail` before
    applying the new height and arms `TimelineSmoothScroll::LiveChase`
    (`τ = 65 ms`, with a lag clamp at `1.1×` viewport height).
  - Explicit return-to-bottom clicks (`request_timeline_smooth_jump_to_latest`)
    and sent-message focus (`focus_timeline_on_sent_message`) arm
    `JumpToBottom` (`τ = 58 ms`, pre-positioning within `1.1×` viewport when
    jumping from beyond `1.4×` viewport). Cold session opens and cached session
    restores still snap directly to the end.
  - Frames advance via `window.on_next_frame` (scheduled by
    `TimelineSurfaceView::render`, outside the list's paint pass) calling
    `ListState::scroll_by` and notifying only `TimelineSurfaceView`. This keeps
    `owner_animating == false` so `gpui-fast`'s list scroll layer stays
    composited and settled `.cached()` `TimelineTurnView`s are not rebuilt.
    Once `timeline_distance_to_bottom() <= 0.75 px`, the chase lands cleanly
    into `FollowMode::Tail` and stops scheduling frames (0 idle frames).
  - Any user scroll (`handle_timeline_scroll_wheel`, scrollbar drag), explicit
    turn/reveal jump, body-fold toggle, viewport height change, or disclosure
    animation cancels `TimelineSmoothScroll` immediately with zero resistance.
- **Bottom fade veil (`render_timeline_bottom_fade_veil`)**:
  - A static 24 px (`3 × 8 px`) non-interactive gradient veil sits at the
    bottom edge of project-session timelines, inside the `py_4 + pb_5` (36 px)
    bottom breathing room. It performs zero scroll-offset reads (preserving
    `splice_cached`) and dissolves lines gliding upward above the composer.
- **Strictly monotonic adaptive streaming reveal pacer (`StreamingRevealPacer`)**:
  - For the active streaming prose row on the main timeline,
    `StreamingRevealPacer` drains uneven SSE/ACP chunk bursts on a 30 Hz
    (`33 ms`) cadence aligned with `RUNTIME_UI_STREAMING_COALESCE_DELAY`, using
    backlog-proportional catch-up with UTF-8, ASCII-word, and same-line
    inline-Markdown delimiter lookahead. Existing rows longer than 96 bytes seed
    immediately (no replay on session switch), and a per-row monotonic
    high-water mark (`high_water_bytes`, preserved across temporary frame-gate
    or focus pauses and updated by fallback renders) guarantees already-shown
    text can never shrink or replay.
  - `markdown::timeline_text_motion` keeps `gpui-base`'s `StreamFadeTracker`
    disabled (`Duration::ZERO`) on timeline Markdown surfaces so closing inline
    delimiters (`**`, `` ` ``, `[...]`), CJK emphasis rewrites, inline-token
    annotations, or block restructures never reset already-rendered text to
    `fade_out = 1.0` (invisible) and re-fade it back in.
- **One-shot live process row entrances (`LiveRowEntranceTracker`)**:
  - Newly arriving non-prose process units (tool, command, reasoning, file
    operation, web search, collaboration — excluding `AgentMessage` prose rows)
    in a live turn play a single `150 ms` `EASE_OUT_EXPO` opacity + `4 px`
    relative `top` rise (zero sibling layout shift), keyed on the first
    underlying `TimelineRow::id` so merging into an activity group never
    replays. Session loads, switches, authoritative replaces, and bulk arrivals
    (> 4 unseen rows in one frame) seed silently, and `seen_ids` is never wiped
    mid-session.

### Reopen under load

Opening a cached session paints the borrowed view synchronously, then reloads
from the authority:

- If a prepared window opens below the reader's anchor (matched by inclusive
  sequence range in `prepared_window_loses_reader_anchor`, not turn id), refuse
  it once (`TimelineInstall::AnchorLost`) and re-read contiguously covering the
  anchor (`reread_timeline_covering_reader_anchor`). Mark the recovery read
  `anchor_recovery_spent` so its reply installs unconditionally (at most one
  extra read, never a loop).
- `refresh_borrowed_view_geometry` preserves measured turn heights as seeds
  across stale row-table stamps and width retargeting
  (`retarget_timeline_layout_width`) instead of wiping them to character-count
  estimates.

## 6. Disclosures on the Bottom Edge

Because virtual row boxes reflect the prior frame's measurement while a
travelling disclosure updates each frame, bottom-anchored views turn height
differences into visible movement below the toggle unless fenced:

| Rule | Why |
| --- | --- |
| Keep the turn's measured extent on disclosure click (`prepare_timeline_disclosure`, `remeasure_timeline_turn`) and detail-read landing. | Dropping to an estimate for one frame moves the entire bottom-anchored timeline. |
| Opening a row of a finished turn leaves follow and holds the screen (`hold_timeline_for_disclosure`, `timeline_disclosure_holds_screen`). | The row opens downward below the pointer instead of lifting itself out from under the click. |
| A disclosure with `timeline_disclosure_holds_screen` never resumes follow on its landing frame (`resume_timeline_follow_after_disclosure`). | The pre-growth bottom is within 2px of the viewport bottom; resuming on landing would undo the hold one frame after the spring stops. Closing rows do not hold and still resume at the bottom edge. |
| Running turns stay on the live edge, and closing rows at the bottom edge stay anchored to it. | The reader is tracking incoming output, and closing must pull the viewport down cleanly. |
| Rows hang from the bottom of their boxes only while a disclosure moves on the bottom edge plus `AGENT_TIMELINE_DISCLOSURE_SETTLE_FRAMES` (`timeline_rows_hang_from_bottom`), never while holding the screen and never for plain streaming. | Moves the single-frame delta to the top of the turn without bouncing streaming reparses. |
| Windowed runs and group bodies place rows via `timeline_window_origins`, measuring every row before placing any. | Prevents internal reserved-height lag from moving rows under a disclosure; rows without a measured neighbor start from the table to keep pinned reveals anchored. |
| `record_timeline_turn_height` holds a streaming turn's larger extent only while `!following_bottom`. | At the live edge the held band sits on screen and releasing it during a disclosure causes a visible jump; scrolled up it sits below the fold where it absorbs transient reparses. |
| Measure the settle window with `cx.background_executor().now()`, not `Instant::now()`. | Keeps frame-clock probes deterministic regardless of wall-clock test duration. |
| The child Agent rail never participates in parent follow release or settle windows. | Its rows belong to a separate timeline and scroller. |

## 7. Sidebar Virtualization (`SidebarSessionRun`)

The sidebar's session lists use hand-rolled `SidebarSessionRun` virtual lists
inside one outer `sidebar_scroll`. Each run reserves `flow_height()` and builds
only visible rows plus overscan (`SIDEBAR_SESSION_RUN_OVERSCAN_PX = 240.0`),
yielding ~1 view built per scrolled frame (30 layout calls, 2.3–4.9 ms prepaint
at 200 sessions; `render_sidebar_session` costs ~39 µs/row in element
construction vs ~79 ns in state lookups).

### Layer compositing status and remaining blocker

- `pinned_scrollbar` paints its scrollbar through `ScrollbarOverlay` in its own
  view, removing the `owner_animating` blocker. The sidebar column now
  composites 8 of 16 scrolled frames before layer demotion.
- The panel behind `#sidebar-session-list` (`#agent-sidebar`) is already opaque,
  so container background opacity is not a blocker.
- **Remaining blocker (`deps_unchanged=false`)**: the row builder reaches
  `VibexWorkbench` via `Entity::update`, which bumps the workbench's write
  generation on every scrolled frame and demotes the scroll layer. That `&mut
  self` requirement comes from `render_agent_sidebar(&mut self)` rebuilding
  `sidebar_selection_index` and `sidebar_workspace_groups(&mut self)` calling
  `reconcile_legacy_sidebar_folder_worktree_owners` / `queue_ui_state`.
- Converting the sidebar render chain to `&self` requires moving the two
  presentation caches (`sidebar_selection_index`, `sidebar_projection_cache`)
  behind interior mutability and hoisting the `queue_ui_state` reconciliation
  out of render into pre-render state updates.
- Until that `&self` refactor lands (or the sidebar flattens into a single
  `MessageScroller` owning every project/workspace/folder/group/session row
  while keeping the 94 `sidebar` unit tests green), `SidebarSessionRun` with
  `SIDEBAR_SESSION_RUN_OVERSCAN_PX = 240.0` remains the right design.

## 8. Diagnostics & Tests Required

Enable `VIBEX_TIMELINE_TRACE` to inspect `TLSCROLL` frames (`seeds`, `width`,
`top`, `unexplained`) when diagnosing scroll jumps.

Run:

- `cargo test -p vibex-desktop --locked timeline` — anchor restore, wheel-idle
  follow, tall-turn reveal, split-pane isolation.
- `cargo test -p vibex-desktop --locked timeline_tests` — step the frame clock
  with `advance_clock` and assert per-frame bounds (single-frame spring bounces
  are invisible on settled frames).
- `cargo test -p vibex-desktop --locked child_agent_rail` — child Agent rail
  virtualization and Markdown surface isolation.
- `cargo test -p vibex-desktop --lib --locked sidebar` — sidebar virtualization
  and projection contracts.

Key regression tests in `apps/desktop/src/timeline_tests.rs`:

| Test | Invariant |
| --- | --- |
| `a_fresh_transcript_scrolls_up_by_what_the_wheel_asked` | First scroll up moves by the exact wheel delta and the row travels with it. |
| `scrolling_a_long_transcript_moves_by_the_requested_distance` | Full table extent after width settle; twenty 100px steps move exactly 100px each. |
| `a_reseeded_transcript_is_as_tall_as_its_rows` | A re-seeded list document matches its row-size table. |
| `a_turn_arriving_while_scrolled_up_keeps_the_readers_place` | Pure append splice leaves a scrolled-up reader's offset pixel-exact. |
| `an_older_page_above_the_reader_keeps_their_place` | Pure prepend splice + `with_uniform_item_height` keeps row/offset and allows upward scrolling. |
| `spliced_older_page_heights_prevent_prefetch_cascade` | Spliced older rows carry real hints instead of triggering a prefetch loop. |
| `a_streaming_turn_does_not_rock_the_live_edge` | Streaming growth only advances the live edge toward the end. |
| `a_streaming_turn_below_does_not_move_a_reader_who_scrolled_up` | Streaming below the fold never moves a scrolled-up reader. |
| `a_window_that_drops_the_readers_turn_is_refused_once_then_installed_covering` | Refuses a short window once (`AnchorLost`), then installs the covering recovery read. |
| `a_parked_revision_bump_restores_measured_geometry` | Stale row-table stamp keeps measured extents on restore. |
| `a_pane_gets_its_own_transcript_surface` | Two sessions never share one `TimelineSurfaceView`. |
| `a_row_opened_at_the_live_edge_leaves_the_screen_where_it_was` | Opening a finished turn's disclosure holds the screen through the landing frame. |
| `a_row_closing_on_the_bottom_edge_keeps_that_edge_still` | Closing a disclosure at the bottom edge stays anchored without flashing blank space. |
| `a_row_opened_in_a_running_turn_stays_on_the_live_edge` | Opening a disclosure in a running turn keeps live-edge follow. |
| `a_detail_landing_keeps_the_extent_the_turn_was_drawn_at` | Async detail landing preserves measured turn extent. |
| `a_windowed_run_keeps_the_rows_under_a_disclosure_still_on_the_live_edge` | Windowed process run holds rows beneath a live-edge disclosure still. |
| `a_windowed_run_keeps_the_rows_under_a_closing_row_still_on_the_bottom_edge` | Windowed process run holds rows beneath a closing row still on the bottom edge. |
| `a_row_that_lands_in_one_frame_keeps_the_rows_under_it_still` | Instant-landing disclosure preserves rows beneath it. |
| `a_row_that_opens_in_one_frame_leaves_the_follow_until_it_closes` | Instant-opening disclosure leaves follow until closed. |
| `a_disclosure_of_another_timeline_leaves_this_one_alone` | Child Agent rail disclosure never perturbs parent follow or settle state. |
| `wheel_scroll_idle_notify_reaches_timeline_view_and_updates_bottom_control` | Wheel-idle notification updates the return-to-bottom affordance. |
