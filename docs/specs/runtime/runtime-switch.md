# Durable Runtime Switch Coordinator

For Context Bridge preparation, historical resume, runtime snapshots, client
leases, idle sweep, and warm cache behavior, see
[Runtime Lifecycle And Context Bridge](./runtime-lifecycle-bridge.md).

## Scenario: Transactional Logical-Session Runtime Switch

### 1. Scope / Trigger

- Trigger: code creates, resumes, mutates, cancels, activates, or reconciles an
  Agent runtime while preserving one logical `VibexSessionId`.
- `crates/agent/src/runtime_switch.rs` owns provider-neutral orchestration.
  Concrete ACP process and attachment operations remain in the adapter layer.
- SQLite rows are authoritative. In-memory tasks, attachment handles, and
  process instances never prove switch completion.
- This coordinator does not expose the product-facing desired/effective API;
  that layer submits a durable request and implements the executor/gate traits.

### 2. Signatures

```rust
RuntimeSwitchCoordinator::request_switch(
    request: RuntimeSwitchRequest,
) -> VibexResult<SwitchOutcome>

RuntimeSwitchCoordinator::drive_switch(
    switch_id: &RuntimeSwitchId,
) -> VibexResult<SwitchOutcome>

RuntimeSwitchCoordinator::cancel_switch(
    session_id: &VibexSessionId,
    switch_id: &RuntimeSwitchId,
) -> VibexResult<SwitchOutcome>

RuntimeSwitchCoordinator::reconcile_on_startup(
) -> VibexResult<RuntimeSwitchReconcileReport>

decide_switch_strategy(
    policy: RuntimeSwitchPolicy,
    assessment: &SwitchTargetAssessment,
) -> RuntimeSwitchStrategy
```

Adapter boundary:

```rust
trait SwitchTargetExecutor {
    async fn assess_target(...);
    async fn ensure_process(...);
    async fn restore_or_create_session(...);
    async fn recover_attachment(...);
    async fn acquire_prepared(...);
    async fn apply_session_config(...);
    async fn apply_live_mutation(...);
    async fn revalidate_prepared(...);
    async fn activate(...);
    async fn cleanup_target(...);
    async fn cleanup_source_after_commit(...);
    async fn reconcile_operation(...);
}

trait ActiveWorkGate {
    async fn probe(...);
    async fn set_prompt_gate(...);
    async fn cancel(...);
}
```

Storage primitives:

```rust
RuntimeSwitchRepository::{
    reserve, compare_and_set_target_binding, advance_status, commit,
    fail, cancel, supersede, mark_ambiguous_external_effect,
    try_acquire_worker_lease, renew_worker_lease, release_worker_lease,
    confirm_committed, revert_committing_to_prepared,
    list_non_terminal, list_committed_current_pending_activation,
    mark_activation_completed,
}

SwitchOperationJournalRepository::{
    append_about_to_send, mark_succeeded, mark_failed, mark_ambiguous,
    list_by_switch, max_sequence,
}
```

### 3. Contracts

#### Reserve and ownership

- Validate the bounded non-empty idempotency key and redacted requested config
  before any write or executor call.
- `reserve` is one transaction: insert-or-get the switch, validate source
  revision/current binding/pending slot, then CAS `pending_switch_id`.
- A reserve conflict produces zero executor calls, zero journal rows, and zero
  durable switch rows.
- Each drive attempt uses a distinct worker owner. A live owner renews its
  lease in a heartbeat while an external future is pending. A worker that
  loses the lease stops without failing, cleaning, or reopening another
  worker's switch.
- Before each non-Committing phase, verify `revision`, `selection_revision`,
  source binding, and `pending_switch_id`. A changed selection is durably
  `Superseded`; another source mismatch is a conflict and preserves current.

#### Strategy and target identity

- `ForceFreshSession` always selects `RestartFreshAndBridge`.
- Live mutation requires the same route, unchanged process fingerprint,
  session-scoped-only changes, negotiated live operations, and no active turn.
- Compatible/probeable restore or a resumable historical binding selects
  `RestartAndResume`; the remaining cases select fresh-and-bridge.
- When a `RestartAndResume` executor explicitly reports that the native session
  is unavailable but a fresh session is allowed, mark the restore operation
  failed, append a separately journaled `create_session` operation, and
  continue with `RestartFreshAndBridge`. An ACP hot switch may apply the same
  fallback to `FatalFailure`: the Logical Session timeline is authoritative,
  the failed restore has not dispatched a prompt, and the fresh target remains
  quarantined until requested config and Context Bridge preparation complete.
  Authentication, transient, or ambiguous restore failures remain terminal.
