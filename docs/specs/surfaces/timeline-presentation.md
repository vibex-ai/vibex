# Shared Timeline Presentation

## Scope / Trigger

Read this when changing timeline activity identity, details, grouping,
reasoning preferences, disclosure motion, or desktop timeline cards in
`apps/desktop`, `apps/mobile`, `crates/vibex-mobile-ui`, or `crates/vibex-tui`.
Desktop remains the visual and semantic baseline. Mobile (`vibex-mobile-ui` on
`nsh`) adapts it to touch; TUI retains character-grid navigation and incremental
Markdown rendering. The desktop runtime remains the sole owner of session state.

## Signatures

Portable APIs live in `crates/vibex-ui` and compile with no default features:

```rust
Activity::project(&TimelineRow, Option<&TimelinePayload>, Locale) -> Activity
ActivitySummary::record(&mut self, &Activity, row_id: &str)
ActivitySummary::label(&self, Locale) -> String
group_open(&TimelineConversationTurn, &TimelineProcessActivityGroup, Option<bool>, bool) -> bool
is_running(&TimelineRow, turn_live: bool) -> bool
tool_detail::project(&TimelineRow, Option<&TimelinePayload>, Option<&str>, Locale) -> Vec<Detail>
tool_detail::text(&[Detail]) -> String
AgentWorkflowState::is_turn_live(&self) -> bool
AgentWorkflowState::conversation_turns_with_reasoning_mode(&self, ReasoningDisplayMode)
    -> Vec<TimelineConversationTurn>
```

`Activity` exposes action, target, full path, icon kind, and failure through
getters. `Detail` exposes its label, bounded source, readable text, copy text,
metadata classification, and file-content classification. Neither type owns UI
state or platform handles. `REASONING_WINDOW_LINES` is six.

TUI presentation state lives in `crates/vibex-tui/src/transcript.rs`:

```rust
Transcript::set_reasoning_preferences(&mut self, bool, ReasoningExpansionMode)
Transcript::toggle_block(&mut self, usize) -> bool
Transcript::reveal_block(&mut self, usize)
Transcript::advance_disclosures(&mut self, Instant) -> bool
```

## Cross-Surface Contracts

- Project the latest typed payload belonging to the row. Mobile uses the
  sequence-sorted timeline for lookup; TUI builds an item lookup per sync.
- Action and target stay separate. Files use basenames for display and full
  paths for identity, accessible labels, details, and copy. A generic tool name
  with no useful summary falls back to its recognized command/path/query input.
- Prefer bounded captured output, even when explicitly empty. Decode known
  result envelopes; preserve unknown JSON fields and non-text blocks.
  Input copy returns the original arguments. Successful exit codes and the
  current workspace directory are omitted; failures and different directories
  remain visible.
- Detail formatting is lazy. Hidden TUI rows do not parse output on every
  delta. Expanded height estimates use detail sources, and search/copy use the
  same readable details as rendering. Content and locale participate in cache
  identity, including same-sequence or equal-length corrections.
- Mobile activity headers in `vibex-mobile-ui` (`nsh`) use full-width native
  pressable controls clearing `theme::TOUCH_TARGET` (`44.0` pt), semantic icons,
  and muted text. Explicit copy controls sit beside bounded detail scroll
  regions. File detail preferences change content inside the activity group.
- `nsh` mobile projects through `vibex-ui` with default features disabled. The
  service keeps stable parent IDs for the turn and activity disclosures, and the
  virtual list mounts only visible rows. Find indexes loaded source rows,
  including collapsed rows and already-fetched details. Select a hit by row ID,
  open only its ancestors and any matched detail, then resolve a visible scroll
  index. Synthetic headers and file summaries are not duplicate hits. A detail
  read may only update the originating session generation and row sequence. The
  changed-file summary uses typed file operations, deduplicates by full path,
  and links to the reader and the original timeline activity.
- Explicit expansion/collapse wins over live defaults and survives refresh.
  Mobile opens active groups by the shared desktop rule and reads the same
  **Auto-collapse tool calls** preference from the synced display settings.
  Individual tool details stay collapsed until requested: a TUI tool call that
  settles while the reader is following the tail keeps its compact row instead
  of unfolding its payload.
