# Automation, Scheduled Tasks, and Local History Import

This document defines the durable storage and runtime contracts for scheduled
Agent tasks, attention and audit projections, automation graphs, and read-only
local Agent history import.

Related specifications:
- Architecture baseline: [baseline.md](../../architecture/baseline.md)
- Agent session protocol: [agent-session-protocol.md](./agent-session-protocol.md)
- Provider configuration & management CAS: [provider-config.md](./provider-config.md)

## Scenario: Scheduled Task Contract Storage

### 1. Scope / Trigger

- Scope: provider-neutral scheduled/background Agent task persistence across
  `crates/core` and `crates/db`.
- The storage layer owns durable task lifecycle, next-run metadata, and run
  history. Runtime/UI layers must call repository helpers instead of mutating
  scheduled-task rows directly.

### 2. Signatures

Core DTOs in `crates/core`:

```text
ScheduledTaskId -> "scheduled_task_<uuid>"
ScheduledTaskRunId -> "scheduled_run_<uuid>"
ScheduledTaskSchedule -> { type: one_shot|interval|daily, data: ... }
ScheduledTaskCreateRequest -> ScheduledTask
ScheduledTaskUpdateRequest -> ScheduledTask
ScheduledTaskRunCreateRequest -> ScheduledTaskRun
ScheduledTaskRunUpdateRequest -> ScheduledTaskRun
ScheduledTaskRunListRequest -> Vec<ScheduledTaskRun>
```

SQLite schema in `crates/db`:

```text
scheduled_tasks(
  scheduled_task_id, title, prompt, project_id, workspace_id, workspace_root,
  workspace_mode, provider_kind, provider_profile_id, schedule_json, status,
  safety_json, next_run_at_ms, created_at_ms, updated_at_ms, deleted_at_ms
)

scheduled_task_runs(
  scheduled_task_run_id, scheduled_task_id, status, trigger, session_id,
  due_at_ms, started_at_ms, ended_at_ms, attempt, error_code, error_message,
  redacted_diagnostics_json, created_at_ms, updated_at_ms
)
```

Repository surface:

```text
ScheduledTaskRepository::create/get/list/update/pause/resume/soft_delete
ScheduledTaskRepository::create_run/update_run/list_runs
```

### 3. Contracts

- Schedules are intentionally limited to one-shot `runAtMs`, interval
  `everySeconds/startAtMs/endAtMs?`, and daily
  `localTimeMinutes/timezone/startAtMs/endAtMs?`.
- `schedule_json`, `safety_json`, and `redacted_diagnostics_json` must be JSON
  serialized from typed `crates/core` contracts only.
- Scheduled task contracts must not store provider-native task ids, native
  thread ids, resume tokens, raw provider payloads, secrets, or unredacted
  diagnostics.
- Run records may reference a Vibex `session_id` after a scheduler creates an
  Agent session, but the scheduled-task contract remains provider-neutral.
- Repository methods own timestamps, default safety, lifecycle status changes,
  soft-delete semantics, and bounded failure diagnostics.
- Cross-layer update requests must use explicit clear flags such as
  `clearNextRunAtMs` or `clearErrorCode` instead of nested nullable values,
  because JSON/serde wire boundaries cannot reliably distinguish Rust
  `Option<Option<T>>` between omitted, `null`, and explicit clear semantics.

### 4. Validation & Error Matrix

- Missing task id in repository update/delete -> `storage/scheduled_task_not_found`.
- Missing run id in repository update -> `storage/scheduled_task_run_not_found`.
- Invalid stored id, enum, or typed JSON -> `storage/*_decode_failed`.
- SQLite insert/update/list failure -> stable `storage/scheduled_task_*` or
  `storage/scheduled_task_run_*` code with redacted diagnostics.
- Oversized run error code/message/diagnostic strings -> repository truncates
  before storage.
- Runtime due-task claiming, prompt execution, notification emission, and audit
  fan-out are out of scope for this storage contract.

### 5. Good/Base/Bad Cases