- Reserve first allocates a fresh target id. While status is still `Reserved`,
  a CAS may replace it with the source binding for LiveMutation. After leaving
  `Reserved`, target identity is immutable.
- Adapter/version rollback is represented as another ACP target identity and
  follows the same assessment, journal, Prepare, Commit, and activation path.
  It must not select a Native route, legacy binding schema, or ProviderKind
  dispatch branch.

#### Active work and prompt admission

- The low-level default is Reject for active turn, pending permission, active
  terminal, and background work.
- Wait deadlines are durable, positive, at most 24 hours, and measured from
  switch creation. Wait writes `WaitingForIdle`, closes the prompt gate, and
  reopens it on timeout/failure. When several active categories use Wait, the
  earliest absolute deadline wins; a later category must not overwrite an
  already-expired deadline result.
- Cancel writes AboutToSend before invoking the gate, then requires a
  structured confirmation. Unsupported or unconfirmed cancellation fails; it
  must not fabricate idle state.
- Once initial work is clear, close the prompt gate before entering Preparing.
  Re-probe after the fence closes. Prepared commit also re-probes; active work
  must never cross Commit.

#### Write-ahead journal

- Every external process/session/config/live/cancel operation appends an
  AboutToSend row before the call. Sequence is `max(sequence) + 1`.
- Succeeded skips replay. Failed creates a new attempt. AboutToSend follows the
  persisted retry semantics:
  - `Idempotent`: mark the old attempt failed and replay.
  - `ReconcileBeforeRetry`: Confirmed becomes succeeded, NotFound replays, and
    Ambiguous terminates the switch.
  - `NonRetryableWhenAmbiguous`: never resend automatically.
- A target binding inserted by this switch is durable exactly-once evidence
  that create/restore returned before the journal success marker was written.
- Request fingerprints are bounded summaries, never raw payloads. Debug output
  hides adapter tokens and native result references.

#### Prepare, Commit, and activation

- Restart prepare inserts a target binding as `Preparing`; it never changes the
  session's current pointer. Prepared attachment events remain quarantined.
- LiveMutation targets the source binding and does not insert a new binding.
- Commit is one four-condition CAS over session revision, selection revision,
  current source binding, and pending switch. The same transaction advances
  session revision/generation, target binding generation/state, effective
  selection, switch status, and clears pending.
- The public request awaits a separately spawned driver, so dropping the caller
  cannot cancel the durable drive or Commit critical section.
- Only after Commit succeeds may the executor activate the target. Successful
  activation durably writes `activation_completed_at_ms` before prompts reopen.
  If activation fails, or the process exits between Commit and that marker, keep
  prompt admission closed until startup reconciliation successfully replays the
  pending activation. Activation and source cleanup are idempotent. LiveMutation
  never calls source cleanup because source and target are identical.

#### Startup reconciliation

- Desktop schedules runtime-selection and message-submission reconciliation as
  a runtime-owned background preheat after the core runtime has activated. The
  GPUI startup overlay and `runtime-ready` transition must not await Agent
  process/session restoration. A message submitted before preheat completes
  uses the same lifecycle materialization and session locks, so its dispatch
  waits for restoration without reopening the application startup overlay.
- Background preheat still follows the durable recovery table below. Moving it
  off the startup readiness path does not permit skipping journal recovery,
  replaying a non-idempotent operation, or treating in-memory state as proof.

| Durable state | Recovery action |
| --- | --- |
| Requested initial switch | Claim pending ownership, then resume normal Reserve/Prepare. |
| Reserved / WaitingForIdle | Revalidate ownership, close/follow the gate, then resume Prepare. |
| Preparing | Re-close prompt admission and replay journal rules. |
| Prepared | Reacquire and health-check the durable target before Commit. |
| Committing + target current | Confirm Committed and replay idempotent activation. |
| Committing + source current | Revert to Prepared, revalidate, and Commit once. |
| Committed target still current, activation marker absent | Replay only the newest pending switch activation for that session, then mark it complete. |
| Committed target still current, activation marker present | Do not acquire a process or attachment; later Owner/background work materializes the durable binding on demand. |
| Terminal with pending pointer | CAS-clear pending without touching current. |
| Missing switch with pending pointer | CAS-clear the orphan pointer. |

Migration 44 treats pre-marker Committed rows as already activated. This is a
one-time upgrade boundary: those releases normally returned success only after
activation, process-local prompt gates cannot survive an application restart,
and any real later work still materializes the durable current binding before a
provider operation. Switches committed after migration 44 always use the marker
and retain the exact crash-window replay above.