- The fourth `group_open` argument is the session's auto-collapse preference.
  It folds a live run to its summary line instead of opening it, because that
  line already counts changed files, commands, reads, and failures. It never
  folds a run holding an approval-pending row: the request is an affordance, and
  it must stay visible.
- TUI groups three or more settled typed activities by turn and runtime,
  summarizes all action categories, and deduplicates changed files by full path.
  Running, failing, or approval-pending activities stay visible. Each group has
  a synthetic `activity-group:{first_member_id}` summary that remains mounted
  when open. Its three levels are summary, child headers, and individually
  expanded details. Opening a detail does not split the group; closing the
  summary resets every child detail. Retain both levels by stable ID during
  updates; derive parent indices separately from content cache keys. History
  budgets and prepend detection count source rows, excluding synthetic
  summaries, so loading older history preserves the requested page.
- Opened detail is fetched, not shipped. A page or live event carries
  `TimelinePayloadDepth::Summary`, which keeps every field a collapsed activity
  row renders and withholds the parts only an opened one shows. An activity
  whose item is not complete has detail to read, so a client must keep it
  openable even when the stripped payload projects to nothing, and must read it
  back by sequence. Prefetch older history before the reader reaches the top;
  waiting for the literal top shows an empty band for the length of a round
  trip.
- Group and detail connectors use the one-column `glyphs::connector` (`│` or
  ASCII `|`). The outer line stops at the last child header; the inner line
  belongs to that child's details. Account for both indents in wrapping and
  pointer selection, using spaces in copied display text. Whole-transcript
  export and search skip synthetic summaries; search reveals the containing
  group and the matched child. Batch collapse maps a hidden selection to its
  visible summary. Mouse hit tests only activate visible headers.
- TUI disclosure motion lasts 180 ms with cubic ease-out, reverses from the
  currently displayed progress, and stops after drawing its resting frame. The
  main loop advances it by `Instant` at frame cadence independently of the
  slower chrome animation phase. Cache full rendered content and clip layout
  extents during motion; do not parse detail bodies on each frame. Closing
  children remain drawable until the parent's reveal ends. Turning **Motion** off
  settles active disclosures immediately.
- TUI uses the shared desktop turn projection for reasoning placement and
  liveness. **Latest at bottom** follows the current turn's `live_status` in a
  stable `reasoning-live:{turn_id}` row; that non-final indicator disappears
  when another process row follows or the turn ends. **In timeline** retains
  historical reasoning. These preferences are local to each client.
- Nothing opens itself: default expansion decides the initial state of every
  reasoning row, settled or live. Explicit expansion/collapse wins and survives
  streamed updates, including a temporarily absent bottom indicator within the
  same turn. **Window** mode is a shape, not an invitation: once a row is open
  it clips a body that is still arriving to its newest rows, while a settled
  thought opens in full. Every row of that window is the thought's own text: the
  live header and the rail already say it is unfinished, so no row is spent
  marking where the older rows went. Changing display mode or default expansion
  clears per-row reasoning overrides; changing expansion mode preserves them.
  Mobile likewise supports full reasoning and explicit collapse during
  streaming. TUI keeps its incremental Markdown renderer, rail, and scroll
  controls.
- Reasoning content keeps its natural height, bottom-aligned within the
  six-line cap. Answers and commentary use body foreground; reasoning stays
  muted. A turn without process rows has no empty process header.
