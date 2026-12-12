# Agent Session Protocol

Vibex treats Agent sessions as first-class Vibex-owned objects. Each online
Logical Session binds to one exact ACP runtime attachment via a durable
`RuntimeBinding` and projects provider activity into a single provider-neutral
timeline model.

Related specifications:
- Architecture baseline: [baseline.md](../../architecture/baseline.md)
- ACP runtime architecture: [acp-runtime.md](../../architecture/acp-runtime.md)
- ACP runtime callbacks & wire contracts: [acp-runtime-callbacks.md](./acp-runtime-callbacks.md)
- ACP auth & terminal tools: [acp-auth-and-terminal.md](./acp-auth-and-terminal.md)
- Runtime options & per-Agent quirks: [acp-options-and-quirks.md](./acp-options-and-quirks.md)
- Scheduled tasks, automation graphs & history import: [automation-and-history.md](./automation-and-history.md)
- Vibex-use collaboration & delegation sidecar: [vibex-use.md](./vibex-use.md)

## Scenario: Authoritative Agent Notification Intents

### 1. Scope / Trigger

- Trigger: changing Agent permission/input persistence, terminal turn state,
  notification identity, or any desktop/mobile notification presenter.
- V1 notification kinds are `approval_required`, `input_required`,
  `turn_completed`, and `turn_failed` only.

### 2. Signatures

```text
AgentNotificationIntent {
  notification_id, source_event_id, session_id, kind,
  created_at_ms, expires_at_ms, opaque_locator
}
AgentManager::subscribe_notifications()
```

### 3. Contracts

- `AgentManager` is the single semantic source. Views and clients must not infer
  a notification by inspecting rendered deltas, a timeline snapshot, or a
  refetch result.
- Publish approval/input only after the pending request and its timeline item
  are persisted. Publish completion only after a provider reports the turn
  complete and the authoritative session reaches `Idle`; publish failure only
  after the error item is persisted and the session reaches `Error`.
- Notification IDs are deterministic from immutable session/request/timeline
  identities. Repeated provider snapshots may therefore replace the same OS
  notification, while timeline replay and refetch never create a new intent.
- Approval/input intents expire after 15 minutes. Completion/failure intents
  expire after 24 hours. Presenters must reject an expired intent.
- The serialized intent contains routing identifiers only. It must not contain
  prompt or answer text, commands, paths, tool output, approval details, or
  credentials. `opaque_locator` is not authorization and must be resolved by
  the authenticated PC before notification-tap navigation.
- The current broadcast is a live, process-local stream. It is not a durable
  notification outbox and must not be described as disconnected/background
  delivery.

### 4. Tests Required

- Core tests freeze stable IDs, TTLs, serde shape, and absence of timeline text.
- Agent tests prove only pending authoritative requests emit attention intents.
- Turn lifecycle coverage must keep completion/failure emission after the
  corresponding authoritative state transition.

### 5. Wrong vs Correct

```text
Wrong: rendered final-answer delta -> mobile notification
Correct: persisted turn result + authoritative Idle transition -> one stable intent
```

## Session Identity

Persist three independent layers of identity:

- Logical Session: `AgentSession.id` is the stable id used by UI, remote
  clients, database records, links, and audit logs. `AgentSession.agent_id` is
  required; auth-source/model state is not duplicated on this DTO.
- Product selection: durable desired/effective `SessionRuntimeSelection`
  identifies `agent_id + RuntimeAuthSource + RuntimeModelSelection + optional
  reasoning_effort/mode_id`. The source is either a Provider Profile or the
  Agent's one default authenticated account; an ACP `methodId` is never a
  selection identity.
- Execution fence: the current `RuntimeBinding` and activation generation bind
  the selection to an exact
  `AgentRuntimeRouteKey { agent_id, Acp, adapter_id }`, process instance, ACP
  native session handle, and the source revision verified for that process.

`ProviderKind` may describe configuration, import, diagnostics, or provenance;
it is never a Logical Session identity, online route key, or fallback choice.
Never expose binding ids, generations, Adapter ids, process ids, or native ids
as client routing ids. ACP diagnostics and debug logs use irreversible short
hashes and must not print a raw native session id even when a process has only
one attachment.

## Unified Session States

Use exactly these top-level states at client boundaries:

| State | Meaning |
| --- | --- |
| `initializing` | Logical Session and ACP attachment are being prepared or restored. |
| `idle` | Ready for user input. |
| `running` | A turn is executing and may stream events. |
| `needs_input` | Waiting for permission, a question answer, or another user choice. |
| `error` | The latest turn failed, but the session can continue. |
| `closed` | Session runtime is closed. |
| `archived` | User archived it and it is hidden by default. |

Provider-specific states must map into this set before crossing the Agent
service boundary.

Archiving is durable and reversible: `archived_at_ms` on the session record is
the single source of truth, the timeline and provider binding stay in place,
and only the provider runtime is released. Restoring clears the timestamp and
returns the session to `idle`, so its next message resumes through the ordinary
submission path. A turn requested for an archived session fails with
`session_archived` — not a state-machine conflict — because the session has to
be restored before it can accept input. `agent_list_archived_sessions` is the
bounded page the archived-sessions surface reads; the ordinary session list
carries archived rows only when `include_archived` is set.

The manager's internal metadata registry includes owned children and publishes
their updates. Native/Remote session lists and archive pages project roots using
creation ownership; worker metadata comes from session/tree/team queries. Archived roots
exclude `session_ownership_edges` children, including taskless children, but retain
independent sessions used by `controlled_existing` tasks. Native and Remote both
use the runtime's bounded query. Remote `ListArchivedSessions` requires
`ReadAgentSession`, returns at most `MAX_ARCHIVED_SESSION_PAGE_SIZE` (500), and
returns an empty page for limit zero. Clients cannot derive roots from session
metadata alone; unsupported backends report `agent_archived_sessions_unavailable`.
An unknown `SessionUpdated` requests an authoritative root-list refresh without
inserting a row. Matching open-worker metadata still updates, and refreshing
roots preserves the selected worker, timeline, and draft. Mobile and TUI route
this decision to the session list rather than treating it as a transcript gap;
an update during a pending list request retains one follow-up refresh.

A remote client is sent no `SessionUpdated` at all: the authority announces a
session's state change as a sidebar invalidation, so the reads that invalidation
triggers are its only copy of the state. A root-list read therefore reconciles
the open session's own copy from the row it answers with
(`AgentWorkflowController::reconcile_open_session`), under the same
`updated_at_ms` recency rule a pushed update obeys: the row must be at least as
new as the copy on screen, and a load still in flight answers for itself. The
ownership tree's `registry` is the equivalent read for a worker, which the root
list omits, so the TUI folds its row in when a branch page lands. Without this,
a settled turn keeps being drawn as running — spinner, elapsed clock and the
Steer placeholder included — until the reader re-opens the session by hand.

## Required Session Operations

The provider-neutral service must model these operations even if a provider
needs fallback behavior:

- Create session.
- Resume session.
- Import native history.
- Send text, rich attachments, file references, and image inputs.
- Interrupt the current turn.
- Continue, retry, fork, rollback, compact, archive, unarchive, delete, rename,
  and copy session link.
- Set model, reasoning effort, permission mode, working directory, sandbox,
  network/web search, and extra context.
- Read token usage, account status, context window, capabilities, slash
  commands, skills, and MCP status where supported.

If the selected Agent/Adapter does not support an operation, return a capability-aware
error instead of silently ignoring the request.

Session creation and fork may report a durable `initializing` snapshot before
ACP runtime materialization finishes so clients can navigate without waiting for
process startup. The snapshot must be emitted only after the Logical Session and
its initial Timeline prefix commit successfully. The mutation itself still
resolves with the final ready session or a structured initialization error.

## Scenario: Failed Turn One-Click Continue

### 1. Scope / Trigger

- Trigger: Agent conversation UI offers a one-click continue action after a
  provider call or streaming turn fails and the session enters `error`.
- This is a cross-layer contract because Rust DTOs flow through
  `AgentManager`, typed runtime operations, remote Agent requests, and the
  desktop/mobile session UI.

### 2. Signatures

Backend manager and runtime operation:

```text
AgentManager::continue_turn(ContinueAgentTurnRequest) -> Vec<TimelineItem>
agent_continue_turn(ContinueAgentTurnRequest) -> Vec<TimelineItem>
```