For a pending committed same-binding LiveMutation at durable generation `N`,
startup activation accepts only two attachment states: fence `N - 1` is
advanced exactly once to `N`, while fence `N` is an idempotent
already-activated replay. Every other generation or a different
binding/process/native fence fails closed. A completed activation marker skips
the replay entirely, so reconciliation must never apply the live mutation
twice or advance to `N + 1` merely because the durable switch is scanned.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Empty/oversized/control-character idempotency key | `runtime_switch_idempotency_key_required` or `_invalid`; zero writes. |
| Requested config over 16 KiB | `runtime_switch_requested_config_too_large`; zero writes. |
| API key/token/secret/native-id field in requested config | `runtime_switch_requested_config_sensitive`; zero writes. |
| Illegal/stale status transition | `runtime_switch_transition_invalid` or `runtime_switch_status_conflict`. |
| Lease unavailable/lost | Return current status or `runtime_switch_lease_lost`; old worker performs no finish. |
| Reject active work | `runtime_switch_busy_<kind>`; no external operation journal. |
| Wait deadline passes | Keep polling in `WaitingForIdle` (prompt gate stays closed); record `TimedOut` once per kind; commit when the work ends. A turn outliving the deadline never fails the switch. |
| Cancel unsupported/unconfirmed | `runtime_switch_cancel_unsupported` or `_unconfirmed`; source remains current. |
| Non-retryable AboutToSend without durable evidence | `runtime_switch_ambiguous_external_effect`; never resend create. |
| Desired selection changes before Commit | Superseded; source current, target Failed/cleaned. |
| Target binding missing at Commit | Transaction rollback with `runtime_switch_target_binding_missing`. |
| Activate fails after Commit | Keep Committed authoritative and prompt admission closed; leave the activation marker empty, surface the error, then activate, mark, and reopen on startup replay. |
| Committed LiveMutation attachment is not exactly `N - 1` or `N` | `runtime_switch_generation_invalid` or the exact attachment-fence conflict; keep prompts closed and do not mutate generation. |

### 5. Good/Base/Bad Cases

- Good: `session/new` returned, target binding was inserted, then the process
  crashed before journal success. Startup marks the operation succeeded from
  the binding and never sends a second create.
- Good: SQLite committed same-binding generation `N` before process loss;
  startup re-fences the still-registered `N - 1` attachment once, and a second
  reconciliation observes `N` without another config mutation.
- Base: a caller retries the same idempotency key while another worker owns the
  lease. It receives the same switch id/current status and does not drive.
- Bad: assess/spawn before reserve, hold only an in-memory mutex, or mark a
  source idle in SQLite without provider cancellation confirmation.
- Bad: handle an Adapter regression by registering a Native runtime or reading
  a legacy provider binding instead of selecting a verified ACP descriptor.
- Bad: treat Committed alone as fully activated. A crash can occur after the DB
  transaction and before attachment activation, so startup must replay rows
  whose activation marker is still empty.
- Bad: accept any attachment generation below `N`, increment an already-`N`
  handle to `N + 1`, or rerun the provider config mutation during replay.

### 6. Tests Required

- `cargo test -p vibex-core -p vibex-db -p vibex-agent`.
- Strategy matrix: live prerequisites, PreferResume, forced fresh, mixed
  process/session changes, capability and active-turn fallbacks.
- Side-effect gate: reserve conflicts assert no executor calls/journal rows.
- Idempotency: concurrent same-key requests assert one spawn/create and one id.
- Busy gate: four categories x Reject/Wait/Cancel, timeout, unsupported cancel.
- Multiple active Wait categories assert that the earliest deadline terminates
  the switch and reopens the gate.
- Hot switch: prepare failure, Superseded, same-binding LiveMutation generation,
  caller drop shield, target cleanup, source pointer preservation, completed
  activation startup skip, and an activation failure that stays closed until
  startup replay succeeds.
- Restore fallback: an explicit fresh-allowed or ACP fatal resume failure
  records the failed restore operation, appends one create operation, and
  commits through the normal fresh bridge path; authentication, transient, and
  ambiguous failures do not fall back. Message-level coverage must include
  same-Profile option/model changes, Provider Profile changes, and Agent
  changes, with the next prompt routed only to the committed target.
- Crash matrix: Reserved, AboutToSend create/config, binding-before-marker,
  Prepared, Committing before transaction, Committed before activation.
- Committed LiveMutation recovery tests assert exact `N - 1 -> N` re-fence,
  idempotent `N`, rejection of all other generations, one config mutation, and
  unchanged binding/process/native ownership.
- Lease: unexpired skip, heartbeat during slow calls, expired takeover, and old
  worker stopping without terminal writes.
- Redaction: RuntimeBinding, switch intent/records, journal request/records do
  not Debug-print native ids, resume identities, tokens, or config payloads.
