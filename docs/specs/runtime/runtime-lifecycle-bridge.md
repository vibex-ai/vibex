# Runtime Lifecycle And Context Bridge

For transactional runtime switching, desired/effective selection, and
authentication-source switching, see
[Durable Runtime Switch Coordinator](./runtime-switch.md).

## Scenario: Incremental Context Bridge Prepare And Historical Resume

### 1. Scope / Trigger

- Trigger: an ACP restart switch creates a fresh native session or resumes a
  compatible current/historical native session while preserving one Logical
  Session Timeline.
- `crates/agent` owns deterministic bridge construction, `crates/db` owns the
  durable sequence window and apply transaction, and ACP owns restore-candidate
  selection plus cursor inheritance.

### 2. Signatures

```text
runtime_context_bridges(
  switch_id, session_id, target_binding_id,
  from_context_sequence, from_summary_sequence,
  prepare_sequence, summary_sequence, bridge_version,
  content_fingerprint, applied_submission_id,
  applied_context_sequence, created_at_ms, applied_at_ms
)

ContextBridgeRepository::{
  prepare, get_by_switch, get_pending_for_binding, record_successful_turn
}
ContextBridgeService::{prepare_for_switch, pending_for_turn, record_successful_turn}
SwitchTargetExecutor::build_context_delta(intent, prepared_attachment)
```

### 3. Contracts

- Both `RestartAndResume` and `RestartFreshAndBridge` call
  `build_context_delta` after the target binding is durably Preparing and while
  prompt admission is closed. `LiveMutation` creates no bridge attempt.
- The immutable window is
  `(target.last_context_sequence, prepare_sequence]`. Reconcile must insert or
  verify the same switch-scoped row; it must not widen the window. An empty
  Timeline delta needs no row. A non-empty delta filtered to no prompt content
  still keeps metadata so a later completed turn can consume the window.
- SQLite stores only sequence/version/fingerprint/apply metadata. It never
  stores the rendered bridge, Timeline payloads, prompts, native ids, secrets,
  file contents, or terminal output. The fingerprint is lowercase SHA-256 over
  the versioned canonical sanitized projection.
- Restore prefers an exact-compatible or explicitly probeable ACP source.
  Otherwise it selects an Inactive binding with exact Agent/auth source/Adapter,
  ACP transport, state-home, adapter-compatibility and resume identities. A
  newly reserved target binding keeps its own id/generation and copies the
  selected origin's `last_context_sequence`, `last_summary_sequence`, and
  `context_bridge_version`.
- AboutToSend restore recovery must copy the same three cursors when rebuilding
  a missing target binding from confirmed native evidence. `ForceFreshSession`
  never selects a historical binding and starts its target cursors at zero.
- Bridge versions and all cursors are monotonic. Preparing or applying a bridge
  older than the binding version fails closed. A completed retry with no
  pending bridge and no larger sequence performs no binding UPDATE.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Cursor is ahead of Timeline | `context_bridge_timeline_regressed`; no attempt. |
| Invalid sequence/version/fingerprint | `context_bridge_prepare_invalid`; no row. |
| Switch/target/cursor mismatch | `context_bridge_switch_mismatch` or `context_bridge_binding_mismatch`. |
| Same switch has different immutable metadata | `context_bridge_prepare_conflict`; keep the first row. |
| Bridge version would move backwards | `context_bridge_version_regressed`; no prompt/apply. |
| Rebuilt projection differs from fingerprint | `context_bridge_snapshot_changed`; no prompt/apply. |
| No compatible current/historical restore origin | use fresh-and-bridge unless policy requires another result. |

### 5. Good/Base/Bad Cases

- Good: A -> B -> A restores A's native session into a new target binding,
  inherits A's cursors, and prepares only the B-era Timeline delta.
- Good: startup confirms a restore side effect before the target binding was
  written, rebuilds that binding, and inherits the same historical cursors.
- Base: fresh target with no Timeline delta commits without a bridge row.
- Bad: select a Native-transport source as an ACP probe candidate, copy the
  source binding id into the target, or reset bridge cursors during recovery.
- Bad: persist rendered continuity text to make restart recovery convenient.

### 6. Tests Required

- DB migration tests assert metadata-only columns, prepare
  idempotency/conflict, version monotonicity, current binding/generation fences,
  atomic apply/audit, rollback, and zero-write completed retry.
- Coordinator/ACP tests cover fresh and resume through the shared hook,
  ForceFresh bypass, incompatible-source historical selection, cursor
  inheritance, A -> B -> A missing-window behavior, and recovery inheritance.