Remote request:

```text
RemoteAgentRequest::ContinueTurn(RemoteAgentContinueTurnRequest)
RemoteAgentContinueTurnRequest {
  auth,
  request: ContinueAgentTurnRequest
}
RemoteAgentContinueTurnResponse {
  appended_items: Vec<TimelineItem>
}
```

Core request:

```text
ContinueAgentTurnRequest {
  session_id: VibexSessionId,
  correlation_id: Option<CorrelationId>
}
```

### 3. Contracts

- `continue_turn` is provider-neutral. UI code must call the continue operation
  and must not send its own hidden `SendAgentMessageRequest`.
- The backend owns the fallback continue prompt when no negotiated Agent
  continue/resume-turn operation exists.
- The fallback prompt is sent to the provider as turn input but is not appended
  as a `user_message` timeline item and must not create an optimistic user
  bubble in client surfaces.
- If a future ACP Agent exposes a failed-turn continuation operation, it
  may be used behind `AgentManager::continue_turn` without changing desktop or
  remote request shapes.
- Normal `send_message` remains visible and appends a `user_message`; only
  `continue_turn` suppresses the user-message timeline item.
- `error -> running` is a valid state transition so failed sessions can start a
  continuation turn.
- `continue_turn` treats a turn as normally complete only when the latest
  conversational timeline segment ends with an explicit final
  `TimelinePayload::AgentMessage { is_final: true }`. An `error` or `idle`
  session whose latest segment has user/Agent content without that final
  message is eligible for continuation; system notices alone are not a turn.
- ACP compatibility adapters must not promote a provider-side terminal failure
  into that final Agent message. Codex terminal text delivered as an
  unattributed `agent_message_chunk` (no `messageId`) is structured Provider
  error evidence even when the adapter subsequently returns `end_turn`. Some
  adapter versions attach a `messageId` to the same account, capacity, rate,
  or upstream failure; those known terminal error forms must be normalized the
  same way before `end_turn` can synthesize a final Agent message.
- Provider stderr used to classify a prompt failure is request-scoped. A later
  request must not inherit an earlier request's capacity/authentication marker
  from the process debug ring. Grok may stream a non-empty completed answer and
  then return its known upstream-capacity RPC error while closing the prompt;
  in that exact case the streamed answer is authoritative and the turn completes
  without appending a contradictory failure. The same RPC error with no Agent
  output remains a structured Provider failure.
- After eligibility is confirmed, `continue_turn` materializes the exact
  DB-current runtime through an internal `BackgroundWorker` lifecycle lease and
  holds that lease through prompt completion. A missing, swept, or crashed
  in-memory attachment may be restored from the current `RuntimeBinding`; that
  lifecycle operation may advance the binding's activation generation through
  its normal CAS before turn admission.
- After materialization, `continue_turn` rereads the current `RuntimeBinding`,
  activation generation, effective selection, and committed ACP attachment.
  Missing or mismatched authority fails closed; continuation must not choose a
  different binding, Agent, Profile, or Model, and it must not dispatch against
  the pre-materialization execution fence.

### 4. Validation & Error Matrix

- Missing session id or unknown session -> `validation/session_not_found`.
- The latest turn ended normally, or the session state is not `idle`/`error` ->
  `conflict/agent_continue_requires_incomplete_turn`.
- Session is already `running` ->
  `conflict/agent_continue_requires_incomplete_turn` from the public continue
  guard, not a hidden second turn.
- Imported read-only session -> `capability/imported_session_read_only`.
- Provider fails during continuation -> append a recoverable timeline `error`,
  keep session state `error`, return the structured provider error.
- Codex returns an unattributed terminal message plus `end_turn` -> return a
  structured Provider error and leave no final Agent message that could suppress
  continuation.
- Lifecycle materialization cannot restore the DB-current RuntimeBinding ->
  return its structured runtime/process error and do not send continuation
  input.
- Current RuntimeBinding or committed attachment changes after materialization
  but before prompt admission -> a bounded execution-fence conflict; do not send
  continuation input.

### 5. Good/Base/Bad Cases

- Good: a provider stream fails, the session enters `error`, the user clicks
  Continue, the provider receives backend-owned continuation input, and the
  timeline shows only provider/agent follow-up items without a new user bubble.
- Good: the failed attachment crashed or was swept before Continue; lifecycle
  materialization restores the exact durable binding, advances its activation
  generation if needed, and the manager derives the prompt fence from the fresh
  durable state while the worker lease protects the turn.
- Base: the user manually types a visible follow-up after an error; this uses
  `send_message`, appends a normal `user_message`, and also transitions the
  session through `running`.
- Bad: a client calls `send_message` with `"continue"` and locally hides the
  optimistic bubble while the backend still persists a hidden-looking
  `user_message`.

### 6. Tests Required

- Manager unit test: failed send moves the session to `error`, `continue_turn`
  sends provider input, returns provider items, moves the session to `idle`,
  and does not append a `TimelineItemKind::UserMessage`.
- Manager/ACP test: a failed turn retains its current durable binding;
  `continue_turn` sends only through the exact committed attachment produced by
  lifecycle materialization and rejects a stale fence or route failover.
- Manager unit test: an eligible `continue_turn` materializes the runtime before
  prompt dispatch. ACP lifecycle coverage proves a swept/crashed attachment is
  restored only from the DB-current binding, and the internal worker lease
  protects it until the turn returns.
- ACP runtime test: a capacity failure delivered as unattributed Codex text plus
  `end_turn` remains a retryable Provider error and emits no Agent delta/final
  message.
- ACP runtime tests: stderr classification excludes lines older than the current
  request, and Grok suppresses its late capacity error only after non-empty
  Agent output has streamed.
- Manager unit test: `continue_turn` rejects an idle session with
  an explicit final Agent message with
  `agent_continue_requires_incomplete_turn`, and accepts an idle session whose
  latest segment has no final Agent message far enough to reach normal runtime
  validation.
- Desktop and remote tests: `ContinueAgentTurnRequest` is consumed directly from
  `crates/core`.
- Remote/router check: `RemoteAgentRequest::ContinueTurn` dispatches through
  the same manager method and uses `MutateAgentSession` authorization.

### 7. Wrong vs Correct

#### Wrong

```rust
manager.send_message(SendAgentMessageRequest {
    session_id,
    text: "continue".to_string(),
    attachments: Vec::new(),
    correlation_id: None,
}).await?;
// Then locally hide the optimistic user bubble.
```

#### Correct

```rust
manager.continue_turn(ContinueAgentTurnRequest {
    session_id,
    correlation_id: None,
}).await?;
```

## Timeline Model

Use append-only, sequence-numbered timeline events as the canonical stream.
Supported event classes include:

- User messages.
- Agent message delta and final chunks.
- Reasoning or thought streams.
- Plan and todo updates.
- Tool call started, progress, completed, and failed.
- Command execution.
- File read, write, edit, delete, and move.
- Git diff updates.
- MCP tool calls.
- Web search events.
- Permission requested and resolved.
- Compact or context boundary events.
- Subagent/task start, update, and result events.
- Error, warning, and system notices.

Every live event sent to clients must include a monotonic session sequence. On
reconnect, clients first fetch the authoritative timeline from the last known
sequence and only then apply live events.

`FetchTimelineRequest.afterSequence = null` means "latest bounded window", not
"complete history". Session-detail restore, app restart, and remote reconnect
flows must not treat a latest window as a complete conversation because long
provider turns can contain hundreds of streaming delta rows. Complete timeline
restore must page forward from `afterSequence = 0`, or from the `endSequence` of
a cache known to have `hasOlder = false` and `startSequence <= 1`, until
`hasNewer = false`.

### User-Turn Index

A window is bounded, so it cannot say how many turns a session holds, number
them, or label the ones above it. `FetchTurnIndexRequest` is that read: one
entry per user-message row — the turn id the projection gives it, its sequence,
its timestamp, and a bounded first-line label — paged from the newest end with
`beforeSequence`, plus a `totalTurns` count so a page can be numbered against
the whole session. The sequence is the identity clients match loaded turns
against and address a jump with.

- Served natively by the timeline repository and over Remote v2 as
  `fetch_turn_index`; it requires the same `ReadAgentSession` authorization as
  every other timeline read.