- TUI draws work one grey under the prose it produced: an activity row's action
  and target, and the summary standing for a run of them, wear
  `TuiTheme::quiet()` (`ThemeRole::gray_quiet`, derived a quarter of the way
  from the theme's muted grey to its background). The step is a role rather
  than a fade so the indexed colour tiers keep the same hierarchy; failures stay
  on `danger` and a running row's mark carries its liveness, so its words are
  quiet too. Answer, commentary, and reasoning inks are unchanged.
- A settled, answered turn folds its process section. The fold is only offered
  when the transcript actually draws work for the turn and the turn produced a
  non-empty answer (`complete || superseded` plus a `conclusion_row` body): a
  running turn keeps its work visible because the arriving rows are the point,
  and a settled turn with no answer keeps them because the work is the only
  record. A turn with no drawn process row has nothing to fold and gets no
  divider — a bare question and answer must not pay a rule for work the reader
  never saw. This matches the desktop's `timeline_turn_process_expanded`
  (`explicit.unwrap_or(conclusion.is_none() && (!complete || superseded))`),
  with the added guard that the drawable process run is non-empty.
- The TUI fold control is the fold's own row, drawn inside the blocks the turn
  already has: `Worked for <duration>` alone as the first row of the conclusion
  while the section is shut, and open, the same labelled title as the first row
  of the turn's first process block, and the rule below the work on the
  conclusion, which repeats the duration between its rules. The two ends are one
  gesture: the title's `▾` and the rule's `▴` both point into the work they put
  away, both toggle the turn, and one blank row parts either end from the text
  beside it. The title leads with the Agent's brand mark in both states, in the
  same two-cell slot the session list reserves and matched by the same identity
  string (`vibex_brands::agent_mark`); a terminal that cannot hold a picture, or
  an Agent with no mark, keeps the words alone rather than indenting for
  nothing. The duration comes from the turn's own `started_at_ms`/`ended_at_ms`
  (a running turn measures to now), so it survives a reload and agrees with the
  desktop and mobile labels. The rows ride on the turn's own blocks rather than
  on a synthetic block, so they add nothing to search or copy.
- TUI turn folds keep explicit choices by turn id in the transcript's own map,
  exactly as reasoning expansion does: the projection supplies the default on
  every rebuild and the map overrides it. It is applied to every block of the
  turn in one pass, which is what makes the fold a property of the turn rather
  than a coincidence of neighbouring blocks agreeing. Entries leave with the
  turn that owns them, so the map cannot grow with the session. `e` on the
  control and a click on the divider row both toggle it; `F2` expands folds as
  well as bodies; a search hit inside a shut fold opens it before revealing the
  row.

TUI settings use `InterfacePreferences` in `tui-interface.json`; all three
fields are optional, and absent or unknown choices resolve to the shipped
default:

| JSON field | Values | TUI default |
| --- | --- | --- |
| `reasoningDisplayMode` | `latest_at_bottom`, `timeline` | `latest_at_bottom` |
| `reasoningExpandedByDefault` | boolean | `true` |
| `reasoningExpansionMode` | `window`, `full` | `window` |

## Desktop Timeline Cards

Render Agent activity through provider-neutral cards:

- User message.
- Agent message.
- Reasoning/thought.
- Plan step and Todo.
- Tool call.
- Command execution.
- File operation.
- Git diff update.
- MCP call.
- Permission request.
- Compact/context boundary.
- Subagent/task event.
- Delegation, Team, and automation run event.
- Error, warning, and system notice.

Cards that can grow large must be collapsible. Tool, diff, terminal, and plan
cards support compact summaries for mobile.

### Activity Disclosure Rows & Projections

Desktop process activity uses compact disclosure rows, projected by
`vibex_ui::timeline::Activity` from the row and its latest typed payload. The
action and target are separate: commands show their invocation, files show a
basename badge and available diff counts, and plans show completed/total steps.
Keep the original file path in the accessible label, details, and operation
identity; equal basenames must not merge distinct files. File labels handle both
path separators and decode file URI basenames independently of the host
platform. Use `assets::file_icon` with `file_icon_descriptor` so timeline badges
and file trees share their file-type shapes and theme colors.

Collapsed labels normalize whitespace to one line; expanded details retain the
original invocation, indentation, and result. `timeline_tool_detail` prepares
readable arguments and results inside the cached projection. Known arguments
lead with their command, path, or query and retain every additional field;
`ToolCardDetailBlock::Invocation` keeps the original input for copying. Prefer
bounded `AgentEventRawExtension` output over an abbreviated summary, including
for enhanced command cards. A terminal attachment summary is not captured
output, and an empty output snapshot must not restore an older summary.
Recognized result envelopes expose their text with real line breaks and retain
nonzero exit codes. Unknown fields or non-text content keep the full JSON;
partial JSON remains verbatim. Calls without input use a known file location or
invocation summary, and calls without output must still disclose their input or
tool identity. Tool projections include the resolved locale in their cache
validity so language changes refresh labels without waiting for a new tool
event.

Activity rows share one icon column and a stretching connector rail. Their
headers and expanded details start at the same text column. Bounded monospace
bodies start with content; copy buttons share that row and name the copied field
through their tooltip and accessible label. Omit repeated section headings,
successful exit codes, and the current workspace's command directory; keep a
different working directory and failing exit code visible. Height estimates
follow the visible content and metadata. Use the module's relative header
metrics (`ROW_HEIGHT_REM`, `SUMMARY_HEIGHT_REM`) for layout and first-height
estimates. Window rem or code-font changes invalidate nested unit measurements
as well as turn heights, so cached geometry cannot outlive its type scale.

### Hover, Contrast, Summaries & File Change Counts

Tool headers use regular-weight, muted text at rest. Their hover feedback
brightens text and icons without painting a row background or showing a tooltip.
Enhanced command and file-operation headers also omit hover tooltips; keep full
invocations and paths in accessible labels and expanded details. Use
`ButtonCustomVariant::new(cx).foreground(color)` for transparent rest, hover,
and pressed surfaces, and keyed child elements with `group_hover` for the text
and icon changes. Do not override the Button's own hover slot. The row owns the
hover group; neighboring rows must remain unchanged. Failure colors, keyboard
focus rings, and the full-width click target remain visible and functional. The
disclosure chevron follows the content in a nonshrinking slot; long targets
truncate before the chevron or status indicators. Keep muted text above the
contrast floor on both the timeline and its file badges, including tinted dark
and light themes; reducing opacity uniformly can make an otherwise readable
theme fail on the badge surface.

`ActivitySummary` counts semantic operations and failures from typed status.
Repeated changes to the same explicitly known file path count once; unknown
paths remain separate operations. Generic plan tools such as `update_plan`
belong to planning, even though their name contains an editing verb. Keep the
group summary muted and mark failures on their own rows. Successful rows need no
repeated completion badge; running, failure, and pending approval remain
explicit, including a running indication on a collapsed group.

`agent_turn_file_changes` shares file counts between the generation status and
the turn's file summary. With file snapshots, compare the first baseline with
the latest contents; individual operation counts can include intermediate work.
For a first `FileOperationKind::Write` with no `old_text`, retain an explicit
empty baseline instead of filling it from a later edit. Against a known empty
baseline, every remaining line is added and no line is removed. A full snapshot
replaces the current line count; a compact `UnifiedDiffV1` patch adjusts it by
additions minus deletions; deletion resets it to zero. This preserves creation
counts when persisted history mixes snapshots and patches. Keep existing-file
baselines and the Git fallback for unavailable counts. Regression tests cover
new-file edits, mixed snapshot/patch sequences, and create-then-delete: creating
183 lines and editing `+7/-1` yields `+189/-0` for that file.

### Running Shimmer, Group Expansion & Windowed Process Runs

Running tool labels and group summaries use the component `ShimmerText` with the
shared timeline sweep and spread. `activity_turn_is_live` checks the owning
session and rejects finished or superseded turns; `timeline_activity::is_running`
also requires an unfinished operation without failure or pending approval. Never
animate from `row.streaming` alone: interrupted rows can retain that flag.
Shimmer is the running cue for tool rows and group summaries; do not add a
trailing loading spinner. Failed activities use danger-colored text and activity
icons, without a trailing failure badge. Reduced motion keeps the label static,
while its accessible label still conveys the running state. Search highlighting
takes precedence over the target's shimmer so a live result remains readable. UI
tests verify hover colors and painted surfaces, narrow-width disclosure
geometry, and that settled or reduced-motion text requests no further frames.

`timeline_activity::group_open(turn, group, explicit, auto_collapse)` gives the
reader's choice precedence. Otherwise, an unfinished turn without a conclusion
opens its trailing activity group and any earlier group containing an active
operation; settled groups collapse when commentary follows or the turn ends.
`auto_collapse` (the session's **Auto-collapse tool calls** preference, mirrored
to mobile through `AgentTimelineDisplaySettings`) folds a live run to its
one-line summary instead of opening it, because the summary already counts
changed files, commands, reads, and failures. A run holding an approval-pending
row still opens itself: the request is an affordance, not activity, and must
never wait behind a summary. File-operation detail preferences choose the
renderer inside the group rather than splitting the activity run. Enhanced
command cards retain their separate approval surface. The effective group
expansion is part of the measured-unit revision and of every timeline height
fingerprint: an automatic collapse must release the old height even when the
tool's sequence has not advanced.

Commentary and final answers use the normal body foreground. Reasoning retains
its muted text presentation so progress explanations read above tool metadata. A
finished answer with no process rows has no empty process-duration header.
Command approval actions remain reachable outside the command's collapsed
details.

Disclosure headers use the component `Button` for focus and keyboard behavior.
`timeline_disclosure_progress` uses the framework spring and theme control
token, keyed by session and row; it honors reduced motion and reverses from the
current value. `TimelineDisclosure` lays out settled open content normally on
the first frame; only an active transition uses retained height plus clipping.
History must not pass through a zero-height measurement frame or replay an entry
effect.

Windowed process runs place consecutive visible units after the preceding unit's
current measured bottom (`timeline_process_measured_origin`). A pinned offscreen
unit keeps its own cached origin. The gap handed to that placement is the
window's own container gap and nothing else: the unit run separates its units by
`TIMELINE_PROCESS_UNIT_GAP`, while an expanded process group's windowed body
stacks its rows adjacently, exactly as the inline body it stands in for does.
The placement and the height the window reserves in the flow are derived from
the same table, so a gap the table does not hold walks every sibling after the
first past the reserved bottom and the window's own clip cuts the newest rows
off. Clip the run while the total extent catches up, invalidate nested heights
on disclosure changes, and wake an idle view when a deferred turn measurement
differs from its virtual extent. Active disclosure motion may shrink
immediately; the streaming text shrink guard must not hold a manually closing
tool open. Cached unit heights bypass body-based estimation. GPUI layout
regressions cover repeated open/close without overlap, pinned units, first-frame
history height, reversal, and settled content resize; a windowed group body also
asserts that its rows stay adjacent and inside the box it reserved. Activity
tests additionally cover semantic counts, exact invocation details, automatic
versus explicit disclosure state, and pointer/keyboard operation with aligned
columns at narrow widths and multiple rem sizes.

### Desktop Reasoning Window, Queued Delivery Marks & Delegation Cards

A reasoning card is the one card that is read while it is still arriving, so its
body is drawn as a *window* while the Agent is still thinking rather than as a
block that grows with the thought. The body keeps its natural height and is
pinned to the bottom of a box capped at `REASONING_WINDOW_HEIGHT` — six rows of
the Markdown surface's line height, the same count the TUI's
`STREAMING_WINDOW_LINES` keeps — with `overflow_hidden`, so every row a delta
adds pushes one row off the top instead of making the timeline row taller. A `…`
row above the box says older rows have left it, and the card's existing
connector bar stretches to the window, which is what makes it read as the
window's height. The window is the default (`ReasoningExpansionMode::Window`),
and it opens on its own for the thought the Agent is on, the way the TUI draws a
running thought; the reader's own collapse still wins. `Full` renders every row
the thought has produced as it arrives. Either way, a thought the Agent has
finished with is not streaming any more and expands in full: the window is for
content that is still moving.

A user message delivered by a queued action marks itself on the bubble's lower
edge through the kit's reaction region (`BubbleReactions` with an icon-only
ghost `Button`), never through a chip above the bubble or a tinted bubble
border. The glyph carries the delivery hue (steer green, interrupted resend
yellow) so the hue survives hover, while the delivery label is the button's
tooltip and its accessibility name. A bubble that owns a reaction reserves the
strip the pill hangs into (the kit anchors it `1.25rem` below the edge) so the
mark cannot overlap the row's hover action line.