- Good: a client creates a daily task through canonical `crates/core` protocol
  DTOs; repository stores typed schedule/safety JSON and later returns the same
  shape.
- Base: scheduler runtime creates a run with `trigger=scheduler`, updates it to
  `succeeded`, and links the created Vibex Agent `session_id`.
- Base: failed run stores bounded `error_code`, `error_message`, and
  `RedactedDiagnostic` entries only.
- Bad: runtime writes `scheduled_tasks.status` directly, bypassing repository
  timestamp and soft-delete behavior.
- Bad: a scheduled task stores a Codex thread id, Claude resume token, raw ACP
  payload, terminal output, or provider auth material.

### 6. Tests Required

- Core serde tests assert schedule `type/data` shape, camelCase struct fields,
  snake_case enum variants, and string id serialization.
- Core serde tests fail on protocol shape drift.
- Migration test applies schema version containing `scheduled_tasks` and
  `scheduled_task_runs`.
- Repository lifecycle test covers create/get/list/update/pause/resume and
  soft-delete exclusion/inclusion.
- Run history test covers create/update/list, optional session id, bounded
  diagnostics, and clearing error fields through explicit clear flags.

### 7. Wrong vs Correct

#### Wrong

```rust
pub struct ScheduledTaskRunUpdateRequest {
    pub error_code: Option<Option<String>>,
}
```

Double-nested `Option<Option<T>>` collapses ambiguously across JSON/serde
boundaries; callers cannot reliably express "leave unchanged" vs "clear this
field".

#### Correct

```rust
pub struct ScheduledTaskRunUpdateRequest {
    pub error_code: Option<String>,
    pub clear_error_code: bool,
}
```

Exposing both `errorCode` and `clearErrorCode` lets every caller unambiguously
distinguish setting a value, clearing a value, and leaving the value unchanged.

## Scenario: Scheduled Task Runtime

### 1. Scope / Trigger

- Scope: local scheduled-task runner executing persisted scheduled prompts
  through Vibex Agent sessions.
- The runner belongs in the provider-neutral Agent runtime boundary. It must
  not call Codex, Claude, ACP, or other provider SDKs directly.

### 2. Signatures

Runtime API in `crates/agent`:

```text
ScheduledTaskRunner::new(&AgentManager)
ScheduledTaskRunner::tick(now_ms) -> ScheduledTaskTickResult
ScheduledTaskRunner::recover_stale_runs(now_ms) -> Vec<ScheduledTaskRun>
next_run_after(schedule, completed_due_at_ms, completed_at_ms) -> Option<i64>
```

DB repository helpers:

```text
ScheduledTaskRepository::list_due(conn, now_ms, limit)
ScheduledTaskRepository::claim_due(conn, task_id, now_ms)
ScheduledTaskRepository::mark_task_after_run(conn, task_id, status, next_run_at_ms, now_ms)
ScheduledTaskRepository::list_stale_running_runs(conn, before_ms, limit)
```

### 3. Contracts

- `tick(now_ms)` is explicit and test-driven. It must not spawn a background
  thread, start a timer, or depend on wall-clock time internally.
- Due tasks are active, non-deleted scheduled tasks with
  `next_run_at_ms <= now_ms`.
- Claiming a task creates a `running` run and clears `next_run_at_ms` before
  provider execution, so repeated ticks do not duplicate local one-shot work.
- Execution uses `AgentManager::create_session` followed by
  `AgentManager::send_message`. The scheduled task run stores only the Vibex
  `session_id`, not provider-native ids.
- If `send_message` leaves the session in `needs_input`, the scheduled run is
  recorded as skipped or failed with a bounded permission/input diagnostic. The
  scheduler must not auto-approve permissions.
- One-shot schedules clear `next_run_at_ms` and pause after a run. Interval and
  daily schedules compute the next due timestamp through a pure function.
- Stale `running` runs are recovered to a non-running status and task state is
  advanced or paused according to the schedule.

