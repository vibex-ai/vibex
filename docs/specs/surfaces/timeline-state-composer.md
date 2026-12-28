# Timeline State & Composer

The backend timeline is authoritative. Client state may keep optimistic or
partial items for responsiveness, but those items must reconcile against
server-assigned sequence numbers. For scroll container mechanics, bottom follow,
splicing, and disclosure anchoring, see
[Session Timeline Scrolling](./timeline-scrolling.md).

## Authoritative Timeline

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
maximum scroll offset as the prerequisite for leaving follow mode or showing a
return-to-bottom affordance. GPUI can apply a wheel delta to the raw offset
before prepaint clamps it to the available extent, so a transient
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
incremental parse/layout path. Streaming text uses zero stream fade (settled
text uses the shared quick-fade token). Changing the streaming flag updates the
motion policy even when the source pointer is unchanged. Do not add a second
Markdown renderer or a parallel block-height cache in the app.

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

Bottom follow must resolve before the list snapshots its scroll offset. Set the
end anchor or offset before prepaint rather than deferring to a post-snapshot
callback that moves the scrollbar a frame ahead of the rows. Do not replace
this with `scroll_to_item`: a conversation turn can exceed the viewport. GPUI
regressions record every prepaint, since inspecting only a later frame hides
this mismatch. Cover repeated reasoning open/close in flow and windowed process
runs, window and full reasoning modes, bottom follow, and reading history;
offsets must never reverse through an estimated intermediate extent.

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
conversation. Do not use a latest-window fetch (`after_sequence = None`) as the
session history cache: if `has_older` is true, a long single turn may be missing
the user message and early assistant deltas. Page forward from sequence `0`, or
from an existing cache known to start at sequence `1`, until `has_newer` is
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
  turn to be confirmed normal (or confirmed empty on an `Idle` session) instead
  of risking a send after an abnormal stop. A partial timeline load or failed
  probe leaves the revision unjudged (never equivalent to an empty session).
  When no verdict can be obtained for an `Idle` session, the settled `Idle`
  state lets the queue advance rather than stalling forever; an `Error` session
  is already known to have stopped abnormally and always keeps waiting for
  recovery to complete normally or for an explicit user send.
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
- `Scheduled` dispatch requires an authoritative `Idle` snapshot (or
  `Initializing` for a deferred new session), no confirmed abnormal stop on the
  latest turn, and no local pending turn, action lock, explicit queue pause, or
  active message edit. An `Error` session (including one interrupted by a
  restart) holds due schedules until the previous turn recovers and completes
  normally or the user explicitly sends the message. A due schedule stays
  automatic in Manual queue mode, but Manual mode still holds an ordinary head,
  and the queue behind it waits. The ordinary submission path alone owns
  delivery and timeline creation.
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
dismissal, and removing a schedule. `apps/desktop/src/app/tests/` covers the fence's admission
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
— a live view settles a revision only for the completion it can see, a loaded
page never pins an unconfirmed stop to a settled revision, an authoritative
whole-list read wakes a waiting auto-send, and a locally dispatched turn's own
settle hands the queued auto-send over. The same file covers the optimistic
dispatch projection: a settle the authority published answers the flag even
while its submission is still busy, a settle with no observed admission in
between still answers it, a snapshot from before the dispatch cannot, a
dispatch that joins a running turn is answered by that turn, and a session
still `Initializing` keeps the optimism. `desktop-model` covers the persisted
queue's normalization, its bounds, and the UI-state encode/decode round trip. A
source-level test asserts the row keeps the scheduled mark ahead of the generic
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

## Scenario: Seamless Runtime UI And Durable Composer Recovery

### 1. Scope / Trigger

- Trigger: Desktop or Remote lets a user change Agent / authentication-source /
  model / Effort / Mode while preserving one logical session and accepting
  ordinary messages during runtime preparation.
- Server selection, lifecycle snapshots, and durable submissions are separate
  authoritative projections. Client view state is presentation only.

### 2. Signatures

```text
SubmissionLocator {
  connectionScope, sessionId, messageIdempotencyKey,
  desiredRuntime, createdAtMs
}

Desktop history attach role -> viewer
Remote history attach role  -> viewer
```

### 3. Contracts

- A selector gesture immediately creates a complete desired selection request
  with one stable idempotency key. It never invents a revision, effective
  selection, binding, generation, or switch result.
- Authoritative merge accepts a greater `selectionRevision`, or the same
  selection revision with a non-older `sessionRevision`. CAS failure clears the
  pending overlay and refetches instead of displaying a technical conflict.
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
- Client-persisted state may keep only the bounded `SubmissionLocator` and
  runtime client handle. Prompt text, attachments, tokens, secrets, raw errors,
  native ids, and live binding data must not be persisted there.
- Queued/sending/failed/ambiguous states render beside Composer, not as
  synthetic Timeline items. Ambiguous dispatch is never replayed
  automatically. Agent history attribution comes from the item's safe
  execution attribution, never the current selector.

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

### 5. Good/Base/Bad Cases

- Good: a user selects another Agent, immediately sends two messages, reloads,
  and sees the selector, live activity, and ordered submission states converge
  from backend revisions without duplicate prompts.
- Base: a switch completes inside 400 ms and the UI moves directly from the old
  effective label to the new one without flashing a pending row.
- Bad: optimistic UI changes effective state, writes a fake authoritative user
  Timeline row, waits for runtime readiness before projecting the captured user
  turn, persists message text or attachments in locator storage, or applies an
  old attachment snapshot to the new generation.

### 6. Tests Required

- Shared Rust unit tests cover revision ordering, catalog grouping, exact fence
  rejection, status presentation, locator sanitization, bounds, TTL, and
  deduplication.
- Desktop tests cover synchronous optimistic user-turn plus pending-Agent
  projection before the background durable send, authoritative replacement
  without duplication, failure retention, and explicit cancellation cleanup.
- Backend suites remain the authority for CAS, at-most-once prompt dispatch,
  authorization, error projection, and secret redaction.

### 7. Wrong vs Correct

#### Wrong

```rust
self.effective_runtime = Some(desired.clone());
switch_runtime(desired).await?;
self.timeline.push_authoritative_user_message(&text);
send_message(text).await?;
```

#### Correct

```rust
request_desired_runtime(expected_revision, expected_selection_revision, &desired);
register_submission_locator(&session_id, &idempotency_key, &desired);
project_optimistic_user_turn(&session_id, &idempotency_key, &text, &attachments);
submit_durable_message(session_id, idempotency_key, desired, text, attachments);
```

The backend revisions and durable submission state later replace presentation
overlays; no local state declares commit or delivery.