Delegation and Team cards show parent/child session links, role or slot, current
state, pending permission ownership, and latest result summary without requiring
components to read provider-native child-turn payloads.

## Validation & Error Matrix

| Input / state | Required result |
| --- | --- |
| Captured output replaces an attachment summary | Display captured text with its line breaks. |
| Empty captured result and no arguments | No stale output; tool identity remains inspectable. |
| Unknown JSON or partial input | Preserve content in details and original input copy. |
| Two edits with equal basenames in different folders | Two changed files. |
| Same sequence and equal-length correction | Invalidate the affected content cache. |
| Running group manually collapsed | Remain collapsed after progress/history refresh. |
| Group summary opens | Show child headers with each detail still independently controlled. |
| Group summary closes with open child details | Close all details and retain the summary control. |
| Search matches a hidden tool detail | Reveal and select that child, without opening sibling details. |
| A tool follows streaming reasoning | Stop the old window; remove the non-final bottom indicator. |
| Live reasoning is explicitly collapsed | Keep it closed across deltas and the next bottom indicator in that turn. |
| Turn settles with a non-empty answer and drawn process | Fold the process behind the `Worked for` divider; keep the answer and the control visible. |
| Turn running, or settled with no answer, or no drawn process | Keep every row visible and draw no divider. |
| Reader opens/closes a turn fold | The explicit choice survives rebuilds and streaming deltas for that turn. |
| Search matches a row inside a shut fold | Open the fold, then reveal the matched row. |
| Older preference file omits reasoning settings | Latest at bottom, default expansion on, Window. |
| Disclosure is reversed or Motion is disabled | Continue from displayed progress or settle immediately. |
| Failed or pending operation | Keep its failure/approval affordance visible. |