- Failure detail: a failed switch round-trips `error_detail_redacted` through
  `RuntimeSwitchRecord`; the selection state strips the duplicated code prefix
  into `actionable_error.detail`; a submission that fails on that switch keeps
  the cause beside "message was not sent"; an empty or control-bearing detail
  is dropped without losing the failure.

### 7. Wrong vs Correct

#### Wrong

```rust
let target = executor.create_session(request).await?;
repository.reserve(conn, request)?;
repository.commit(conn, target)?;
```

#### Correct

```rust
let switch = repository.reserve(conn, request)?;
let lease = coordinator.claim_with_heartbeat(&switch)?;
let op = journal.append_about_to_send(&switch, CREATE_SESSION)?;
let target = executor.create_session(&switch, &op).await?;
repository.insert_prepared_binding(&target)?;
journal.mark_succeeded(&op, target.native_reference())?;
repository.commit(conn, switch.commit_request())?;
executor.activate(&target).await?;
```

## Scenario: Desired Runtime Selection And Seamless ACP Activation

### 1. Scope / Trigger

- Trigger: an ordinary ACP session is created, queries or changes its
  product-level Agent/authentication-source/model selection, cancels a pending seamless
  change, or resumes a durable switch after restart.
- `RuntimeSelectionService` owns the provider-neutral desired/effective API;
  SQLite remains authoritative and ACP owns only process, attachment and
  active-work execution.

### 2. Signatures

```rust
AgentSessionRuntimeRepository::enqueue_initial_runtime_switch(
    conn, switch_id, DesiredRuntimeSwitchEnqueueRequest,
) -> RuntimeSwitchRecord

RuntimeSelectionService::{
    initialize_new_session(session_id, desired),
    set_desired_runtime(request),
    get_selection_state(session_id),
    cancel_switch(request),
    reconcile_on_startup(),
}

RuntimeSelectionResolver::{
    resolve(session_id, desired, preferred_adapter_id),
}

AgentSessionRuntimeSelectionEvent {
    session_id: VibexSessionId,
    state: AgentSessionRuntimeSelectionState,
    event: Option<RuntimeSwitchEventProjection>,
}
```

### 3. Contracts

- Session creation first inserts an `Initializing` Logical Session whose
  `current_agent_id` equals the requested Agent and whose runtime selection
  fields are otherwise empty. No process or ACP request may occur yet.
- `enqueue_initial_runtime_switch` atomically writes the complete desired
  selection, advances `selection_revision` from 0 to 1, and inserts one
  `Requested` switch with `source_binding_id = NULL`. Its target binding id and
  requested config are durable before spawn, `session/new`, `session/load`, or
  any other Adapter side effect.
- The initial idempotency key is deterministic (`session-init:<session_id>`).
  An exact retry returns the same switch; another target or partially
  initialized session fails closed.
- `RuntimeSelectionService::initialize_new_session` resolves the exact ACP
  Adapter, enqueues the initial intent, then calls `drive_switch`. The normal
  Reserve/Prepare/Commit/activate state machine creates the first attachment;
  there is no direct `AgentProvider::create_session` fallback.
- Commit atomically advances current binding, effective selection, activation
  generation, and session revision. The session becomes `Idle` only after the
  durable switch commits and the exact attachment activates.
- Startup reconciliation discovers the durable initial `Requested` switch and
  may resume it after any post-enqueue crash. It must never infer initial state
  from an unjournaled external attachment.
- A deferred-selection watcher supervises its switch driver until SQLite records
  a terminal status. If a drive attempt exits while the switch remains
  nonterminal, including when another worker's lease temporarily prevents a
  claim, the watcher retries on its bounded polling cadence; observing events
  alone must not leave an `Initializing` session permanently stranded.
- `SetDesiredAgentSessionRuntime` atomically advances `selection_revision` and
  inserts a `Requested` switch. Only the current selection revision may claim
  pending ownership and Commit. Query always rebuilds the product state from
  SQLite; broadcast is only a wake-up optimization.
- Seamless policy applies the same bounded `Wait` disposition to active turn,
  pending permission/terminal-create, active Agent terminal and background
  work. Cancelling a switch never calls active-work cancellation.
- `FailedUsingPrevious` keeps ordinary prompt admission closed until the
  durable current binding is proven usable again. After Owner/background
  materialization activates that exact binding and generation, a storage CAS
  may restore `Ready` only when desired equals effective, no switch is pending,
  and the binding row is still Current. The failed switch stays in the journal.