- Run `cargo test -p vibex-core -p vibex-db -p vibex-agent -p vibex-agent-acp`,
  workspace checks, fmt, and clippy.

### 7. Wrong vs Correct

#### Wrong

```text
restore newest process -> set target cursors to zero
serialize full Timeline into runtime_context_bridges.prompt_text
```

#### Correct

```text
select exact restore origin
  -> create new prepared target fence
  -> inherit origin cursors
  -> snapshot missing Timeline window
  -> store only versioned fingerprint metadata
  -> Commit target
```

## Scenario: Runtime Snapshot, Lease, Idle Sweep And Warm Cache

### 1. Scope / Trigger

- Trigger: Desktop, Remote, a durable submission worker, or a runtime switch
  needs to observe, materialize, protect, or reclaim an in-memory ACP process
  or exact session attachment.
- `RuntimeLifecycleService` owns provider-neutral leases and reconnect cursors.
  ACP registries remain the only owners of process and attachment resources;
  SQLite remains authoritative for the current binding and activation
  generation.

### 2. Signatures

```rust
trait RuntimeLifecycleBackend {
    fn snapshot(session_id) -> RuntimeBackendSnapshot;
    fn process_snapshot(process_id) -> RuntimeProcessSnapshot;
    fn touch(target, now_ms);
    async fn materialize_owner(session_id) -> RuntimeBackendSnapshot;
    async fn sweep(now_ms, protected_targets) -> RuntimeSweepReport;
}

RuntimeLifecycleService::{
    snapshot, process_snapshot, events,
    attach, detach, materialize_internal, acquire_internal,
    sweep_once, start(tokio_runtime_handle), stop,
}

AgentSessionRuntimeRepository::advance_current_activation_generation(
    conn, session_id, binding_id, expected_generation,
) -> next_generation
```

Remote v2 request variants:

```text
get_runtime_snapshot | get_runtime_process_snapshot | get_runtime_events
attach_runtime | detach_runtime
```

### 3. Contracts

- Public snapshots contain bounded provider-neutral state only. They use
  binding id, process id and activation generation as the public fence and
  never expose native session ids, raw commands/env, full fingerprints or
  provider payloads.
- Each service start creates a new `RuntimeStreamId`. Snapshot reads the
  current sequence before backend state so it may cause a harmless replay but
  cannot return old state with a cursor that skips a newer event. Catch-up
  advances only through the last returned page; stream mismatch, ring lag or
  a future sequence sets `reset_required=true` and returns no partial events.
- Client leases are keyed by session, holder scope, client id and role.
  `Owner` and `Viewer` are the only public roles; `BackgroundWorker` and
  `SwitchPreparation` are RAII internal guards. Repeating attach renews the
  same lease, role replacement removes the old role, and Remote holder scope
  includes authenticated device id.
- Default heartbeat/TTL is 30/90 seconds. Every successful lease acquire or
  renew touches its exact attachment/process target. Runtime resource guards
  are separate from durable runtime-switch worker leases: the DB lease owns
  orchestration, while the resource guard prevents sweep.
- Viewer attach never materializes. Owner/background work repairs a missing or
  crashed durable current binding lazily. Rebuild order is immutable:
  create a quarantined Prepared attachment at `durable_generation + 1`, CAS
  both session and current binding generations in one transaction, persist
  required config replay, then activate the exact fence. Prepare failure does
  not advance SQLite; later failure cleans only that prepared fence.
- A committed switch source becomes Inactive warm state instead of being
  detached immediately. Defaults are two warm attachments per logical session,
  five-minute attachment idle, eight reusable zero-attachment processes and
  two-minute process idle. The reusable process remains Ready after its last
  attachment detaches; dedicated and non-Ready processes are not warm entries.
- Sweep enumeration is only a candidate hint. Attachment claim must re-check
  under the registry lock: exact fence, Committed/current or Inactive state,
  latest `last_used_at`, active turn, pending permission/terminal-create,
  active terminal, background work, protected process/attachment lease and
  Ready process evidence. A changed oldest quota candidate aborts that LRU
  pass and is recomputed on the next sweep.
- Process claim atomically re-checks Ready status, zero attachments, zero
  pending requests/host callbacks, no process lease, latest use time and exact
  instance before shutdown. Stale processes reject new attachments and may
  drain immediately once every active-work and lease gate clears.