### 4. Validation & Error Matrix

- No registered provider -> `capability/provider_unregistered`, stored on the
  run as a failed scheduled execution.
- Provider turn failure -> provider error code/message copied into the run with
  redacted diagnostics only.
- Permission required / `needs_input` -> skipped or failed run with
  `scheduler/permission_required`; session may remain `needs_input` for user
  review.
- Unsupported daily timezone -> `validation/scheduler/unsupported_timezone`;
  task is paused rather than repeatedly retried in a tight loop.
- Stale running run -> failed run with `scheduler/recovered_stale_run`.

### 5. Good/Base/Bad Cases

- Good: a one-shot mock scheduled task creates one Vibex session, sends the
  stored prompt, records one succeeded run, and no repeated tick duplicates it.
- Base: an interval task advances `next_run_at_ms` after success or failure so
  the scheduler does not immediately rerun the same due timestamp.
- Base: a permission-requesting mock prompt records a skipped scheduled run and
  leaves the session in `needs_input`.
- Bad: scheduler calls an ACP Adapter/runtime directly instead of creating and
  sending through the durable Logical Session services.
- Bad: scheduler stores Claude/Codex native ids or raw provider payloads in the
  scheduled task/run tables.

### 6. Tests Required

- Pure next-run tests for one-shot, interval, daily, and unsupported timezone.
- DB tests for due listing, claim dedupe, task post-run update, and stale
  running run listing.
- Agent tests using `MockAgentProvider` for one-shot success, repeated tick
  dedupe, interval next-run update, provider failure, permission skip, and
  stale recovery.
- Default checks must not start real Codex, Claude, OpenCode, or ACP processes.

### 7. Wrong vs Correct

#### Wrong

```rust
provider.send_turn(native_handle, scheduled_task.prompt).await?;
```

This bypasses Vibex session creation, timeline persistence, durable runtime
selection/binding, and permission semantics.

#### Correct

```rust
let session = manager.create_session(request).await?;
manager.send_message(SendAgentMessageRequest {
    session_id: session.id,
    text: scheduled_task.prompt,
    attachments: Vec::new(),
    correlation_id: None,
}).await?;
```

The scheduled run goes through the same provider-neutral Agent boundary as a
manual user turn.

## Scenario: Scheduled Task Attention And Audit Projection

### 1. Scope / Trigger

- Scope: local visibility and accountability projections for scheduled task runs
  without duplicating run storage or adding OS notifications.
- This is a cross-layer Rust contract: `crates/core` DTOs, `crates/db`
  repository projections, `crates/desktop-runtime/src/management.rs` facade
  methods, and desktop workbench badges must agree on the same bounded evidence
  shape.

### 2. Signatures

Core DTOs in `crates/core`:

```text
ScheduledTaskAttentionListRequest -> { workspace_id?, limit? }
ScheduledTaskAttentionSummary -> task id/title, run id, workspace, provider,
  trigger, status, attention kind, session id?, error code/message?, created_at_ms
ScheduledTaskAuditListRequest -> { workspace_id?, status?, limit? }
ScheduledTaskAuditRecord -> audit id, task id/title, run id, workspace,
  provider, trigger, outcome, status, session id?, bounded error/diagnostics,
  created_at_ms
```

Repository and desktop runtime management surface (`crates/db`,
`crates/desktop-runtime/src/management.rs`):

```text
ScheduledTaskRepository::list_attention(...) -> Vec<ScheduledTaskAttentionSummary>
ScheduledTaskRepository::list_audit(...) -> Vec<ScheduledTaskAuditRecord>
ScheduledHandle::list_attention(...) -> Vec<ScheduledTaskAttentionSummary>
ScheduledHandle::list_audit(...) -> Vec<ScheduledTaskAuditRecord>
```

### 3. Contracts

- Run history remains authoritative. Attention and audit rows are projections
  from `scheduled_task_runs JOIN scheduled_tasks`, not a second source of truth.
