# TUI Session State

## 1. Scope / Trigger

Read this contract when changing TUI new-session composition, session navigation,
runtime selection, asynchronous creation/fork/send results, optimistic
transcripts, transcript scrolling, composer text transitions, the elicitation or
approval card, or animation repaint scheduling.
The runtime owns durable sessions; the TUI owns editor buffers and
the association between a user's action and its result.

## 2. Signatures

The relevant types live in `crates/vibex-tui/src/app.rs` and `worker.rs`:

```rust
ComposerTarget::Draft(VibexSessionId)
ComposerTarget::Session(VibexSessionId)
Effect::CreateSession { request_id, workspace_root, title, runtime }
AppMessage::SessionCreated { request_id, result }
AppMessage::SessionForked { request_id, result }
Effect::SendMessage { session_id, send_id, correlation_id, text, attachments }
AppMessage::MessageSent { session_id, send_id, result }
ComposerTicket { target, navigation_serial, runtime, text, cursor }
App::switch_composer(target: ComposerTarget)
App::observe_composer_text()
App::scroll_lines(delta: isize)
App::advance_transcript_animation() -> bool // whether a repaint is due
Transcript::visible_lines(...)
Transcript::advance_disclosures(Instant) -> bool // includes the final resting frame
```

Creation reserves its `VibexSessionId` before dispatch and passes it through
`CreateAgentSessionRequest.session_id`. The worker requests deferred runtime
materialization; the authority's durable message queue waits for the Agent to
be ready. `AgentWorkflowController::select_pending_session` selects this reserved
identity using the same cache and generation rules as an existing session,
without fetching a record before creation has completed.

## 3. Contracts

- An editor has one `ComposerTarget`. Switching to another session or draft
  stores the entire buffer, including images and cursor state, under its owner.
  Returning restores that owner's buffer. A global page does not transfer a
  draft to an unrelated session.
- Each pending creation holds its own immutable first message, attachments,
  runtime selection, workspace, and send identity. A reply consumes only the
  matching entry. Creation, fork, and ordinary message results are distinct.
- A successful creation must return the reserved session ID. Unknown, duplicate,
  or mismatched results cannot consume another request's message.
- A read result updates the requested projection; it is not a navigation
  command. A late session snapshot must not leave a draft, dismiss another
  page, or change the target of an open runtime picker.
- A runtime picker captures its target when it opens. Navigation cancels that
  target, including a pending catalogue read. Apply validates the target rather
  than inferring it from whichever page or session is current at completion.
- Opening a different session immediately replaces the transcript projection
  with that session's cached data or an empty loading view. Errors cannot leave
  the previous session's messages visible under the newly selected identity.
- Every optimistic message belongs to a concrete session ID, including the
  first message of a pending creation. Its completion is identified by both
  session ID and send ID. Confirmation, timeout, or failure of one send cannot
  clear another send. Old history with the same text and attachments is not
  confirmation of a new send. The ordering barrier for an unfinished send RPC
  cannot expire with its visual projection. The request's `correlation_id`
  travels to the authoritative timeline; only that correlation and session
  acknowledge its optimistic row. Matching returned or live items also settle
  background sessions without waiting for the user to open their history.
- A second message written during creation remains queued for that reserved
  identity. It cannot run before creation is acknowledged or overtake the first
  message. Failed creation must not release queued messages to a missing record.
- Creation failure preserves that request's inputs without overwriting newer
  edits or moving a reader who has left it. Explicit retry uses a fresh attempt
  identity because the failed attempt may already have a durable record.