- `DesktopRuntime` builds one `RuntimeLifecycleService` instance shared across
  GPUI, durable message submission, and Remote, starts it once during
  `DesktopRuntime` startup with its explicit Tokio runtime handle, and awaits
  `stop()` during `DesktopRuntime` shutdown before runtime teardown. Because
  synchronous startup callbacks may not enter an ambient Tokio reactor,
  lifecycle startup must schedule through the supplied handle instead of
  calling bare `tokio::spawn`.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Zero/invalid lifecycle durations or limits | `runtime_lifecycle_config_invalid` or `acp_runtime_lifecycle_limits_invalid`; no worker starts. |
| Client requests an internal role | `runtime_lease_internal_role_forbidden`; zero backend call. |
| Internal API receives Owner/Viewer | `runtime_lease_internal_role_invalid`; no guard. |
| Empty/oversized holder scope | `runtime_client_scope_invalid`; no lease. |
| Service is stopping | `runtime_lifecycle_stopping`; no materialize or acquire. |
| Lifecycle starts from a synchronous host callback | Schedule the sweep with the supplied Tokio handle; do not require an ambient reactor. |
| Cursor epoch mismatch, lag or future sequence | empty batch with `reset_required=true`; caller refetches snapshot. |
| Viewer has no existing Ready/Inactive attachment | `NotMaterialized`, no lease and no spawn. |
| Prepared generation CAS loses | clean only the losing prepared fence; durable winner remains current. |
| Binding row is not the current session binding during generation CAS | transaction rolls back both generation updates. |
| Candidate fence/state/timestamp/process evidence changed | claim returns no-op; replacement remains routable. |
| Process is Crashed/Closing/Closed | never retain it as a warm reusable process. |

### 5. Good/Base/Bad Cases

- Good: a Viewer expires while an Owner remains; only the Viewer count drops
  and the exact runtime stays protected.
- Good: three idle attachments with limit two evict the oldest Inactive fence,
  preserve current, and leave their shared process alive with two attachments.
- Good: a stale reusable process drains its safe attachments, then one atomic
  process claim shuts it down; a late old event cannot target a replacement.
- Good: `DesktopRuntime` passes its explicit Tokio runtime handle and the
  lifecycle sweep starts without entering an ambient Tokio context.
- Base: the last attachment leaves a Current reusable process with
  `attached_session_count=0`; process idle/LRU policy decides when to stop it.
- Bad: increment SQLite generation before Prepared exists, treat a DB worker
  lease as a process lease, kill a pooled process when one session detaches, or
  close a candidate using timestamps read before an external await.

### 6. Tests Required

- Core/DB: opaque runtime ids and serde shapes; bounded snapshot projection;
  current-generation CAS success, stale conflict and transaction rollback.
- Agent: Owner/Viewer materialization, idempotent heartbeat/touch, role and
  device scope replacement, expiry, internal guard drop, paged catch-up, ring
  lag reset, stop/restart stream epoch, and startup from a synchronous thread
  with an explicit Tokio runtime handle.
- ACP: snapshot bounds/redaction, Prepared-before-CAS materialization, prepare
  failure generation stability, exact idle claim after touch, all active-work
  gates, stable LRU quota, process lease protection, reusable warm process,
  stale drain, crash/replacement and SwitchPreparation guard cleanup.
- Remote: ReadOnly Viewer, denied ReadOnly Owner, internal-role rejection
  before backend, FullControl Owner, and device-scoped detach.
- Final gates: `cargo test -p vibex-agent-acp --lib`,
  `cargo test -p vibex-remote --lib`, `cargo check --workspace --all-targets`,
  and `pnpm check`.

### 7. Wrong vs Correct

#### Wrong

```text
increment durable generation
  -> restore native session directly as current
  -> detach old attachment

list idle candidates
  -> await cleanup
  -> kill candidate process without exact recheck

DesktopRuntime synchronous startup
  -> lifecycle start calls bare tokio::spawn
  -> panic because no ambient reactor is entered
```

#### Correct

```text
prepare exact generation in quarantine
  -> transactionally CAS session + binding generation
  -> persist config replay
  -> activate exact fence
  -> retain source as Inactive warm state

list candidate hints
  -> atomically recheck fence/state/latest touch/active work/leases
  -> remove routes before await
  -> detach attachment reservation
  -> atomically claim zero-attachment process before shutdown

DesktopRuntime startup
  -> pass DesktopRuntime's explicit Tokio runtime handle to lifecycle start
  -> schedule the sweep through the explicit handle
```