- Attention and audit projections do not add a separate persistent scheduled
  audit table because `ScheduledTaskRun` already contains the required bounded
  evidence.
- Projection queries may read task title, workspace id/root, provider kind,
  provider profile id, run id/status/trigger/session id, bounded error fields,
  redacted diagnostics, and timestamps.
- Projection queries must not read or return `scheduled_tasks.prompt`,
  provider-native ids, native provider payloads, terminal output, env values,
  file contents, tokens, raw Git diffs, or unbounded diagnostics.
- `scheduler/permission_required` maps to
  `attentionKind=permission_required` and
  `outcome=permission_required`; the UI should label it as needing user review,
  not as an auto-approved run.
- `scheduler/recovered_stale_run` maps to recovered stale-run attention/audit
  outcome so restart recovery is visible.

### 4. Validation & Error Matrix

- Missing workspace filter -> list across workspaces, still bounded by limit.
- Stored enum/id/JSON decode failure -> `storage/scheduled_task_*_decode_failed`.
- Permission-required scheduled run -> skipped/needs-attention projection; no
  scheduled path may silently approve the provider or Vibex permission request.
- Test/offline fixture mode -> must generate the same projection shapes without
  starting real Claude, Codex, OpenCode, ACP, or provider-native schedulers.

### 5. Good/Base/Bad Cases

- Good: Workbench Scheduled tab shows an attention count before the user opens
  per-task run history, and Scheduled Tasks panel distinguishes
  permission-required from generic failure.
- Base: Audit projection includes a succeeded run and a skipped
  permission-required run for the same task, both referencing run ids.
- Bad: An audit DTO includes the scheduled prompt body, native Codex/Claude
  ids, ACP raw payloads, terminal output, token/env values, or copied provider
  logs.

### 6. Tests Required

- Core serialization test for audit DTO camelCase shape and absence of prompt.
- DB test for attention filtering, permission-required classification, bounded
  diagnostic projection, and workspace/status filters.
- Run core protocol tests after DTO changes.
- `cargo check -p vibex-desktop-runtime -p vibex-desktop` and desktop tests
  after facade or UI projection changes.

### 7. Wrong vs Correct

#### Wrong

```rust
SELECT t.prompt, r.redacted_diagnostics_json
FROM scheduled_task_runs r
JOIN scheduled_tasks t ON t.scheduled_task_id = r.scheduled_task_id
```

This leaks scheduled prompt text into an audit surface that should only contain
bounded evidence and identifiers.

#### Correct

```rust
SELECT t.scheduled_task_id, t.title, t.workspace_id, t.workspace_root,
       t.provider_kind, t.provider_profile_id,
       r.scheduled_task_run_id, r.status, r.trigger,
       r.error_code, r.error_message, r.redacted_diagnostics_json,
       r.created_at_ms
FROM scheduled_task_runs r
JOIN scheduled_tasks t ON t.scheduled_task_id = r.scheduled_task_id
```

The projection keeps run history authoritative and references the run id
without copying prompt/provider-native payloads into the attention or audit
surface.

## Scenario: Automation Graph Contract Storage

### 1. Scope / Trigger

- Scope: provider-neutral automation graph definition and run-state persistence
  across `crates/core` and `crates/db`.
- The storage layer owns durable graph definitions, graph versioning, node/edge
  replacement, run history, and run-step state. Runtime/UI layers must call
  `AutomationGraphRepository` instead of mutating rows directly.

### 2. Signatures

Core DTOs in `crates/core`:

```text
AutomationGraphId -> "automation_graph_<uuid>"
AutomationNodeId -> "automation_node_<uuid>"
AutomationEdgeId -> "automation_edge_<uuid>"
AutomationRunId -> "automation_run_<uuid>"
AutomationRunStepId -> "automation_step_<uuid>"
AutomationGraphTrigger -> manual | scheduled_task
AutomationNodeConfig -> agent_prompt | approval_gate | file_check | git_check | terminal_check
AutomationRunStatus -> queued | running | waiting_for_approval | succeeded | failed | canceled | recovered
AutomationRunStepStatus -> queued | running | waiting_for_approval | succeeded | failed | skipped | canceled
```