- It carries no window payload and never substitutes for one: the label is a
  navigation aid, and the message body is
  `FetchTimelineItemRequest { sequence }`.
- A client whose backend cannot answer the read falls back to numbering the
  turns its loaded window holds; the index is an aid, never a precondition for
  rendering a conversation.

## Timeline Attach and Replay

Live timeline subscriptions use an explicit attach flow, not an implicit
"connect and hope" stream. A client attaches with:

- Stable Vibex session id.
- `subscription_id` for the UI subscription.
- `connection_id` for the current socket/device connection.
- `since_sequence` from the newest authoritative item the client has applied.

The service must respond with either:

- A bounded replay from `since_sequence + 1`, followed by live events.
- A fresh snapshot when the gap is too large, history was compacted, or the
  client has no reliable sequence.

Provider adapters never assign client-visible sequence numbers. The timeline
repository assigns them transactionally when events become authoritative.
Clients may render optimistic and streaming items, but those items must be
reconciled or discarded against persisted timeline rows.

## Delegation, Team, Automation, and Vibex-Use Sidecar

Multi-agent delegation, Team Mode, and scheduled automation are higher-level
workflows built over the same provider-neutral session protocol and timeline
stream. Do not introduce a second UI-only event bus for delegated agents or
scheduled runs: child sessions keep their own timelines while parent sessions
persist durable references and summary events so reconnect clients can
reconstruct the workflow.

For the authoritative Vibex-use MCP sidecar tool surface, group/delegation
coordination, and approval/event boundaries, see [vibex-use.md](./vibex-use.md).
For scheduled task and automation graph contracts, see
[automation-and-history.md](./automation-and-history.md).

## Scenario: ACP-only Logical Session Core

### 1. Scope / Trigger

- Trigger: code creates, restores, sends to, commands, interrupts, resolves a
  permission for, or closes an online Logical Session after the ACP-only
  cutover.
- This is a cross-layer contract. Rust serde types in `crates/core` are the
  source of truth; SQLite owns durable runtime authority; frontend code consumes
  those DTOs through the shared Rust Backend contracts.

### 2. Signatures

Runtime / session service operations:

```text
agent_list_sessions(include_archived?: bool) -> Vec<AgentSession>
agent_create_session(CreateAgentSessionRequest {
  runtime: SessionRuntimeSelection,
  workspaceRoot, workspaceMode, title?, safety?
}) -> AgentSession
agent_get_session(session_id: VibexSessionId) -> AgentSession
agent_list_runtime_options() -> SessionRuntimeOptionCatalog
agent_get_runtime_selection(session_id) -> AgentSessionRuntimeSelectionState
agent_fetch_timeline(request: FetchTimelineRequest) -> TimelinePage
agent_fetch_timeline_item(request: FetchTimelineItemRequest) -> TimelineItem
agent_send_message(request: SendAgentMessageRequest) -> Vec<TimelineItem>
agent_continue_turn(request: ContinueAgentTurnRequest) -> Vec<TimelineItem>
agent_execute_command(request: AgentCommandExecuteRequest) -> AgentCommandExecuteResult
agent_interrupt(session_id: VibexSessionId) -> ()
agent_archive_session(session_id: VibexSessionId) -> ()
agent_unarchive_session(session_id: VibexSessionId) -> AgentSession
agent_list_archived_sessions(limit: usize) -> Vec<AgentSession>
agent_delete_session(session_id: VibexSessionId) -> ()
agent_resolve_permission(request: ResolvePermissionRequest) -> TimelineItem
agent_get_capabilities() -> ProviderCapabilitiesResponse

AgentManager::register_runtime(AgentRuntimeRouteKey, Arc<dyn AgentProvider>)
RuntimeSelectionService::initialize_new_session(session_id, desired)
MessageSubmissionCoordinator::submit(SendAgentMessageRequest)
MessageSubmissionCoordinator::replace_user_message(ReplaceUserMessageRequest)
```

Authoritative session/runtime tables:

```text
projects
workspaces
agent_sessions
session_runtime_bindings
runtime_switches
runtime_switch_operations
runtime_switch_events
agent_message_submissions
agent_message_submission_payloads
agent_timeline_items
permission_requests
adapter_diagnostics
```

Repositories:
`WorkspaceRepository`, `SessionRepository`, `AgentSessionRuntimeRepository`,
`RuntimeBindingRepository`, `RuntimeSwitchRepository`,
`MessageSubmissionRepository`, `TimelineRepository`, `PermissionRepository`,
and `AdapterDiagnosticsRepository`.

### 3. Contracts

- `CreateAgentSessionRequest.runtime` is complete and contains the concrete
  Agent, enabled ACP Profile, non-empty Model, and optional explicit
  Effort/Mode. Session creation never derives these fields from ProviderKind.
- Default safety is `workspace_write` with `askOnRisk = true` and
  `bypassAllPermissions = false`. A bypass/all-permissions session must be an
  explicit session setting and visible in durable session/timeline data.
- `AgentSession.id` is the only primary session id crossing UI/API boundaries.
  `AgentSession.agentId` is required. Auth-source/model, binding/generation,
  Adapter, process, and ACP-native ids remain outside the session DTO.
- `AgentSession.updatedAtMs` tracks session state and metadata mutations.
  Sidebar display and ordering use `lastMessageAtMs`, derived from the latest
  persisted timeline item and falling back to `createdAtMs` for an empty
  session. Opening or switching sessions must not change that message time.
- Online registration and dispatch use only exact ACP route keys. A non-ACP
  route/provider is rejected, and a missing exact route has no Native or
  ProviderKind fallback.
- Creation inserts the `Initializing` session, then atomically persists desired
  selection plus a `Requested` initial switch before spawn or `session/new`.
  The normal Prepare/Commit/activate path establishes the first current
  binding; startup reconciliation resumes interrupted initialization.
- Ordinary messages always enter `MessageSubmissionCoordinator`. Continue,
  provider command, permission, interrupt, and close resolve the current
  durable selection/binding/generation and synthesize any adapter-local handle
  from that exact fence.
- Editing the latest completed user message preserves the same logical
  `VibexSessionId`; it never forks, archives, or replaces the product session.
  One immediate database transaction must CAS the expected timeline end,
  verify that the target is the latest user message in an `Idle`/`Error`
  session with no non-terminal submission, delete that user item and the tail,
  and enqueue the edited payload. Completed submissions whose recorded result
  overlaps the removed tail become terminal `superseded_by_edit` records so an
  old idempotency-key retry cannot resend or read the replacement sequence.
- An edited-message submission durably requires `ForceFreshSession`. Dispatch
  may begin only after the stable submission-derived runtime switch commits;
  startup reconciliation resumes the same switch/submission pair after a
  crash. This is the controlled exception to the normal append-only timeline
  rule and prevents stale provider context without changing logical identity.
- Schema v28 intentionally clears old session-scoped data, drops
  `provider_bindings` and `session_provider_bindings`, and removes legacy
  provider columns from `agent_sessions`. There is no compatibility read path.
- `FetchTimelineRequest.afterSequence` supports catch-up. `limit` bounds the
  response. `TimelinePage` includes `startSequence`, `endSequence`, `hasOlder`,
  and `hasNewer`. `hasOlder` and `hasNewer` stay session-wide existence
  probes, so "the window ended" and "there is more" remain different facts.
- `FetchTimelineRequest.afterSequence = null` returns only a latest bounded
  window and may set `hasOlder = true`. Opening a session reads this window
  rather than the whole archive, so the wait is not proportional to how long
  the conversation has run.
- A page is anchored at one end of its span and is cut at the other, and
  which end that is follows the cursor rather than the request's shape. With
  no `afterSequence` the anchor is the newest row the span reaches: a cold
  open must end where the session ended, and an older page must end beside the
  cursor the reader already holds or the timeline grows a hole. Only an
  explicit forward cursor walks upward from where the reader already is, and
  it must stay contiguous from there.
- `FetchTimelineRequest.maxTurns` says where a window *opens*, not which end
  to keep: it opens on a conversational turn boundary — a turn starts at a
  user message — so a page never splits a question from its answer.