- Every terminal switch failure keeps two things: the stable failure code and
  the Agent's own bounded refusal (`runtime_switches.error_detail_redacted`,
  written by `operation_failure_detail` as `<code>:<cause> (<agent refusal>)`).
  The product projection carries the refusal beside the code as
  `RuntimeSelectionActionableError.detail`, with the duplicated `<code>:`
  prefix stripped, because the code alone says only "configuration
  unavailable" — the same sentence for an unknown model id, a rejected option
  and a broken endpoint. A surface that shows the code must show the detail;
  the reason is evidence and is passed through as the Agent wrote it rather
  than translated into product copy. A message submission that failed on a
  terminal switch carries the same detail, so "message was not sent" names the
  cause beside it. Losing the detail — empty, too long, or control-bearing —
  drops only the explanation, never the failure.
- If the initial switch fails before any binding commits, SQLite retains the
  desired selection and a null effective selection. The non-optional product
  projection exposes that same-revision durable target as effective only while
  status is `Preparing` or `FailedUsingPrevious`; the missing current binding
  and non-ready status continue to block all provider work. Query may recover a
  desired value cleared by older builds only from that switch's validated
  `requestedSessionConfig.effectiveSelection`.
- Re-selecting the already effective runtime while `FailedUsingPrevious` is an
  explicit recovery request, not an ordinary `NoChange`: the selection service
  must materialize the exact current runtime before rebuilding authoritative
  state. The same selection while `Ready` remains a side-effect-free no-op.
- A restart target attachment stays Prepared and quarantined before Commit.
  Reacquisition seeds the durable config state, rebuilds runtime evidence and
  replays preferred values. If the rebuilt local state differs, CAS the
  durable old state to that rebuilt state before applying the requested patch;
  otherwise the next config CAS uses a baseline SQLite never stored.
- Runtime selection, convergence checks, switch records, and SQLite bindings
  use product model ids. An Agent adapter may translate that id only at its
  external protocol boundary, and must normalize current-model values and
  model catalogs back before config comparison. A runtime-qualified OpenCode
  id must never be compared directly with the provider-neutral switch target.
- Agent terminals count as active from successful terminal creation until a
  successful kill, release or wait-for-exit response. Attachment cleanup also
  removes terminal ownership. Failed terminal operations leave the terminal
  active.
- Requested/Prepared/Committed and normal restore/config facts are audit or
  internal events. Only bounded actionable terminal failure is user notice;
  no normal runtime switch row becomes a conversation Timeline item.
- Every authoritative runtime-selection event carries its Logical Session id
  at the top level, independently of the optional switch-event projection.
  Desktop and shared UI consumers route by this required `session_id`; an
  absent `event` still applies the authoritative state and must not trigger a
  generic Timeline refetch.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Initial request revision/selection/config is not the exact empty-session projection | `runtime_selection_initial_request_invalid`; zero side effects. |
| Session already has current/desired/effective/pending state | `runtime_selection_initial_enqueue_conflict`; preserve existing state. |
| Same initial idempotency key has another target | `runtime_selection_idempotency_payload_conflict`; preserve first intent. |
| Desired selection written while the initial switch is still Requested/Preparing | Accept it as the next durable intent; `effective` may be null until the first commit, and reads project the current switch target. `session_runtime_selection_uninitialized` is reserved for a session with no durable desired selection or status. |
| Runtime selection service missing during create | `runtime_selection_service_unavailable`; no direct create fallback. |
| Initial switch terminates without Commit | Preserve desired, null effective/current binding, and the original actionable switch error; synchronous initialization may return `runtime_selection_initialization_failed` and the session becomes recoverable `error`. |
| Current ACP attachment missing/uncommitted | `runtime_selection_current_attachment_missing` / `_uncommitted`. |
| Current attachment config not converged to its generation | `runtime_switch_configuration_unavailable`. |
| Materialized binding/generation is stale, desired differs from effective, or a switch is pending | Preserve `FailedUsingPrevious`; do not reopen prompt admission. |
| Failed selection retries the already effective runtime | Materialize the exact current runtime; return `Ready` only after the strict recovery CAS succeeds. |
| Runtime-selection event targets another Logical Session | Ignore it for the selected session; do not mutate its runtime state or mark its Timeline lagged. |
| Desired/session revision is stale | `desired_selection_revision_conflict` / `runtime_switch_revision_conflict`. |
| Same idempotency key has another target | `runtime_selection_idempotency_payload_conflict`. |
| Seamless Wait deadline passes | Stay in `WaitingForCurrentWork` and finish the switch after the work ends; queued messages keep waiting instead of failing. |
| Switch waits on `pending_permission` | Persist `runtime_selection_status = waiting_for_current_work` on the session row when the switch enters `WaitingForIdle`, then let `ActiveWorkGate::expire_user_input` run each wait tick so a card past its `expires_at_ms` releases the wait. A wait must never be renewable only by the work it is waiting for. |
| Waiting phase reaches a surface | The status banner is shown for `waiting_for_current_work` (and not suppressed by a pending turn), because its cancel action is the only exit from a switch whose work never goes idle. |
| Prepared config rebuild CAS conflicts | stop reconciliation; never apply using an unpersisted baseline. |
| Kill/release/wait host call fails | return the host error and keep `active_terminal=true`. |