SQLite schema in `crates/db` schema version 13:

```text
automation_graphs(
  automation_graph_id, title, description, project_id, workspace_id,
  workspace_root, workspace_mode, provider_kind, provider_profile_id,
  trigger_json, status, version, created_at_ms, updated_at_ms, deleted_at_ms
)

automation_graph_nodes(
  automation_node_id, automation_graph_id, kind, title, config_json,
  position_json, created_at_ms, updated_at_ms
)

automation_graph_edges(
  automation_edge_id, automation_graph_id, source_node_id, target_node_id,
  condition_json, created_at_ms, updated_at_ms
)

automation_graph_runs(
  automation_run_id, automation_graph_id, status, trigger, scheduled_task_id,
  session_id, started_at_ms, ended_at_ms, error_code, error_message,
  redacted_diagnostics_json, created_at_ms, updated_at_ms
)

automation_graph_run_steps(
  automation_run_step_id, automation_run_id, automation_node_id, status,
  session_id, permission_request_id, started_at_ms, ended_at_ms, error_code,
  error_message, redacted_diagnostics_json, created_at_ms, updated_at_ms
)
```

Repository surface:

```text
AutomationGraphRepository::create/get/list/update/soft_delete
AutomationGraphRepository::replace_definition
AutomationGraphRepository::create_run/update_run/list_runs
AutomationGraphRepository::create_run_step/update_run_step/list_run_steps
```

### 3. Contracts

- Automation graph contracts are local-first and provider-neutral. Store Vibex
  ids and typed JSON only; do not store provider-native thread ids, resume
  tokens, raw provider payloads, secrets, terminal output, raw Git diffs, file
  contents, env values, or unredacted diagnostics.
- `trigger_json`, `config_json`, `condition_json`, `position_json`, and
  `redacted_diagnostics_json` must serialize typed `crates/core` contracts,
  never UI-local objects or provider-native payloads.
- Graph `version` starts at `1` and increments when graph metadata changes,
  when definitions are replaced, and when a graph is soft-deleted.
- `replace_definition` is the only supported node/edge replacement path. It
  must run in one transaction, delete old edges before old nodes, validate that
  every new edge references a node in the replacement set, then insert the new
  nodes and edges.
- `AutomationNodeCreateRequest.id` is optional. Callers that create edges in
  the same request must provide provider-neutral node ids up front; otherwise
  the repository generates node ids and no same-request edge can reference them.
- `permission_request_id` in run steps is a bounded reference only, not a hard
  schema dependency. Do not add a SQLite foreign key that makes recording a
  future or externally-owned permission reference fail.
- Run and run-step error code/message/diagnostic values must be bounded before
  storage and use `RedactedDiagnostic` only.
- Cross-layer update requests must use explicit clear flags such as
  `clearErrorCode`, `clearSessionId`, or `clearPermissionRequestId` instead of
  nested nullable values.

### 4. Validation & Error Matrix

- Missing graph id in update/delete/replace -> `storage/automation_graph_not_found`.
- Missing run id in update -> `storage/automation_run_not_found`.
- Missing run-step id in update -> `storage/automation_run_step_not_found`.
- Edge source node is absent from replacement set ->
  `validation/automation_graph_edge_source_missing`.
- Edge target node is absent from replacement set ->
  `validation/automation_graph_edge_target_missing`.
- Invalid stored id, enum, or typed JSON -> `storage/*_decode_failed`.
- SQLite insert/update/list failure -> stable `storage/automation_*` code with
  redacted diagnostics.
- Oversized run or run-step diagnostics -> repository truncates before storage.
- Runtime execution, scheduled claiming, permission fan-out, desktop runtime
  management operations, desktop graph builder, and provider startup are out of
  scope for this storage contract.

### 5. Good/Base/Bad Cases