- A window that names both its turns and its bytes is bounded by the **bytes**,
  not by `limit`. One turn is a handful of rows or tens of thousands, so a row
  count is not a size: `limit` at a page-sized value cuts the newest turn in
  half, and the reader opens the session onto the tail of a turn — the work and
  the conclusion, with the question that produced them above the cut. The row
  count survives only as a safety ceiling against a caller that forgets the
  budget. A page always carries at least one item and always keeps the end the
  reader is anchored to; an anchored-end page short of the session end reports
  `hasNewer`, and a reader that treats that as "walk forward until it clears"
  turns opening a session into replaying it.
- A client extends its window on its own when the transcript does not fill the
  viewport. The reader has no scroll to make in that state, so waiting for a
  scroll gesture to ask for the next page leaves them with however few rows the
  projection folded the window into.
- Timeline reads are projected to `TimelinePayloadDepth::Summary`: file
  snapshots (`oldText`/`newText`/`patch`) and the opened-activity parts of
  `rawExtension` (`contentBlocks`, `rawOutput`, `meta`) are withheld, while the
  bounded fields a collapsed activity row renders are kept. An item whose
  payload carries no such detail is marked `Detail` because nothing was
  withheld. `agent_fetch_timeline_item` reads one item back at full depth by
  sequence, which is what an opened activity uses; live events carry full
  payloads because they are incremental and are what the reader is watching.
- A file operation is stored as its rendered patch rather than both file
  snapshots, including a one-sided change (a file created or deleted), whose
  patch is synthesized. The durable timeline therefore stays proportional to
  the change rather than to the files it touched.
- A cached prefix is resumed only while patching it is cheaper than opening
  the session again. Past `AGENT_TIMELINE_RESUME_MAX_ITEMS` the client drops
  the prefix and reads the newest window, because the cost of resuming must
  not grow with how long the reader was away.
- Streamed `AgentMessageDelta` and `Reasoning` rows are appended one per
  provider chunk so the live stream can deliver each the moment it arrives.
  When the turn settles they are collapsed: rows that are adjacent in sequence
  and share a segment merge into the first row, which absorbs the text, and the
  rest are removed. Adjacency is the safety property — nothing sat between the
  merged rows, so no other activity changes position relative to the text it
  was interleaved with.
- `agent_timeline_items` is append-only except for the atomic latest-user-turn
  replacement above. The repository assigns monotonic per-session sequence
  numbers inside a transaction; replacement reuses the deleted tail sequence
  only inside the same logical session.
- Permission requests are both `permission_requests` rows and
  `permission_request` timeline payloads. Resolutions append a
  `permission_resolution` timeline payload.
- Adapter diagnostics are bounded and content-preserving. A failure shown to
  the user must not be replaced by a keyword placeholder.

### 4. Validation & Error Matrix

- Missing session id -> `validation/session_not_found`.
- Empty Model or non-ACP/wrong-Agent Profile during create ->
  `validation/runtime_selection_model_required` or
  `validation/provider_profile_route_mismatch`.
- Missing exact ACP route -> `capability/provider_unregistered`.
- Missing RuntimeSelectionService during create ->
  `process/runtime_selection_service_unavailable`; no direct create.
- Missing MessageSubmissionCoordinator ->
  `process/message_submission_coordinator_unavailable`; no direct send.
- Missing/stale current binding, selection, attachment, or generation ->
  `conflict/message_submission_runtime_*` or
  `conflict/turn_execution_identity_mismatch`; no provider side effect.
- Empty `SendAgentMessageRequest.text` and empty `attachments` ->
  `validation/empty_agent_message`.
- Send while session state is `running` -> `conflict/agent_turn_already_running`.
- Unsupported ACP operation -> `capability/acp_*_unsupported`.
- Missing Adapter/Agent binary -> `process/acp_*` with bounded diagnostics.
- ACP/Adapter failure -> `provider/acp_*` with bounded diagnostic details.
- DB migration or repository failure -> `storage/*`.
- Permission wait is `needs_input`, not `error`; only failed/expired provider
  behavior should move the session to `error`.

### 5. Good/Base/Bad Cases

- Good: Claude and Codex ACP routes coexist with distinct Agent/Adapter ids;
  each create commits one initial switch/current binding and every turn uses
  only its own current attachment fence.
- Base: an option omits Effort/Mode; the Adapter's converged defaults are
  accepted while the requested Model remains exact.
- Bad: frontend sends ProviderKind as Agent identity, manager calls an external
  create before durable intent, reads a removed legacy binding, or switches to
  another Profile after a fence failure.

### 6. Tests Required

- Core serde tests assert `AgentSession` has only required `agentId` as runtime
  identity and create carries a complete selection.
- State-machine tests for allowed and rejected session transitions.
- DB migration/repository tests assert clean-data cutover, removed legacy
  tables/columns, initial intent atomicity, current binding, timeline sequence,
  permission request/resolve, archive, and delete behavior.
- Message-submission tests assert edited-message CAS failure leaves the
  timeline untouched, successful replacement dispatches once in the original
  session, and idempotent retry neither truncates nor switches twice.
- Manager/ACP tests cover exact route registration, initial side-effect order,
  crash recovery, durable message/command/continue/permission/interrupt fences,
  and fail-closed missing ownership.
- Claude/Codex offline import and pure-Serde parity fixture tests continue to
  map sanitized historical data without Native SDK dependencies.
- Desktop and TUI builds prove client surfaces consume the canonical
  `crates/core` protocol types directly.
- `pnpm smoke:acp:bridge-contract` is the default fixed-Adapter contract gate.
  `pnpm smoke:session:codex` and `pnpm smoke:session:claude` are explicit
  environment/login-gated ACP smokes and must never substitute a Native path.

### 7. Wrong vs Correct

#### Wrong

```rust
// UI code branches on raw provider event details.
if raw_provider_event.codex_thread_item_type == Some("reasoning") {
    render_reasoning(&raw_provider_event.summary);
}
```

#### Correct

```rust
// UI code renders the canonical Vibex timeline contract.
if let TimelinePayload::Reasoning(payload) = &item.payload {
    render_reasoning(&payload.text);
}
```

#### Wrong

```text
agent_timeline_items(session_id = native_claude_session_id, sequence = client_count + 1)
```

#### Correct

```text
agent_timeline_items(session_id = vibex_session_id, sequence = repository_transaction_next_sequence)
```

## Scenario: Agent User Message Attachments

### 1. Scope / Trigger

- Trigger: `SendAgentMessageRequest` carries provider-neutral user attachments
  from desktop/mobile clients through the Agent service and authoritative
  timeline.
- This is a cross-layer contract because `crates/core` Rust DTOs, desktop
  composer state, remote callers, optimistic timeline reconciliation, and
  provider adapters must agree on the same payload shape.

### 2. Signatures

Core request shape:

```text
SendAgentMessageRequest {
  session_id: VibexSessionId,
  text: String,
  attachments: Vec<MessageAttachment>,
  correlation_id: Option<CorrelationId>
}

MessageAttachment {
  label: String,
  mime_type: Option<String>,
  uri: Option<String>,
  inline_text_offset: Option<u32>
}
```

Text-only callers pass `attachments: Vec::new()` (empty array `[]` on JSON wire).

### 3. Contracts

- `attachments` defaults to an empty vector for backward-compatible serde
  decoding, while desktop/mobile callers send it explicitly.
- A user message is valid when either `text.trim()` is nonempty or
  `attachments` is nonempty.
- The Agent service persists request attachments into
  `TimelinePayload::UserMessage.attachments` before invoking a provider turn,
  so reconnect/catch-up clients see the same authoritative user payload.
- `MessageAttachment.inline_text_offset` is optional and defaults to `None` for
  backward-compatible decoding. Composer clients set it to the zero-based
  offset in `text` where an inline image token appeared. Timeline renderers use
  it only for presentation ordering; provider adapters must not require it for
  image/file materialization.
- Attachment payloads stay provider-neutral at this boundary. Provider adapters
  must explicitly translate supported image/file attachments into ACP content
  blocks and return capability-aware errors when the Agent cannot consume
  them.
- UI optimistic reconciliation compares both trimmed text and attachment
  metadata so a text-only duplicate does not collapse an attachment-bearing
  message.

### 4. Validation & Error Matrix

- Empty text and no attachments -> `validation/empty_agent_message`.
- Attachment-only user message -> accepted and persisted as a user timeline
  item.
- Provider lacks image/file input support -> adapter-level capability error or
  documented fallback, not silent timeline data loss.