- A session created here is named by its first message from the moment the
  creation is asked for, because the manager persists the placeholder
  `<agent> session` and seeds the reader's message as the title only once that
  message reaches a turn — which waits on the Agent being materialized. The
  recorded name is substituted for that placeholder in every snapshot the row is
  built from (the creation's answer, a list read, an Agent update), and is
  released by the first snapshot whose title is not the placeholder. Only a
  snapshot that updates an already-known row releases it, so the row this client
  projects for a creation it has just acknowledged cannot drop the name before
  the placeholder arrives to be outlasted. A failed creation forgets the name
  with the identity it reserved.
- Asynchronous clipboard, external-editor, completion, and workspace results
  carry the editor/draft or navigation identity that requested them. A result
  for a departed or submitted editor cannot mutate the current buffer, change
  another draft's directory, or enter New Session on its behalf.
- Completion replies also match the requested runtime and query; both insertion
  and deletion request the updated query. Concurrent external-editor invocations
  each own a distinct, exclusively created scratch file and clean up only that
  file.
- Reconnect and history reload do not replay creation or message mutations.
- A missing timeline event range triggers `App::refresh_timeline`, which asks
  `begin_session_load` for a generation-scoped snapshot. While
  `timeline_status.phase == Loading`, subsequent events cannot launch another
  load. Applying the reply preserves the current page and editor target.
- Transcript expansion is local presentation state keyed by block ID. A live
  update or final snapshot must preserve it. A persistent group summary opens
  child headers; each child's detail has its own expansion state. Closing the
  summary closes every detail, and batch collapse moves a hidden selection to
  the summary. Toggling all reasoning chooses a target state once before
  walking groups. Reasoning defaults, explicit overrides, and disclosure motion
  follow [Timeline Presentation](./timeline-presentation.md).
- Runtime text transitions — the Agent, the account it runs on and the model —
  follow the current `ComposerTarget` on both `Page::NewSession` and
  `Page::Agent`. Observe workspace text only on New Session, where that animated
  row is visible. `switch_composer` clears every observed label and running
  transition when the target changes, so opening another editor starts with its
  own labels.
- `observe_composer_text` defers observation while an overlay covers the page.
  A runtime change received behind the picker begins on the first frame after
  it closes. With text transitions disabled, observations still record the
  current labels; re-enabling the setting cannot replay an old change.
- The New Session page leads with the same sentence the other clients lead
  with. Its three slots — lead, connector, trail — come from
  `Locale::new_session_slogan` in `crates/vibex-ui`, shared with the desktop and
  the phone; the page owns where it draws them and nothing about their order.
  The Agent's mark fills the slot as a two-cell picture where the terminal
  supports images (`RowMarks::want`, placed only after the sentence's column is
  known) and as the Agent's name where it does not. An Agent switch must not
  leave the mark as the one thing on a changing page that never moves: the
  mark's cells wear `Transitions::cells` while `Slot::Runtime` runs, and the
  picture is asked for only on the settling frame.
- `advance_transcript_animation` must request the final resting frame before
  suppressing repaints. Check whether the landing mark was waiting both before
  and after advancing the phase and pruning finished text transitions. A burst
  or transition ending is still a visible change; subsequent quiet ticks must
  not repaint. Text transitions settle within 750 ms at `ANIMATION_TICK` cadence.
- Disclosure motion advances by `Instant` at frame cadence, separately from
  chrome text transitions. `advance_disclosures` returns true on its final tick
  so the resting frame replaces the last clipped frame; subsequent idle calls
  return false. Disabling Motion settles all active disclosures at once.
- A blocking request — an approval, or an elicitation from a tool such as
  `ask_user_question` — opens its card once, when it first appears on the page
  the reader owns. The desktop draws the same card inline in the timeline, so it
  is visible without a gesture; the terminal transcript is a block list with no
  controls in it, so the card offers itself. A request already offered, or put
  down with `Esc`, is not offered again: `Enter` on its pending transcript row
  is the way back, and the status band keeps counting it.
- The card opens the moment the request appears, the Composer's keyboard
  included: the reader must not have to navigate to the question before it can
  be answered. An approval is drawn over the page. A question is drawn in the
  Composer's band, which is where the reader is already looking and typing: the
  band holds the form *instead of* the draft, so the transcript above it stays
  readable and the question is never a box that hides what the Agent said.
- Nothing of the reader's is lost to the card. A draft stays in the Composer —
  it is not drawn while the card holds the band, and it is drawn again the
  moment the card closes — and `Esc` puts the card down and returns the keyboard
  to whatever held it. Closing the card never clears, submits, or edits the
  draft.
- The card is a set of tabs: one per question, then Confirm. `Tab` and `←`/`→`
  move between tabs, `↑`/`↓` move the option cursor inside the open question,
  `Enter` confirms that question's answer and advances, and `Enter` on Confirm
  submits. A required question with no answer stops the walk where it is and
  reports it. The option list scrolls under a fixed question when the band is
  shorter than the content, and every measurement is in display rows, because a
  wrapped question must not push the cursor's row out of the box.
- The elicitation form pins the request it opened on and drafts answers per
  request. A second question arriving while the reader is filling the first in
  cannot swap the fields under their cursor, and what was typed for one request
  is never sent with another. A request resolved elsewhere takes its card with
  it rather than leaving the reader typing into a question nobody waits on.
- Submitting closes the card only when the answers pass
  `ElicitationRequest::validate_resolution`. A required field left blank keeps
  the form open and reports why; the Agent stays blocked on a question the
  reader can still see.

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

## 4. Validation & Error Matrix

| Condition | Required behavior |
| --- | --- |
| Existing session load completes after entering New Session | Keep New Session and its editor/picker target. |
| A and B creations complete in either order | Send each first message exactly once to its own reserved ID. |
| Creation result repeats or has another session ID | Do not send or navigate using the unrelated result. |
| Fork completes while a new draft is pending | Keep the draft and its first message associated with creation. |
| A creation fails while another draft is being edited | Preserve both drafts; do not replace the current editor. |
| B history fails after leaving A | Show B's failure without A's transcript. |
| A send fails after sending in B | Remove only A's optimistic send; keep B's projection. |
| User types again before creation completes | Retain the second message for that session; no premature RPC. |
| Creation takes longer than the optimistic display timeout | The first real send still blocks queued follow-ups until accepted. |
| Clipboard/editor/workspace result arrives after changing targets | Do not modify the later editor or navigate away from it. |
| Background send repeats text already in history | Keep its pending identity until that particular send is confirmed. |
| A mark burst or text transition ends | Repaint its resting frame without requiring input, then stop quiet repaints. |
| An existing session's runtime changes behind its picker | Begin the composer transition only after the overlay closes. |
| A different composer opens during a transition | Clear the previous labels and transition before its first frame. |
| The Agent changes on the New Session page | The sentence's slot wears the transition's noise, then the new mark is placed on the settling frame. |
| A terminal cannot hold a picture, or the Agent has no brand mark | The sentence's slot names the Agent instead of reserving blank cells. |
| Text transitions are disabled | Show updated labels immediately and do not replay them when re-enabled. |
| A placeholder snapshot arrives for a session created here | The row keeps the reader's message until a title that is not the placeholder arrives. |
| A title the authority supplies lands, then a placeholder snapshot follows | The authority's title stands; the reader's recorded name is not consulted again. |
| A question arrives while the reader is typing a message | Open the card over the Composer; leave the draft untouched and give the keyboard back on `Esc`. |
| A second question arrives while the form is open | The open form keeps its request and its answers; the next one opens after this is answered. |
| A required field is blank when the form is submitted | Keep the card on that question and report it; send no resolution. |
| The option list is taller than the band | Scroll it under the question; the row the cursor is on stays visible. |
| The question wraps over more than one row | Measure the window in display rows; the cursor's row is still the row shown. |
| The reader presses `Esc` on a card | Put it down and do not reopen it on a later frame; the band and the row keep counting it. |
| A request is resolved from another client while its form is open | The form closes with it; nothing typed there is sent to a later request. |
| Parked `App::scroll` exceeds `total_height - viewport` after shrink/prepend | Clamp to `min(current, bottom)` before stepping so upward scroll immediately moves into history. |

## 5. Good / Base / Bad Cases

- Good: create a Codex session, start a DeepSeek draft, and receive the older
  Codex snapshot; the DeepSeek draft remains selected and Codex is unchanged.
- Base: ordinary sequential creation still opens the new session, projects its
  first message immediately, and sends with the selected Agent and workspace.
- Bad: one global `pending_new_session.take()` supplies whichever creation
  happens to finish first, or a missing session ID matches all transcripts.
- Good: the last animated frame is replaced by a scheduled resting frame, and
  the mark's quiet interval then produces no repaints.
- Bad: pruning a completed text transition before deciding whether to repaint
  leaves its last noise characters on screen until the next input event.

## 6. Tests Required

- `tests/session_isolation.rs` exercises public intents/effects, distinct
  creation identities, per-session and new-session drafts, immediate transcript
  replacement, and retention of messages typed during creation.
- `run.rs` callback tests must call the real message application path with
  deliberately reordered success/failure results. Cover stale session loads,
  concurrent and duplicate creations, mismatched IDs, forks, failed recovery,
  picker targets, send completion isolation, and the placeholder snapshots that
  a list read or an Agent update carries for a session the reader named by
  writing.
- `tests/render.rs` must draw animation frames only when the scheduler requests
  them. Assert that Classic and Glitch restore their resting buffers, a text
  transition finishes while the mark is resting, and later quiet ticks do not
  repaint. Cover existing-session runtime switches with the picker open/closed,
  the disabled setting, and transitions cleared when changing composer targets.
  Cover the New Session sentence in each supported language, with and without a
  catalogue to name an Agent from, and assert that the Agent's name stands in
  the slot on a terminal without an image protocol.
- `tests/elicitation.rs` drives the card through public intents and effects and
  asserts on the drawn frame. Cover: a pending request opening itself, the card
  taking the Composer's band with the transcript left readable and the draft
  handed back on `Esc`, `Esc` keeping it down, `Enter` on its transcript row
  bringing it back, tabs moving without taking an answer, `Enter` confirming and
  advancing, the Confirm tab reading the answers back and submitting, choosing
  an option by arrow and by digit, ticking a multi-select, picking between a
  boolean's two rows, typing and rubbing out an answer, a blank required field
  stopping the walk, a long option list scrolling under a wrapped question,
  `Ctrl+D` declining with no answers, a second question taking the first one's
  place, and an approval opening the same way.
- Scroll regression tests drive `App::scroll_lines` with a parked offset beyond
  the end and assert the frame's offset actually decreased, plus a prepend
  followed by several upward steps that must each make progress.
- PTY scenarios own temporary interface, runtime-preference, and keymap files.
  Pinning `LC_ALL` alone is insufficient because remembered locale settings
  outrank environment detection.
- Run the TUI unit, render, contract, and PTY suites, affected shared-controller
  tests, formatting, and Clippy. Screenshots are not required to establish
  ownership or callback ordering.

## 7. Wrong vs Correct

```rust
// Wrong: the current editor and page may belong to a later user action.
let outgoing = app.pending_new_session.take();
app.open_session(reply.id);
```

```rust
// Correct: consume only the matching creation; the read never navigates.
if reply.id == request_id {
    if let Some(effect) = app.pending_send_effect(request_id) {
        worker.dispatch(effect);
    }
}
```

```rust
// Wrong: the state is quiet now, but the screen still holds a moving frame.
self.animation_phase = self.animation_phase.wrapping_add(1);
self.transitions.prune(self.animation_phase);
!self.landing_mark_waits()
```

```rust
// Correct: restore the resting frame before suppressing later repaints.
let was_waiting = self.landing_mark_waits();
self.animation_phase = self.animation_phase.wrapping_add(1);
self.transitions.prune(self.animation_phase);
!was_waiting || !self.landing_mark_waits()
```