- Good: UI or runtime creates a manual graph with typed agent-prompt and
  approval-gate nodes, provides node ids for same-request edges, and repository
  returns the graph with nodes/edges round-tripped from SQLite.
- Base: runtime creates a graph run, updates it to `succeeded`, then records a
  run step linked by `automation_node_id` and optional Vibex `session_id`.
- Base: a waiting-for-approval run step records only a `permission_request_id`
  reference plus bounded redacted diagnostics.
- Bad: runtime edits `automation_graph_nodes` directly and forgets to increment
  graph `version`.
- Bad: node config stores a Codex thread id, Claude resume token, ACP raw tool
  input, terminal output, raw Git diff, file contents, or auth material.

### 6. Tests Required

- Core serde tests assert graph trigger tagged shape, node config tagged shape,
  camelCase struct fields, snake_case enum variants, and string id
  serialization.
- Core serde tests fail on protocol shape drift.
- Migration test applies schema version 13 and checks graph, node, edge, run,
  and run-step tables exist.
- Repository lifecycle test covers create/get/list/update/soft-delete and
  deleted exclusion/inclusion.
- Definition replacement test covers atomic node/edge replacement and edge
  source/target validation.
- Run and run-step history tests cover create/update/list, optional session and
  permission references, bounded diagnostics, and clearing nullable fields
  through explicit clear flags.

### 7. Wrong vs Correct

#### Wrong

```text
CREATE TABLE automation_graph_run_steps(
  permission_request_id TEXT REFERENCES permission_requests(request_id)
)
```

This makes a bounded reference fail if the runtime records a permission handle
before the owning permission row exists or if permission state lives in a
different table.

#### Correct

```text
CREATE TABLE automation_graph_run_steps(
  permission_request_id TEXT NULL
)
CREATE INDEX idx_automation_graph_run_steps_permission
  ON automation_graph_run_steps(permission_request_id)
```

The repository can list and correlate by permission id without turning an
optional runtime reference into a hard storage dependency.

## Scenario: Automation Graph Runtime

### 1. Scope / Trigger

- Scope: local automation graph runtime executing saved graph definitions on top
  of Agent sessions, durable run/run-step records, and permission requests.
- This is a cross-layer runtime contract: `crates/core` request DTOs are the API
  source of truth, `crates/agent` owns execution, and `crates/db` owns durable
  run/read-model state.

### 2. Signatures

Core request DTOs:

```text
AutomationRunStartRequest {
  graph_id: AutomationGraphId,
  trigger: AutomationRunTrigger,
  scheduled_task_id: Option<ScheduledTaskId>,
  now_ms: Option<i64>
}
AutomationRunResumeRequest {
  run_id: AutomationRunId,
  now_ms: Option<i64>
}
AutomationRunCancelRequest {
  run_id: AutomationRunId,
  now_ms: Option<i64>,
  reason: Option<String>
}
```

Management / runtime operations:

```text
automation_run_start(request) -> AutomationRun
automation_run_resume(request) -> AutomationRun
automation_run_cancel(request) -> AutomationRun
automation_run_list(request: AutomationRunListRequest) -> Vec<AutomationRun>
automation_run_step_list(request: AutomationRunStepListRequest) -> Vec<AutomationRunStep>
```

Runtime surface:

```text
AutomationGraphRunner::new(&AgentManager)
AutomationGraphRunner::start_graph(request) -> AutomationRun
AutomationGraphRunner::resume_run(request) -> AutomationRun
AutomationGraphRunner::cancel_run(request) -> AutomationRun
AutomationGraphRunner::recover_stale_runs(now_ms) -> Vec<AutomationRun>
```

### 3. Contracts

- `AutomationGraphRunner` must load and mutate automation state only through
  `AutomationGraphRepository`; it must not issue ad hoc SQL updates against
  graph, run, or run-step tables.
- `agent_prompt` nodes create an Agent session and call
  `AgentManager::send_message`; run steps may store Vibex session ids and
  permission request ids, but never provider-native ids, resume tokens, or raw
  provider payloads.