- Missing `inline_text_offset` on older timeline rows -> render the attachment
  in the legacy tail position instead of rejecting the row.
- Rust serialization contract drift -> core protocol test failure.

### 5. Good/Base/Bad Cases

- Good: a desktop composer image token sends `text` plus ordered
  `MessageAttachment` records, and the timeline preserves those attachments
  after refetch.
- Good: `这个 [image] 是什么？` sends text with one placeholder spacing point
  and `inline_text_offset` so history renders the image token between `这个`
  and `是什么？`, not below the message.
- Base: scheduled tasks, automation prompts, remote text composers, smoke
  binaries, and tests keep using `attachments: []`.
- Bad: `AgentManager::send_message` rejects attachment-only messages because
  text is empty, or appends a user timeline item with `attachments: []` after
  receiving nonempty request attachments.
- Bad: desktop history ignores `inline_text_offset` and renders all image
  attachments after the message body.

### 6. Tests Required

- Core serde tests after changing `SendAgentMessageRequest`.
- Agent service test for text-plus-attachments and attachment-only validation.
- Workspace compilation checks proving desktop/remote callers populate
  `attachments`.
- Timeline optimistic merge test or focused review that attachment metadata
  participates in duplicate reconciliation, including `inline_text_offset`.

### 7. Wrong vs Correct

#### Wrong

```rust
if request.text.trim().is_empty() {
    return Err(empty_agent_message());
}

TimelinePayload::UserMessage(UserMessagePayload {
    text: request.text.clone(),
    attachments: Vec::new(),
})
```

#### Correct

```rust
if request.text.trim().is_empty() && request.attachments.is_empty() {
    return Err(empty_agent_message());
}

TimelinePayload::UserMessage(UserMessagePayload {
    text: request.text.clone(),
    attachments: request.attachments.clone(),
})
```

## Scenario: Agent Turn Claim And Timeline Append Concurrency

### 1. Scope / Trigger

- Trigger: Any change that starts, continues, retries, executes a slash command,
  schedules, or remotely dispatches an Agent turn for an existing Vibex session.
- This is a storage and session-state contract because multiple UI events,
  remote clients, or background runners can call the same manager concurrently.

### 2. Signatures

Repository helpers:

```text
SessionRepository::claim_running_turn(conn, session_id, expected_state) -> ()
TimelineRepository::append(conn, session_id, source, payload, correlation_id,
  provider_correlation_id, redaction_state) -> TimelineItem
TimelineRepository::upsert_by_provider_correlation(conn, session_id, source,
  payload, provider_correlation_id, after_sequence, redaction_state) -> TimelineItem
```

Manager entry points:

```text
AgentManager::send_message(SendAgentMessageRequest) -> Vec<TimelineItem>
AgentManager::continue_turn(ContinueAgentTurnRequest) -> Vec<TimelineItem>
AgentManager::execute_command(AgentCommandExecuteRequest) -> AgentCommandExecuteResult
```

### 3. Contracts

- Every turn entry point must flow through `AgentManager::run_agent_turn` or an
  equivalent path that atomically claims the session before provider execution.
- Claiming a turn must update `agent_sessions.state` from the state observed by
  the caller to `running` with a single conditional update:
  `WHERE session_id = ? AND state = ? AND deleted_at_ms IS NULL`.
- A caller that reads `idle` or `error` but loses the conditional update race
  must receive `conflict/agent_turn_already_running`; it must not append a
  user message, startup notice, provider event, or begin ACP Adapter work.
- A turn's settle publishes the session snapshot immediately after the state
  write. Collapsing the turn's streamed rows is housekeeping and runs after the
  publish: it costs as much as the provider's chunking made it (tens of
  thousands of rows on a long turn), and a client that only learns of the
  settle once it finishes keeps painting a turn the authority already ended as
  running. The compaction stays best-effort and must never fail the turn — nor
  delay its boundary.
- `TimelineRepository::append` owns sequence allocation and insertion inside
  one write transaction. Callers must not precompute sequence numbers or append
  timeline rows with ad hoc SQL.
- Provider retry/progress events that are user-visible updates to the same
  condition, such as Codex stream `Reconnecting... x/5`, may be coalesced only
  through a repository helper keyed by `provider_correlation_id`, event kind,
  source, and the current turn's start sequence. The manager must broadcast the
  same sequence so clients replace the visible row instead of appending
  duplicates, while later turns get their own retry/progress item.
- ACP does not define one universal retry notification. Adapters normalize
  explicit provider retry metadata or bounded provider-specific progress into
  the provider-neutral `TimelinePayload::Retry` contract. For one turn and one
  retry correlation, `RetryPhase::Exhausted` is monotonic: preserve its highest
  known counters and reason, and reject any later `started` or `recovered`
  snapshot rather than replacing the visible row. `Recovered` is nonterminal:
  a later `started` retry with a newer counter updates that same visible row.
- An exhausted retry is a failed conversational turn even when an ACP adapter
  later returns `completed=true` or a buffered final message. The manager must
  append a recoverable provider error, transition the authoritative session to
  `error`, and publish the session snapshot after persistence. Desktop and
  mobile then use their existing continuation and automatic-continuation
  paths; they must not infer failure from a locally rendered retry row.
- Timeline insert failures must include bounded diagnostics such as session id,
  allocated sequence, item kind, source, and the SQLite error string. Do not
  include prompt text, tool payloads, terminal output, env values, or secrets.
- Startup notices are Vibex-owned timeline events. Seeing duplicate startup
  notices for a single visible user turn is evidence of a turn-claim bug unless
  there are multiple explicit user turns.

### 4. Validation & Error Matrix

- Session is already `running` -> `conflict/agent_turn_already_running`.
- Conditional claim updates zero rows after a previously valid state read ->
  `conflict/agent_turn_already_running`.
- Invalid state transition before claim ->
  `conflict/invalid_session_state_transition`.
- Timeline transaction begin or commit fails -> `storage/timeline_*` with
  bounded diagnostics.
- Timeline insert fails -> `storage/timeline_insert_failed` with bounded
  SQLite, session, sequence, kind, and source diagnostics.
- A provider reports retry exhaustion, including metadata with
  `willRetry=false` -> preserve the single correlated retry row, append
  `provider/agent_retry_exhausted`, and end the session in `error`.
- A late retry `started` or `recovered` snapshot follows exhaustion -> retain
  the exhausted row and `error` state; do not reopen the turn or hide
  continuation.

### 5. Good/Base/Bad Cases

- Good: two rapid `agent_send_message` calls for the same idle session result
  in exactly one provider turn; the loser receives `agent_turn_already_running`
  and no second user timeline item is persisted.
- Base: a failed session can be continued once by `continue_turn`; a second
  simultaneous continue attempt is rejected by the same claim path.
- Good: an ACP Agent exhausts a retry budget, then emits buffered progress; the
  timeline still has one exhausted retry row, the session is `error`, and an
  enabled automatic continuation starts only through `continue_turn`.
- Bad: manager code reads the session state, checks `state != running`, then
  performs an unconditional `UPDATE agent_sessions SET state = running`.
- Bad: provider-stream handlers open separate connections and insert timeline
  items without the repository write transaction.
- Bad: a late `recovered` snapshot overwrites an exhausted retry row or lets a
  synthetic final message return the session to `idle`.

### 6. Tests Required

- Manager unit test with a blocking provider: first send reaches provider,
  second same-session send returns `agent_turn_already_running`, and provider
  turn count remains one.
- DB tests for timeline append must assert monotonically increasing per-session
  sequence numbers through `TimelineRepository::append`.
- Provider adapter tests that emit live and completed events must continue to
  pass through manager append paths; no adapter may assign authoritative
  sequence numbers.
- Regression tests for coalesced provider retry/progress events must assert
  both the manager return value and fetched authoritative timeline contain one
  updated item with the latest payload.
- ACP/runtime, DB, core, and manager regressions must cover retry exhaustion
  followed by late progress or a final message: the row remains exhausted, the
  session publishes `error`, and the incomplete turn remains eligible for
  continuation.

### 7. Wrong vs Correct

#### Wrong

```rust
let session = SessionRepository::get(&conn, &session_id)?.unwrap();
if session.state != AgentSessionState::Running {
    SessionRepository::update_state(&conn, &session_id, AgentSessionState::Running)?;
}
```