### 5. Good/Base/Bad Cases

- Good: create commits desired selection plus the initial `Requested` row,
  crashes before `session/new`, and startup reconciliation performs exactly one
  prepared create and one Commit.
- Good: create returns one Ready selection whose `current_binding_id` is the
  committed ACP attachment binding; a later seamless change prepares a second
  quarantined attachment and activates it only after durable Commit.
- Good: restart restores a durable preferred Model, persists the replayed local
  state, then a no-op requested config CAS succeeds against the same baseline.
- Good: initial background materialization publishes `Ready` with `event = None`;
  the selected session applies it using the event's required `session_id` and
  leaves Preparing without a refetch.
- Good: initial configuration replay fails before Commit; the API returns
  `FailedUsingPrevious` plus the original actionable code without converting
  the state into `session_runtime_selection_uninitialized`.
- Base: setting the already effective selection with no current intent returns
  Ready without spawning a process or creating a native session.
- Base: retrying that same selection from `FailedUsingPrevious` revalidates the
  current attachment (or restores it) before returning Ready.
- Base: changing the runtime while the initial switch is still preparing is
  accepted, supersedes the first target, and becomes Ready from the newer
  intent; the null effective selection of that window is projected, not
  reported as `session_runtime_selection_uninitialized`.
- Bad: treating a null `effective_runtime_selection` as an uninitialized
  session while the initial switch is preparing. A new-session startup then
  surfaces a selection error even though the session becomes Ready.
- Bad: manager calls `session/new`, then tries to backfill desired/effective
  selection and the switch journal from the returned attachment.
- Bad: terminal creation permission completes but active-work probe ignores the
  terminal because only pending terminal-create requests are counted.
- Bad: UI code derives event identity from `event?.session_id`, drops a valid
  projection-less Ready event, and leaves the session permanently Preparing.

### 6. Tests Required

- DB tests assert initial desired selection plus `Requested` switch insertion
  is atomic/idempotent, requires an empty revision-0 session, has a null source,
  and creates no current binding before the driver runs.
- DB and selection-service tests assert initial failure keeps durable desired,
  leaves durable effective/current null, projects the original actionable
  error, and recovers the pre-fix cleared-desired shape from the same-revision
  switch journal.
- Selection service tests cover Requested/Waiting/Preparing/terminal mapping,
  initial crash recovery, broadcast recovery, latest-revision convergence,
  cancellation separation, timeout fallback, a deferred driver retry after a
  temporary lease conflict, and failed same-selection retry without changing
  the side-effect-free Ready no-op.
- DB and ACP lifecycle tests cover exact-fence recovery from
  `FailedUsingPrevious`, including both an existing attachment and a restored
  attachment; stale binding/generation or divergent selection stays failed.
- ACP runtime-switch tests cover an Agent that reports qualified model ids:
  initial configuration reaches Ready, outbound mutation uses the qualified
  wire id, and the committed binding retains the provider-neutral product id.
- Mock ACP tests assert the durable initial switch/journal exists before the
  first spawn or `session/new`, Prepared event quarantine, post-activation
  current routing, exactly-once recovery, live config persistence, and startup
  config-baseline CAS.
- Terminal tests assert create makes the probe active; successful kill,
  release and wait each clear it; detach clears remaining ownership.
- Core serde and shared UI tests assert top-level `sessionId` is present,
  `event = null` Ready updates apply to the selected session, and another
  session's event is ignored without a Timeline recovery refresh.
- `pnpm check:rust` and `cargo check -p vibex-desktop --locked` must pass.

### 7. Wrong vs Correct

#### Wrong

```rust
let attachment = provider.create_session(request).await?;
repository.backfill_runtime_state_after_external_create(&attachment)?;
```

#### Correct

```rust
let switch = repository.enqueue_initial_runtime_switch(session, desired)?;
let outcome = coordinator.drive_switch(&switch.switch_id).await?;
if outcome.status != RuntimeSwitchStatus::Committed {
    let state = AgentSessionRuntimeRepository::get_runtime_state(conn, session)?.unwrap();
    assert!(state.desired_runtime_selection.is_some());
    assert!(state.effective_runtime_selection.is_none());
}

if selected_session_id == event.session_id {
    runtime_selection.resolve(event.state);
}
```

The first form leaves an unjournaled external session if the process crashes
between the two lines. The second makes recovery possible before any external
side effect. Runtime-selection consumers must likewise use the required
top-level identity rather than `event.event?.session_id`.