## Good / Base / Bad Cases

- Base: a completed file read shows `Read` and a basename, and opens the full
  path and captured result on demand.
- Good: a mixed completed run reports read, changed-file, and search counts; the
  next running command stays separately visible. The reader opens the run, opens
  one tool, and can still use the summary to close everything.
- Bad: displaying `Run execute` when the input contains the command, replacing
  empty output with a stale summary, or reopening a group after its reader
  collapsed it.

## Tests Required

- Shared detail tests cover empty snapshots, generic argument targets, lossless
  input copy, unknown envelopes, and failure exit codes.
- `apps/mobile/tests/session.rs` and the headless tests beside the session
  screen drive production turn rendering at phone widths and different text-size
  steps. Assert header bounds, touch disclosure, copy independence, capped
  output height, reasoning tail alignment, and explicit choices across updates.
- `crates/vibex-tui/tests/timeline.rs` drives real projection and rendering:
  mixed counts, visible running/failing rows, cache corrections, search/copy,
  three-level expansion, Unicode/ASCII connector columns, selection after batch
  collapse, both reasoning display/expansion modes, and explicit choices across
  streamed updates. Assert partial disclosure heights, reversal continuity,
  immediate motion disable, and no idle animation. Preference roundtrip/default
  tests live in `interface_prefs.rs` and `apps/desktop/src/app/tests/`; real mouse and keyboard
  disclosure tests live in `run.rs`.
- Run affected Rust tests and Clippy. TUI changes also run
  `cargo test -p vibex-tui --features pty-harness --test pty --locked`. Shared
  presentation changes additionally run desktop timeline regressions,
  `cargo check -p vibex-ui --no-default-features --locked`, and the native
  mobile contract checker (`pnpm check:mobile-native`).

## Wrong vs Correct

Wrong: choose detail text from `output_summary` whenever decoded captured output
is empty, or key Markdown caches only by sequence and byte length.

Correct: captured output wins by presence; compare the bounded source content.
Preserve the reader's expansion state separately from content cache validity.

Wrong: replace an expanded group summary with its members, or set every tool
detail to expanded when opening that summary.

Correct: retain a separate summary and independent child disclosures; closing
the summary clears every child detail so reopening starts with headers.