Two concurrent callers can both read `idle`, both update to `running`, and then
race while assigning timeline sequence numbers.

#### Correct

```rust
let session = SessionRepository::get(&conn, &session_id)?.unwrap();
validate_transition(session.state, AgentSessionState::Running)?;
SessionRepository::claim_running_turn(&conn, &session_id, session.state)?;
```

The conditional update is the durable claim. Only the winner may append turn
timeline items or call the provider.

#### Wrong

```rust
upsert_retry(correlation, RetryPhase::Exhausted);
upsert_retry(correlation, RetryPhase::Recovered);
SessionRepository::update_state(&conn, &session_id, AgentSessionState::Idle)?;
```

A buffered recovery snapshot can hide the failure and prevent continuation.

#### Correct

```rust
let retry = merge_retry_monotonically(current, incoming);
if retry.phase == RetryPhase::Exhausted {
    finish_turn_with_error(session_id, retry_exhausted_error(&retry))?;
}
```

The terminal retry payload and the authoritative `error` state remain visible
until a user or automatic continuation claims a new turn.

## Scenario: Turn Execution Attribution Snapshot

### 1. Scope / Trigger

- Trigger: an Agent provider is about to admit a prompt, emit live events, return buffered/transcript events, or
  coalesce an existing timeline item.
- The attribution answers which committed runtime actually executed the visible turn. It is not derived from the
  Composer selection, desired runtime, a later current binding, or provider-native session identifiers.

### 2. Signatures

```text
AgentProvider::prepare_turn_execution(handle, request)
  -> Option<ProviderTurnExecutionIdentity {
       binding_id, activation_generation, model_id?
     }>

ProviderTurnRequest.execution_identity: Option<ProviderTurnExecutionIdentity>

TurnExecutionAttribution {
  agent_id, auth_source, model, effective_model_id?,
  binding_id, activation_generation,
  agent_label, auth_source_label, model_label
}

TimelineItem.executionAttribution?: TurnExecutionAttributionView {
  agentLabel, providerProfileLabel, modelLabel
}

agent_timeline_items.execution_attribution_json TEXT NULL
```

### 3. Contracts

- The manager calls `prepare_turn_execution` once per provider attempt before `send_turn`, creates one immutable
  `TurnExecutionAttribution`, and attaches the same snapshot to live, buffered/final, permission, tool, transcript,
  coalesced, and output-producing terminal-error items from that attempt.
- Generic ACP prepare may establish/restore the attachment and must return the committed binding/generation plus its
  effective Model. ACP send takes the session operation lock, reads only the current committed attachment, and
  revalidates binding, generation, and effective Model before `begin_turn` or `session/prompt`. Send must not restore or
  create a replacement attachment from the old request binding.
- Every online turn is ACP-backed and requires a real committed RuntimeBinding id and activation generation. Do not
  synthesize a Provider Profile for an Agent account, a legacy binding id, or attribution from ProviderKind. An
  `AgentDefault` desired model may have a null effective model until the Agent reports one.
- SQLite stores the complete Rust-only audit snapshot. Timeline reads project it to `TurnExecutionAttributionView`;
  remote and Desktop payloads never contain binding ids, generations, native ids, adapter ids,
  credentials, commands, endpoints, or raw provider metadata.
- The field is nullable and omitted from serialized legacy timeline JSON. Existing rows and non-Agent items remain
  readable without inventing a source. Labels and Model ids are trimmed, non-empty, UTF-8-safe, and byte-bounded.
- Provider-correlation coalescing compares the complete stored snapshot before update. It never overwrites, adopts, or
  drops attribution from a different attempt.
- Canonical `FileOperation`, `Command`, `WebSearch`, `TodoUpdate`, `Collaboration`, `ImageGeneration`, and `Permission`
  payloads remain unchanged; attribution is Timeline metadata, not a replacement event or generic ToolCall payload.

### 4. Validation & Error Matrix

- Missing/invalid auth source or Agent definition while creating a proved attribution -> structured
  `turn_execution_profile_missing`/`turn_execution_agent_missing` or
  `turn_execution_attribution_invalid`; no prompt admission.
- ACP send without a prepared identity -> `turn_execution_identity_missing`; no active turn, prompt, permission, or
  timeline side effect.
- Binding, generation, or effective Model changed after prepare -> `turn_execution_identity_mismatch`; no active turn,
  prompt, permission, or timeline side effect.
- Effective ACP Model changed after prepare -> `turn_execution_identity_mismatch`; no provider turn starts and
  attribution is never guessed from UI state. A missing model is valid only when desired is `AgentDefault`.
- Coalesced event attribution differs from stored audit JSON, including `Some` versus `None` ->
  `turn_execution_attribution_conflict`; existing row remains unchanged.
- Old/NULL attribution row -> safe `None` projection and legacy rendering.

### 5. Good/Base/Bad Cases

- Good: ACP prepare restores a session, snapshots binding generation 4 and effective Model A, then every streamed and
  final item retains that source after the user switches to Model B.
- Good: a streamed delta is persisted and the provider then fails; the single terminal error carries the same safe
  attribution as the delta, and the manager does not replay the turn through failover.
- Base: a historical timeline row with no attribution remains fully readable/renderable; new online turns do not use
  that nullable legacy shape as execution authority.
- Bad: `send_turn` calls attachment restore again with the pre-prepare binding, or a coalescing update adds attribution
  to an old un-attributed item.
- Bad: the public Timeline serializes `bindingId`, `activationGeneration`, native session ids, adapter identity, or
  secret-bearing profile configuration.

### 6. Tests Required

- Core tests cover bounded construction, deserialize revalidation, legacy omission, and safe JSON projection with no
  internal fence fields.
- DB tests cover migration/NULL compatibility, complete audit round-trip, safe read projection, coalescing stability,
  and mismatch rejection without mutation.
- Manager tests cover one attribution across streamed/final/error items, exactly one terminal error, stable profile
  labels, and no binding/generation leak in Timeline JSON.
- ACP mock tests cover Claude/Codex managed routes, selected/default/provable Model rules, prepare/restore, stale
  generation rejection before prompt admission, and normal restore/fresh behavior.
- Canonical event golden tests remain exhaustive for semantic variants. Run workspace check/test, fmt, and clippy.

### 7. Wrong vs Correct

#### Wrong

```text
send prompt -> read current Composer/profile/model -> tag returned events
late event -> coalesce and overwrite whichever attribution is stored
```

#### Correct

```text
prepare committed execution identity
  -> build one bounded audit snapshot
  -> send revalidates fence under prompt-admission lock
  -> persist the same snapshot on every output item
  -> project only safe labels to clients
  -> reject conflicting coalescing updates
```

## Scenario: Durable Ordinary Message Submission And Current-Binding Fence

### 1. Scope / Trigger

- Trigger: Desktop or Remote submits an ordinary message to an ACP Logical
  Session, retries that action, changes the desired runtime between queued
  messages, interrupts during initial runtime preparation, disconnects while
  waiting, or restarts after prompt admission.
- `crates/core` owns the provider-neutral request/query contract, `crates/db`
  owns enqueue/sequence/result transactions, `crates/agent` owns ordered
  workers and prompt admission, and ACP owns the final attachment fence.

### 2. Signatures

```text
SendAgentMessageRequest {
  sessionId, messageIdempotencyKey, desiredRuntime,
  text, attachments, reasoningEffort, correlationId
}
GetMessageSubmissionRequest { sessionId, messageIdempotencyKey }
MessageSubmissionCoordinator::{submit, get_submission, reconcile_on_startup}
MessageSubmissionRepository::cancel_before_dispatch_for_session
  (&mut Connection, &VibexSessionId) -> Vec<TimelineItem>
ProviderTurnRequest::{message_submission_id, required_runtime, execution_identity}
AcpSendTurnRequest::{message_submission_id, required_runtime, execution_identity}

agent_message_submission_payloads(
  payload_reference, submission_id, session_id, submission_sequence,
  payload_json, result_first_sequence, result_last_sequence,
  created_at_ms, updated_at_ms
)
```

### 3. Contracts

- Enqueue stores the submission and isolated payload in one immediate SQLite
  transaction. Exact `(session, key, payload, desiredRuntime)` retries reuse
  one row and sequence; a different payload with the same key is a conflict.