## Scenario: Authentication-Source-Aware Runtime Switch

### 1. Scope / Trigger

- Trigger: one logical session changes between a `ProviderProfile`, an Agent's
  default authenticated account (`AgentAccount`), and a reusable `ModelRoute`,
  changes back, or selects another Agent while preserving its authoritative
  Timeline.
- The existing reserve/prepare/commit/activate coordinator remains the only
  switch path. Authentication source is part of target identity and never an
  in-process credential mutation during an active turn.

### 2. Signatures

```text
SessionRuntimeSelection {
  agent_id,
  auth_source: ProviderProfile { provider_profile_id }
             | AgentAccount { auth_context_id }
             | ModelRoute { model_route_id },
  model: Explicit { model_id } | AgentDefault,
  reasoning_effort?, mode_id?, config_values
}

ResolvedRuntimeSelection {
  adapter_id, auth_source_revision, session_config?
}

RuntimeSwitchRequest {
  session_id, idempotency_key, expected_revision,
  expected_current_binding_id?, desired_selection_revision,
  target_adapter_id, target_auth_source_revision,
  target_selection, requested_policy, active_work_policy,
  requested_session_config?
}

RuntimeBinding {
  ..., auth_source, auth_source_revision,
  native_state_home_id, process_spawn_fingerprint,
  restore_compatibility_key, activation_generation
}
```

`RuntimeAuthSource::ModelRoute { model_route_id }` (`crates/core/src/runtime.rs`,
persisted via migration 76) represents a reusable route that acts as one
selectable model: the session names the route rather than an individual
Provider Profile, and the route decides which of its members answers so member
failover does not move the session selection.

### 3. Contracts

- Resolution validates the selected source belongs to the selected Agent and
  returns its current revision before the durable switch is enqueued. A
  `ProviderProfile` source uses its Profile revision; an `AgentAccount`
  requires an `Authenticated` context and no active authentication operation;
  a `ModelRoute` validates the route binding and uses the route revision.
- `target_auth_source` and `target_auth_source_revision` are persisted in the
  switch row before any process/session side effect. The prepared binding must
  carry the exact same source and revision or preparation/commit fails closed.
- A durable binding keeps the auth-source revision it committed with, so any
  later Profile write, route revision change, or Agent-account relogin makes it
  stale. A stale binding is never rebuilt in place: the ACP backend reports
  `runtime_auth_source_revision_stale`, and the runtime lifecycle service hands
  the session to this service, which drives a durable switch for the effective
  selection and then materializes the replacement once. Legacy Provider
  bindings with revision `0` keep their lenient handling, because the launch
  path resolves their revision from the Profile.
- Provider and route launches retain Provider/gateway projection and isolated
  state-home behavior. Agent-account launches use the Agent default state home,
  omit Provider projection, and unset the Registry-declared credential/provider
  environment keys. Login and model discovery derive the account catalog
  identity from the same resource-free launch context: the catalog fingerprint
  excludes session-scoped MCP servers (including the delegation bridge) and
  skills, because discovery runs before any session exists. Session launch keeps
  its own fingerprint, which does include those resources, for process reuse;
  the catalog lookup must use the resource-free identity and never the launch
  fingerprint, or every explicit-model Agent-account session fails with
  `agent_auth_model_catalog_unavailable`.
- The catalog identity also excludes runtime-only launch inputs: the presence of
  a terminal host and resolved `ProcessEnvironment` values. They remain in the
  process fingerprint (a change may restart the Agent), but a catalog must not
  miss because the next launch ran under a different shell or a headless start.
- A launch-identity change (managed Adapter update or application upgrade) is
  served by the newest complete, usable catalog for the same context revision
  while the background refresh re-discovers it. The exact fingerprint wins
  whenever it exists. A refresh that discovers no Models must borrow the
  previous usable Models and stay marked incomplete, so it cannot erase a
  working selection or freeze the catalog before the Adapter is ready. One
  Agent's failed discovery must not abort the refresh of the others.
- `AgentDefault` omits a model override. Config convergence accepts a missing
  explicit model only for this semantic variant; a later Agent-reported model
  is effective evidence, not a rewrite of desired selection.
- Restore compatibility includes Agent, ACP adapter compatibility, auth-source
  kind/id/revision, native state-home identity, runtime fingerprint, workspace,
  and native-session encoding. Different source kinds or a relogin revision are
  incompatible unless an Agent-specific descriptor explicitly proves safety.
- Switching across `ProviderProfile`, `AgentAccount`, and `ModelRoute` uses
  restart-and-resume only when the exact restore key proves compatibility;
  otherwise it creates a quarantined fresh target and Context Bridge before
  Commit. Returning to a historical source may reuse only a binding with the
  same current revision.