- `approval_gate` nodes create a provider-neutral `PermissionRequest` through
  `AgentManager` so the wait is visible in the Agent session timeline and
  durable permission table.
- Run diagnostics use bounded `RedactedDiagnostic` values. They must not copy
  prompt bodies, terminal output, raw file contents, raw Git diffs, env values,
  secrets, native provider ids, or raw logs.
- Default automation runtime tests and checks must use mock providers and must
  not start Claude, Codex, OpenCode, ACP processes, public Relay, hosted
  services, physical mobile flows, terminal commands, or real file/Git actions.
- `file_check`, `git_check`, and `terminal_check` remain unsupported unless a
  later change adds separately tested safe read-only runtimes.

### 4. Validation & Error Matrix

- Missing graph id -> `automation/graph_not_found`.
- Deleted graph -> `automation/graph_deleted`.
- Paused graph on new start -> `automation/graph_not_active`.
- Empty graph -> `automation/empty_graph`.
- Cyclic graph -> `automation/cyclic_graph`.
- Nonempty edge expression -> `automation/unsupported_edge_expression`.
- Unsupported executable node kind -> `automation/unsupported_node_kind`.
- Resume a non-waiting run -> `automation_run_not_waiting_for_approval`.
- Resume with pending permission -> keep run `waiting_for_approval`.
- Resume with denied, expired, or missing permission -> fail the step/run with
  bounded diagnostics and do not traverse unsafe outgoing edges.
- Recover stale `running` run/step -> fail or mark recovered with
  `automation/recovered_stale_run`; do not silently replay dangerous actions.

### 5. Good/Base/Bad Cases

- Good: a mock `agent_prompt` graph creates a run and step, creates an Agent
  session, sends the prompt through `AgentManager`, and completes with
  `succeeded` without storing native provider ids.
- Base: a mock permission request or `approval_gate` moves run and step to
  `waiting_for_approval`; after approval, explicit resume continues the graph;
  after denial, the graph stops safely.
- Bad: an automation runtime directly starts an ACP Adapter process in a
  default test, evaluates edge expressions as code, stores a prompt copy in
  diagnostics, or executes terminal/file/Git actions under a generic node.

### 6. Tests Required

- Core serde tests for runtime request DTOs.
- DB repository tests for run/run-step persistence, bounded diagnostics, and
  lookup/list helpers.
- Agent runtime tests for mock success, mock provider error, permission wait,
  approval approve/deny resume behavior, unsupported node handling, cycle or
  expression rejection, and stale recovery.
- Desktop compile/tests proving the UI uses canonical Rust run and run-step types.
- `pnpm check:rust` and `git diff --check`.

### 7. Wrong vs Correct

#### Wrong

```rust
// Runtime bypasses repositories and stores provider-native detail.
conn.execute("UPDATE automation_graph_runs SET error_message = ?1", [raw_prompt])?;
```

#### Correct

```rust
// Runtime uses repository helpers and bounded diagnostics.
AutomationGraphRepository::update_run(&conn, AutomationRunUpdateRequest {
    id: run.id,
    status: Some(AutomationRunStatus::Failed),
    redacted_diagnostics: Some(vec![bounded_diagnostic]),
    ..Default::default()
})?;
```

## Scenario: Local Agent History Import

### 1. Scope / Trigger

- Trigger: the desktop picker requests a fresh inventory of locally persisted
  Agent sessions.
- The inventory covers the fifteen registered `LocalHistorySource` values. Each
  source has a fixed, documented layout; scanners never recurse through an
  arbitrary Agent home.
- Scanning is metadata-only. Transcript and database payloads are re-read only
  after the user selects a session for import.

### 2. Signatures

Core protocol types in `crates/core`:

```text
LocalHistorySource
LocalHistoryKey
LocalHistorySessionSummary
LocalHistoryScanSession
LocalHistoryScanFolder
LocalHistoryScanDiagnostic
LocalHistoryScanResult
LocalHistorySelection
LocalHistoryTimelineEntry
LocalHistoryMaterializedSession
LocalHistoryImportRecord
LocalHistoryImportResult
LocalHistoryImportStatus = new | imported | deleted
```