- One detached worker processes only the earliest nonterminal sequence for a
  session. Caller cancellation never owns worker cancellation; different
  sessions may drain concurrently.
- Dispatch requires authoritative selection status `Ready` and
  `effective == desiredRuntime`. A linked cancelled switch cancels only
  Awaiting/Ready rows. Failed, superseded, or ambiguous preparation never
  falls back to the previous runtime.
- Interrupting an `Initializing` session before a ready effective binding exists
  cancels its `AwaitingRuntime` and `ReadyToDispatch` submissions with
  `message_submission_interrupted_before_dispatch`. In the same immediate
  transaction, materialize each cancelled payload as a user Timeline item in
  submission order, store that one-item result range and user-item id, and
  update the session timestamp. Publish the committed items through the normal
  live-event stream. This preserves the user's submitted history without
  calling the provider. It does not cancel the linked runtime switch and never
  rewrites `AboutToPrompt` or a later state; those states require the normal
  provider-aware interrupt and reconciliation path.
- A previous switch failure may be cleared before enqueue only by successful
  lifecycle materialization of the exact DB-current binding and activation
  generation. The recovery CAS also requires `desired == effective`, no
  pending switch, and a Current binding row; it does not relax the Ready gate
  or route a queued submission as fallback.
- The selection snapshot and linked switch status are separate reads. If the switch
  is observed `Committed` after an earlier non-ready snapshot, reread authoritative
  selection before classifying the submission: advance to Ready when the fresh state
  is Ready/effective at the requested runtime, and fail only when that fresh state
  still diverges.
- The commit writes the selection the target binding converged on, not the one that
  was requested: an optional control the Agent cannot express (Reasoning Effort, Mode,
  a generic config value) is absent from the committed effective selection. That
  settlement is not a different runtime. When the fresh state is Ready, still points
  at this switch's own target binding, and names the same Agent, auth source and
  Model, the message worker must adopt it: rewrite the durable submission and payload
  through `normalize_runtime_selection`, then advance to `ReadyToDispatch`. A
  different Agent, auth source or Model — or a switch that never recorded this target
  binding — remains `message_submission_runtime_changed_after_commit`.
- Runtime resolution may canonicalize an explicit control before the Ready gate
  (for example, Pi maps reasoning/mode values to `off` when the selected model
  does not advertise reasoning). When the resolved selection differs, the message
  worker must update both `agent_message_submissions.desired_runtime_selection_json`
  and the isolated payload's `desiredRuntime`/`reasoningEffort` in one immediate
  transaction, then re-read and gate against that canonical selection. Leaving the
  original request in durable storage can strand the worker in `AwaitingRuntime`
  even though the session is already Ready.
- `ReadyToDispatch -> AboutToPrompt` is the durable no-replay boundary. The
  manager normally creates the user Timeline item only after that CAS,
  immediately before provider admission. Success stores the user item and
  Timeline range atomically with `Dispatched`, then advances to `Completed`.
  The initialization-time interrupt path above is the only pre-boundary
  materialization exception, and it finishes as `Cancelled` without provider
  admission.
- After claiming the session `Running`, a durable ACP turn rereads the DB
  runtime state and current `RuntimeBinding`. It must match desired/effective,
  Ready, no pending switch, Agent/AuthSource/Model/Effort/Mode, binding state,
  activation generation, and applied-generation evidence. The manager builds
  a temporary provider binding from that current row; it must not use the
  session DTO, import provenance, or caller payload as execution authority.
- ACP prepare and send both require the current committed attachment to match
  the binding id, activation generation, enabled Profile/Agent, effective
  config, and applied generation. Durable prepare never calls
  `ensure_attachment`; a missing or replaced attachment fails closed.
- Durable turns have no automatic Profile failover, streamed/final binding
  authority update, legacy history bridge, alternate direct dispatch, or
  ProviderKind routing fallback. Those paths could silently redirect a
  captured turn after admission.
- Every ordinary message, including Claude/Codex, requires the installed
  coordinator. A dropped coordinator fails closed without a direct dispatch or
  user Timeline fallback.
- `AboutToPrompt` is conservative crash-recovery fencing, not proof that ACP
  accepted a request. If dispatch returns an error and the Timeline sequence did
  not advance past its pre-dispatch fence, manager admission failed before the
  user boundary and provider call; preserve the stable error code and transition
  to `Failed`. Once any Timeline item was appended, an error without a complete
  durable result fence is `AmbiguousPromptDispatch`; startup never calls the
  provider again. Completed retries reconstruct the response from the durable
  Timeline range.
- Submission delivery and Agent turn success are separate outcomes. If dispatch
  returns an error after the submitted user item and non-error Agent/Provider
  output have already been persisted beyond the pre-dispatch Timeline fence,
  reconstruct that exact range and complete the submission. Preserve any turn
  error in the authoritative Timeline/session state; do not also classify the
  already-observed delivery as ambiguous or surface a message-send failure.
- Persist the reconstructed or normally returned result range in an immediate
  SQLite transaction. The transaction must acquire its write reservation before
  reading the submission and Timeline validation rows so a concurrent usage or
  session write cannot invalidate a deferred WAL read snapshot and turn an
  already-completed reply into `AmbiguousPromptDispatch`.
- Prompt text, attachments, payload references, provider/native ids, tokens,
  workspace paths, and idempotency key values do not appear in Debug, tracing,
  errors, or public submission projections beyond the query contract's key.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Empty, oversized, or control-character message key | `message_submission_idempotency_key_required` / `_invalid`; zero writes. |
| Same key with another payload/runtime | `message_submission_idempotency_payload_conflict`; no second sequence or prompt. |
| Request effort differs from desired runtime | `message_submission_runtime_config_mismatch`; zero enqueue. |
| Runtime gate changes before manager admission | `message_submission_runtime_gate_changed`; no provider call. |
| Interrupt during initial runtime preparation | Atomically append each queued user payload to Timeline and cancel only `AwaitingRuntime` / `ReadyToDispatch`; publish the committed items and return success when at least one submission was cancelled, otherwise preserve the runtime readiness error. |
| Queued payload/session mismatch or cancellation CAS inconsistency | Roll back every Timeline/status write and return `message_submission_cancel_*`; never publish a partial user history. |
| Old `FailedUsingPrevious` state retries the already effective selection and exact current runtime materializes successfully | CAS the selection to `Ready`, clear only the session projection error, and retain the failed switch journal. |
| Linked switch commits between selection and switch reads | Reread selection; dispatch once if it converged, otherwise `message_submission_runtime_changed_after_commit`. |
| Adapter resolves a queued selection to a canonical runtime | Atomically rewrite the submission and payload to the resolved selection before the Ready/effective gate; dispatch once using the canonical Effort/Mode. |
| Current binding missing, stale, non-current, or config/generation mismatch | `message_submission_runtime_binding_*`; no provider call. |
| Current committed ACP attachment missing or mismatched | `turn_execution_identity_mismatch`; no `session/prompt`. |
| Installed ACP coordinator weak reference cannot upgrade | `message_submission_coordinator_unavailable`; no direct fallback or user Timeline item. |
| Dispatch error after AboutToPrompt with no Timeline advance | Preserve the stable admission/runtime error as `Failed`; ACP was not called. |
| Provider/receipt uncertainty after a Timeline advance | `message_submission_prompt_dispatch_ambiguous`; never replay automatically. |
| Dispatch returns an error after durable Agent/Provider output | Record the fenced Timeline range as Completed; retain the separate turn error/state. |
| Startup sees AboutToPrompt with complete result fence | Advance Dispatched then Completed without provider work. |

### 5. Good/Base/Bad Cases

- Good: a ForceFresh switch retains an inactive source RuntimeBinding, but
  durable send prompts only the DB-current target attachment once.
- Good: two queued messages with different desired runtimes switch and prompt
  in sequence; dropping either caller does not stop the worker.
- Good: the user interrupts a new session before runtime preparation completes;
  the submitted text remains in authoritative Timeline while no provider prompt
  is admitted.
- Base: a Claude or Codex ACP session with no explicit Effort/Mode uses the
  Adapter-converged defaults and still dispatches through the exact current
  binding once.
- Good: a Pi Provider Profile without reasoning support receives a queued
  `high/high` request, converges it to `off/off`, rewrites the durable payload,
  and completes one provider turn.