- Desired changes immediately and remains durable. Effective selection/current
  binding change only in the coordinator's atomic Commit. Any source, model,
  verification, restore, bridge, or config failure keeps the old effective
  binding and exposes an actionable failure; it never chooses another source.
- Active turn, permission, Agent terminal, and background work follow the same
  Wait/Reject/Cancel policy already defined by the coordinator. A source change
  never mutates credentials inside the running process.
- Startup reconciliation revalidates the target source revision before
  continuing Prepared/Committing work. A revision mismatch supersedes/fails the
  stale intent and never activates its process.
- A structured authentication-required error for the current Agent-account
  binding invalidates that exact context revision and closes account processes.
  Sessions retain desired/effective audit history and require explicit relogin
  and retry; Provider sources are not selected implicitly.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Source id belongs to another Agent | `agent_auth_context_agent_mismatch` or `provider_profile_route_mismatch`; zero switch side effects. |
| Account context is not authenticated | `agent_authentication_required`; source remains current. |
| Authentication operation is active | `agent_authentication_operation_in_progress`; do not resolve an intermediate revision. |
| Source revision changes after resolve | revision conflict/superseded switch; prepared target never commits. |
| Explicit account model is not in current snapshot | `agent_auth_model_no_longer_available`; old effective binding remains. |
| `AgentDefault` is selected | omit model override; do not serialize `default` as a provider model. |
| Prepared binding source/revision differs from intent | `runtime_switch_prepared_binding_mismatch`; fail closed. |
| Materialization finds a binding older than its auth source revision | `runtime_auth_source_revision_stale`; drive a durable switch for the effective selection, then materialize the replacement. |
| Restore candidate uses another source/revision/home | mark incompatible and use fresh-and-bridge when policy permits. |
| Authentication expires during a turn | invalidate the exact account revision, fail the turn safely, and never auto-fallback. |
| App restarts with stale pending account revision | reconciliation re-resolves/revalidates; do not activate stale credentials. |

### 5. Good / Base / Bad Cases

- Good: a Provider-backed session selects the verified Codex default account,
  waits for the current turn, prepares a fresh account process, bridges missing
  Timeline context, commits, then later returns to the unchanged Provider
  binding.
- Good: a session selects `ModelRoute { model_route_id }`; member failover
  within the route serves the next turn without triggering a runtime switch or
  mutating the session's desired/effective selection.
- Good: account revision changes while a target is Prepared; Commit is rejected,
  the Provider source stays effective, and the user sees a relogin/retry action.
- Base: the account has no model catalog, so `AgentDefault` prepares and commits
  with no model mutation while the Agent may report an effective model later.
- Bad: reuse a process pool keyed only by Agent id, restore a native session
  created under another source revision, or update effective selection before
  the target has converged.
- Bad: automatically switch to a Provider after account authentication fails;
  that changes billing, organization, and data-routing boundaries without user
  consent.

### 6. Tests Required

- Resolver tests cover `ProviderProfile`, `AgentAccount`, and `ModelRoute`
  revision lookup, Agent/source mismatch, active authentication operations, and
  `AgentDefault` config shape. They also install the session-scoped delegation
  MCP server and assert the account catalog lookup still matches, proving
  session resources never leak into the catalog identity.
- Repository tests cover source kind/id/revision round trips across all three
  variants, legacy Provider backfill, nullable legacy Profile columns, and
  source/revision commit fences.
- Coordinator tests cover switch directions across sources, cross-Agent
  accounts, historical return, revision changes before Commit, active-work
  wait, failure rollback, caller drop, and startup reconciliation.
- ACP tests assert Provider projection is present only for Provider/route
  sources, Registry env unsets are present only for Agent accounts, and process
  reuse keys include source kind/id/revision. They also assert a binding whose
  Profile revision moved is reported as stale, and that materializing it
  replaces the binding through a committed switch at the current revision
  instead of failing the restore identity check.
- Message/Timeline tests assert the next prompt reaches only the committed
  binding and attribution remains attached to the source that executed each
  historical turn.
- Usage tests assert the same source/revision fence reaches execution facts and
  that `AgentAccount` and `ModelRoute` facts are not attributed to a synthetic
  Provider Profile.

### 7. Wrong vs Correct

#### Wrong

```text
current_process.env = account_credentials
effective.provider_profile_id = synthetic_profile
send_next_prompt()
```

#### Correct

```text
resolve (auth_source, revision)
  -> persist desired + switch intent
  -> wait for active work
  -> prepare exact-source process/session in quarantine
  -> revalidate source revision and requested config
  -> atomically commit effective binding
  -> activate target and retire/warm the old source
```