Agent service boundary:

```text
AgentManager::scan_local_history()
  -> LocalHistoryScanResult
AgentManager::import_local_history(Vec<LocalHistorySelection>)
  -> LocalHistoryImportResult
```

### 3. Contracts

- `LocalHistoryKey { source, external_id }` is the only stable identity exposed
  by a scanner. The id is bounded provenance and is never used as a Vibex
  runtime id.
- A scan runs one bounded source worker per registered source. It returns
  workspace-grouped summaries, import status, aggregate counts, and at most a
  bounded number of diagnostics. Missing stores are normal empty results.
- File summaries may use a short-lived fingerprint cache. SQLite stores are
  opened read-only. A locator cache records the exact file or row found during
  the scan, but it is only an optimization and is never authoritative state.
- Import revalidates each selection, re-reads the source through its
  source-specific locator, normalizes recognized user/assistant/reasoning/tool
  records into `LocalHistoryTimelineEntry`, and rejects a changed key.
- `LocalHistoryImportRepository` persists one provenance row per key. A unique
  source/id constraint makes retries idempotent; an atomic transaction inserts
  the new Vibex session, timeline rows, and provenance record together.
- Imported sessions receive a new Vibex `AgentSession.id` and remain idle until
  the user configures a normal runtime route. Native files, database handles,
  and raw provider payloads never enter runtime selection state.

### 4. Validation & Error Matrix

- Empty or unknown selection id ->
  `validation/local_history_session_not_found` (no database writes).
- Source root unavailable ->
  `validation/local_history_source_unavailable`.
- A selected file or database disappears after scanning ->
  `validation/local_history_session_not_found`.
- A selected database cannot be opened or queried -> bounded storage error;
  scanning records a `LocalHistoryScanDiagnostic` without paths or payloads.
- A key already present in provenance -> `already_imported` in the batch result;
  no duplicate session or timeline rows are created.

### 5. Good/Base/Bad Cases

- Good: a scan lists a session under its normalized workspace, the picker selects
  it, and import re-reads the same source before one transaction persists the
  timeline.
- Base: a source has no local store, or a session has no workspace; the result
  stays usable and reports the unassigned count without fabricating a path.
- Bad: a scanner recursively searches an entire home directory, imports native
  ids as Vibex session ids, writes to a source database, or trusts stale summary
  content instead of re-reading the locator.

### 6. Tests Required

- Core serde and identity tests for all source and scan/import DTOs.
- Agent parser tests for each source's documented layout, bounded traversal,
  workspace grouping, title/model/timestamp extraction, and malformed-record
  handling.
- Database tests for provenance uniqueness, deleted-state reconciliation,
  atomic timeline insertion, and retry behavior.
- Desktop tests cover filters, workspace collapse/expand, selection counts,
  import result states, and scan diagnostics without requiring real Agent homes.
- Default checks must not require Agent authentication, live processes, or real
  user session files.

### 7. Source-Specific JSONL Boundary

- JSONL scanners decode only recognized, bounded fields and keep source-specific
  parsing inside `crates/agent`; core DTOs and the desktop UI receive only
  normalized summaries and timeline entries.
- Graph-shaped logs select the active branch before counting messages. Reset or
  archived segments are included only when their source layout documents them.
- Malformed records are skipped during scanning when possible; selected-session
  failures are returned as bounded storage errors. Diagnostics never include raw
  JSONL, prompts, tool payloads, terminal output, environment values, or tokens.

### 8. Transcript Safety Boundary

- User, assistant, reasoning, and tool records become explicit normalized
  timeline payloads. Text and tool previews are bounded before persistence.
- Import never registers an online provider, creates a runtime binding, or
  starts a native process. Imported sessions remain ordinary idle Vibex sessions
  until the user configures a route.