- Bad: call `ensure_attachment` from durable prepare using the old request
  binding, auto-fail over to another Profile, or replace durable current
  authority with an adapter-local binding.
- Bad: leave an unsupported Pi `high/high` request in the submission while the
  session selection is `off/off`; the worker never satisfies `effective ==
  desired` and remains queued indefinitely.
- Bad: classify an unknown post-Timeline-boundary error as Failed and resend on startup.
- Bad: classify a prompt-admission error with no Timeline advance as ambiguous,
  hide its actionable code in a transient notice, and leave an idle conversation
  looking like the user message was silently accepted.
- Bad: cancel an initialization-time submission without first materializing its
  durable payload, leaving the selected session with an empty Timeline.

### 6. Tests Required

- Core tests cover serde fields and Debug redaction for send/query/state.
- DB tests cover atomic enqueue, exact conflict, sequence ordering, switch
  cancellation, session interrupt before the prompt boundary, atomic user
  Timeline preservation, idempotency, mismatch rollback, CAS transitions,
  dispatch-result transaction, and range load.
- Coordinator tests cover concurrent same-key submit, caller drop, per-session
  order, cross-session parallelism, desired gate, terminal switch outcomes,
  committed-switch selection-read races, adapter runtime canonicalization with
  an atomic submission/payload rewrite, pre-Timeline admission failure,
  post-Timeline AboutToPrompt ambiguity, and result-fenced recovery.
- Manager/ACP tests cover dropped-coordinator fail-closed, no durable
  failover/history bridge/binding update, prepare/send identity mismatch, and
  ForceFresh dispatch exclusively to the current target native session. Manager
  tests also cover initialization-time interrupt without an effective binding
  and assert that both `Initializing` and projected-`Running` snapshots preserve
  the submitted user Timeline item.
- Selection-service/ACP-lifecycle/DB tests cover healing stale
  `FailedUsingPrevious` through same-selection retry only after the exact
  current attachment activates; Ready same-selection remains a no-op, while
  mismatched fences and divergent desired state remain non-Ready.
- Remote/Desktop tests and checks cover canonical request/query serialization,
  authorization, production coordinator reuse, workspace tests, fmt, and clippy.

### 7. Wrong vs Correct

#### Wrong

```text
Composer switch -> await switch -> manager reads legacy session binding
  -> ensure/restore attachment -> prompt -> retry unknown failures
```

```text
persist requested Pi high/high -> compare against Ready off/off -> keep polling
```

#### Correct

```text
enqueue payload + desired runtime
  -> ordered worker makes effective == desired
  -> CAS AboutToPrompt
  -> manager rereads DB current binding/generation/config
  -> ACP revalidates current committed attachment under admission lock
  -> prompt once -> atomically persist Timeline result fence
  -> unknown post-boundary outcome stays Ambiguous

initialization-time interrupt
  -> immediate transaction appends queued user payloads in submission order
  -> records each one-item result range and marks the submissions Cancelled
  -> commit -> publish user Timeline items -> no provider prompt

resolve requested Pi high/high -> transactionally persist off/off in submission
and payload -> compare canonical selection -> dispatch once
```

## Scenario: Hidden Context Bridge Injection And Success-Only Cursor Commit

### 1. Scope / Trigger

- Trigger: the first durable ordinary message reaches a DB-current ACP binding
  with a pending incremental Context Bridge, or any later completed durable turn
  must advance that binding's consumed Timeline cursor.
- The bridge is internal provider continuity data. It is not a public Timeline,
  Remote, or Desktop contract.

### 2. Signatures

```text
PreparedContextBridge::provider_text(current_user_text) -> provider_text
ContextBridgeService::pending_for_turn(
  session_id, binding_id, activation_generation,
) -> Option<PreparedContextBridge>
ContextBridgeRepository::record_successful_turn(
  session_id, binding_id, activation_generation,
  submission_id, consumed_context_sequence,
) -> Option<ContextBridgeRecord>
ProviderTurnResult { events, binding_update, completed }
```

### 3. Contracts

- After the durable current-binding/config fence and before appending the user
  Timeline item, the manager loads at most one pending bridge, rebuilds its exact
  stored window, and verifies version, summary sequence, and SHA-256 fingerprint.
- Version 1 projection is deterministic and bounded. Priority is older-turn
  rolling summary, recent final User/Assistant turns, latest Todo state,
  unfinished Plan, deduplicated key files, then bounded tool/command/web result
  summaries. Budget reduction drops low-priority and older entries first.
- Always exclude reasoning, deltas, permissions, attachments/image references,
  raw extensions, ToolCall input/native ids, command text/cwd/full output,
  FileOperation old/new text, and Redacted items. Sanitize remaining text for
  credential assignments/tokens, private home paths, `.env`, credential files,
  and private-key/certificate paths before hashing or rendering.
- Only provider text receives `VIBEX_CONTEXT_BRIDGE_*` and current-message
  delimiters. The current user text inside that prefix is not trimmed or
  rewritten. The authoritative UserMessage stores the exact original text and
  attachments; no bridge/system item is appended to the public Timeline.
- `ProviderTurnResult.completed == true` and persisted provider events are
  prerequisites for cursor commit. Provider errors, cancellation, stale fences,
  fingerprint mismatch, and `completed == false` (including unresolved
  permission) leave every cursor and pending attempt unchanged.
- A completed durable turn atomically rechecks session current binding plus
  activation generation, monotonically advances `last_context_sequence`, and,
  when pending, advances summary/version, marks the attempt applied, and appends
  one audit-only `ContextBridgeApplied` event. Completed turns without a pending
  bridge still advance `last_context_sequence`.
- Debug, errors, bridge metadata, runtime-switch events, and submission
  projections expose no bridge body, prompt, fingerprint, secret, native id, or
  private database path.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Binding/session/generation is stale before prompt | `context_bridge_turn_binding_stale`; no UserMessage/provider call. |
| Pending metadata does not match binding cursors/version | `context_bridge_record_mismatch`; no provider call. |
| Timeline rebuild differs from durable fingerprint | `context_bridge_snapshot_changed`; no provider call. |
| Completed result sequence is before prepared window | `context_bridge_consumed_sequence_invalid`; transaction rollback. |
| Current pointer/generation changes before commit | `context_bridge_turn_fence_stale`; no cursor/apply event. |
| Provider returns error or `completed=false` | persist normal allowed Timeline state, but keep bridge pending and cursors unchanged. |

### 5. Good/Base/Bad Cases

- Good: provider receives bounded continuity plus the exact current message;
  clients see only the original UserMessage and normal provider events.
- Good: an unresolved permission produces NeedsInput while the bridge stays
  pending; no cursor claims that the turn completed.
- Base: a completed turn with no pending bridge advances only the context
  cursor; an equal/lower retry is a zero-write no-op.
- Bad: mark the bridge applied when `session/prompt` returns an incomplete
  permission state, or write the rendered prefix into Timeline/audit/Debug.
- Bad: advance only through `prepare_sequence` and omit the successful turn's
  own User/Assistant sequences, causing them to replay after switching back.

### 6. Tests Required

- Builder tests cover deterministic priority/budgets/dedupe and leakage for
  secrets, private paths, Redacted items, reasoning/deltas, attachment/image
  references, raw extensions, file old/new text, command input/full output, and
  duplicate tool events.
- Manager/ACP tests assert hidden provider prefix, exact public UserMessage,
  successful atomic apply, normal no-pending advancement, stale fence rollback,
  provider-error no progress, and unresolved-permission no progress.
- Integration tests assert ForceFresh first-turn apply and A -> B -> A no
  duplicate replay. Debug/error/audit JSON scans must not find bridge content.

### 7. Wrong vs Correct

#### Wrong

```text
append bridge as a SystemMessage
send prompt -> immediately advance cursor
permission pending -> mark attempt applied
```

#### Correct

```text
verify pending bridge under current binding fence
  -> prefix provider text only
  -> persist original UserMessage and provider events
  -> require completed=true
  -> atomically recheck fence, advance cursors, apply attempt, append audit event
```

## Anti-Patterns

- Do not render separate Codex and Claude event models in frontend code.
- Do not store only native provider history and reconstruct Vibex events lazily.
- Do not assume streaming order without sequence numbers.
- Do not continue a turn after an approval response unless the response maps to
  the provider-native approval id.
