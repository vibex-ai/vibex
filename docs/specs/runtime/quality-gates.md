# Runtime Quality Gates

Runtime quality is measured by whether native Desktop, native Mobile, and the
terminal client can rely on one local-first service model without provider
leakage, data loss, or unsafe config side effects.

## Required Design Checks

Before implementing runtime or backend work, verify:

- Does this preserve a provider-neutral Agent session API?
- Does this keep the PC runtime authoritative for local files, Git, terminal,
  Agent sessions, Provider config, and timeline?
- Does this avoid default writes to native Claude/Codex user config?
- Does this support reconnect through authoritative fetch plus live stream?
- Does this keep Relay zero-knowledge for business payloads?
- Does this record enough durable state for restart recovery?
- Does this expose capability gaps explicitly instead of hiding them?

## Testing Expectations

Add tests at the service or adapter boundary for:

- Provider event to Vibex timeline mapping.
- Session state transitions.
- Permission request/resolution flow.
- Provider injection plan generation and redaction.
- Config export backup/rollback behavior.
- Timeline sequence catch-up.
- Device permission enforcement.
- Database migrations and restart recovery.

Integration smoke tests should cover:

- Codex simple streaming session and interrupt.
- Claude Code simple streaming session and interrupt.
- Git status and diff.
- PTY create, resize, output, and kill.
- SQLite migration startup.
- Remote client timeline fetch and live event stream.

## Scenario: Crash Recovery And Long-Run State Review

### 1. Scope / Trigger

- Trigger: release-readiness verification of restart semantics across durable
  local-first subsystems.
- The recovery matrix lives at `docs/operations/recovery-matrix.md` and is the
  bounded evidence artifact for restart behavior and known gaps.

### 2. Contracts

- SQLite/service-owned filesystem state is authoritative after restart. UI
  cache, live WebSocket state, provider handles, PTY handles, and Relay rooms
  are not recovery authorities.
- Runtime-only handles must be recreated through the owning service or the
  durable state must be classified as stale/non-running.
- Durable `running` or `initializing` records are hints that require a
  runtime-owned resume check; they are not proof that work is active.
- A stored terminal with `running` or legacy `stale` status that is missing
  from `TerminalManager` live runtime is an open tab: terminal listing must
  recreate a live PTY with the stored shell, size, title, and cwd, persist it as
  `running`, and return only usable `running` terminal tabs to clients.
- Terminals with `killed` or `exited` status are closed/non-usable records:
  keep them in durable storage for history, but do not return them in terminal
  tab lists.
- Scheduled-task stale-run recovery remains owned by `ScheduledTaskRunner`.
- Relay server rooms and bridge response channels are ephemeral; durable remote
  trust and audit records remain SQLite-owned.
- Recovery evidence must be bounded and redacted. Do not include prompts,
  Agent messages, terminal output, file contents, environment values,
  provider-native payloads, native ids, raw Git diffs, raw logs, secrets, auth
  tokens, pairing codes, or plaintext key material.

### 3. Validation

- Focused restart test:
  `cargo test -p vibex-remote terminal_list_restores_missing_open_terminals`.
- Default release-readiness check remains `pnpm check`; it must not start real
  providers, public Relay, physical mobile flows, or network credentials.

## Scenario: Performance And Scale Baseline

### 1. Scope / Trigger

- Trigger: capturing release-readiness performance evidence before E2E harness
  and release packaging checks.
- The baseline lives in `crates/diagnostics` because it is an operations
  evidence surface that aggregates DB, filesystem, Git, and terminal service
  behavior without making storage depend on higher-level services.

### 2. Signatures

Command:

```text
pnpm baseline:performance
```

Rust binary:

```text
cargo run -p vibex-diagnostics --bin vibex-performance-baseline
```

Library:

```text
run_performance_baseline() -> VibexResult<PerformanceBaselineResult>
PerformanceBaselineResult {
  schema_version,
  generated_at_ms,
  overall_status,
  checks: Vec<PerformanceBaselineCheck>
}
PerformanceBaselineCheck {
  name,
  status,
  classification,
  fixture_size,
  elapsed_ms,
  output_count,
  limit,
  notes
}
```

### 3. Contracts

- Default baseline fixtures must be disposable local directories/databases under
  `target/stage0` or other disposable local evidence paths.
- The command must not scan user workspaces and must not start real Claude,
  Codex, OpenCode, ACP, scheduled provider runtimes, public Relay, physical
  mobile, or network credential flows.
- Coverage must include:
  - large timeline fetch on disposable SQLite;
  - capped DB query evidence;
  - generated file tree/search traversal;
  - generated Git status or diff fixture;
  - terminal buffer/ring behavior without serializing output.
- Output is bounded JSON. It may include counts, fixture sizes, elapsed
  milliseconds, limits, and classifications.
- Output must not include prompts, Agent messages, terminal output, file
  contents, env values, provider-native payloads, native ids, raw Git diffs,
  raw logs, secrets, auth tokens, absolute temp paths, or plaintext device key
  material.
- `overall_status=fail` means at least one blocker and the binary exits
  non-zero after printing JSON. Follow-up-only evidence remains a successful
  command so release reviewers can inspect the JSON.

### 4. Validation & Error Matrix

- Fixture root cannot be created or cleaned -> storage error
  `performance_baseline_*`.
- Timeline fetch does not return requested bounded page -> check
  `status=fail`, `classification=blocker`.
- Capped DB query exceeds repository cap -> check `status=fail`,
  `classification=blocker`.
- File traversal/search misses generated fixture minimum or exceeds configured
  limit -> check `status=fail`, `classification=blocker`.
- Git binary unavailable -> check `status=follow_up`,
  `classification=follow_up`; do not fail the whole baseline.
- Git fixture command fails after `git` is available -> check `status=fail`,
  `classification=blocker`.
- Terminal buffer does not drop older chunks when capacity is exceeded -> check
  `status=fail`, `classification=blocker`.

### 5. Good / Base / Bad Cases

- Good: `pnpm baseline:performance` prints JSON with `overallStatus=pass` and
  all checks classified as `acceptable_mvp_limit`.
- Base: Git is unavailable in a constrained environment; the baseline records a
  follow-up Git check and still exits successfully for evidence review.
- Bad: baseline output includes raw terminal lines, file contents, raw Git diff,
  absolute temp paths, prompts, provider payloads, or secrets.
- Bad: baseline is added to `pnpm check` as a hard timing threshold, making the
  default quality gate machine-speed dependent.
- Bad: diagnostics evidence is implemented by making `crates/db` depend on
  filesystem, Git, or terminal service crates.

### 6. Tests Required

- Unit test serialization/redaction bounds for the baseline output:
  - includes expected check names;
  - excludes generated terminal lines;
  - excludes generated file contents;
  - excludes Git fixture contents;
  - excludes temp fixture/database path fragments.
- Full release-readiness validation should run:
  - `pnpm baseline:performance`;
  - `pnpm check`;
  - `git diff --check`.

### 7. Wrong vs Correct

#### Wrong

```text
pnpm check -> always run performance timings and fail on a slow laptop
crates/db -> depends on vibex-fs/vibex-git/vibex-terminal for evidence
JSON evidence -> includes terminal output or raw Git diff for debugging
```

#### Correct

```text
pnpm baseline:performance -> explicit release evidence command
crates/diagnostics -> aggregates service crate checks
JSON evidence -> records counts, limits, elapsed_ms, and classifications only
```

## Scenario: E2E Regression Harness

### 1. Scope / Trigger

- Trigger: capturing explicit provider-free E2E regression evidence after
  focused smokes, backup/recovery checks, and performance baseline evidence.
- The harness lives in `crates/diagnostics` because it is an operations
  evidence surface that composes Agent, Remote, workspace file, Git, terminal,
  scheduled-task, and import contracts without making those service crates
  depend on each other.

### 2. Signatures

Command:

```text
pnpm e2e:regression
```

Rust binary:

```text
cargo run -p vibex-diagnostics --bin vibex-e2e-regression-harness
```

Library:

```text
run_e2e_regression_harness() -> VibexResult<E2eRegressionHarnessResult>
E2eRegressionHarnessResult {
  schema_version,
  generated_at_ms,
  overall_status,
  checks: Vec<E2eRegressionCheck>
}
E2eRegressionCheck {
  name,
  status,
  classification,
  fixture_size,
  output_count,
  notes
}
```

### 3. Contracts

- Default E2E fixtures must be disposable local directories/databases under
  `target/stage0`.
- The command must not run as part of `pnpm check`; it is explicit release
  evidence.
- The command must not start real Claude, Codex, OpenCode, ACP, scheduled
  real-provider runtimes, public Relay, physical mobile, mobile pairing
  credential flows, or network credential flows.
- Coverage must include:
  - mock Agent create/send/fetch timeline flow;
  - `RemoteDispatcher` authenticated request envelopes and typed response
    decoding;
  - workspace open/list, file tree/read/search/write, generated Git status, and
    terminal create/write/snapshot/list/kill basics;
  - mock scheduled-task runner visibility/status counts;
  - fixture-backed Codex and Claude import preview/import contracts.
- Output is bounded JSON. It may include check names, statuses,
  classifications, fixture sizes, output counts, and high-level notes.
- Output must not include prompts, Agent messages, terminal output, file
  contents, env values, provider-native payloads, native ids, raw Git diffs,
  raw logs, secrets, auth tokens, pairing codes, absolute temp paths, database
  paths, or plaintext key material.
- `overall_status=fail` means at least one blocker and the binary exits
  non-zero after printing JSON. Follow-up-only evidence remains a successful
  command so release reviewers can inspect the JSON.

### 4. Validation & Error Matrix

- Fixture root cannot be created or cleaned -> storage error
  `e2e_regression_*`.
- Remote request payload encode/decode failure -> validation error
  `e2e_remote_payload_*`.
- Remote dispatcher returns an error response without structured error ->
  remote error `e2e_remote_dispatch_failed`.
- Mock Agent timeline does not return appended items or an idle session ->
  check `status=fail`, `classification=blocker`.
- Remote workbench misses workspace/file/terminal basics -> check
  `status=fail`, `classification=blocker`.
- Git binary unavailable -> check `status=follow_up`,
  `classification=follow_up`; do not fail the whole harness.
- Git fixture command fails after `git` is available -> check `status=fail`,
  `classification=blocker`.
- Scheduled mock task does not produce one succeeded run -> check
  `status=fail`, `classification=blocker`.
- Codex or Claude fixture import does not preview/import expected candidates ->
  check `status=fail`, `classification=blocker`.

### 5. Good / Base / Bad Cases

- Good: `pnpm e2e:regression` prints JSON with `overallStatus=pass` and all
  checks classified as `acceptable_mvp_limit`.
- Base: Git is unavailable in a constrained environment; the harness records a
  follow-up Git note and still exits successfully if all other E2E checks pass.
- Bad: harness evidence includes prompt text, file contents, terminal chunks,
  raw Git diff, auth token, pairing code, native thread/session id, or temp/db
  path.
- Bad: E2E regression is added to `pnpm check`, causing the default deterministic
  quality gate to start PTY/Git fixtures on every check run.
- Bad: the harness opens HTTP/WebSocket listeners or the mobile development host
  when the required remote contract can be covered through `RemoteDispatcher`
  envelopes plus `pnpm check` protocol/type validation.

### 6. Tests Required

- Unit test serialization/redaction bounds for E2E output:
  - includes expected check names;
  - excludes generated Agent prompt, scheduled prompt, file content, terminal
    output, auth/pairing field names, native id fields, temp fixture path
    fragments, and database paths.
- Full release-readiness validation should run:
  - `pnpm e2e:regression`;
  - `cargo test -p vibex-diagnostics e2e_regression`;
  - `pnpm check`;
  - `git diff --check`.

### 7. Wrong vs Correct

#### Wrong

```text
pnpm check -> always run E2E PTY/Git fixtures
JSON evidence -> includes RemoteAuthProof/authToken for debugging
Remote/mobile coverage -> launches a development host or public Relay before packaging work
```

#### Correct

```text
pnpm e2e:regression -> explicit provider-free release evidence command
crates/diagnostics -> aggregates local service/protocol checks
Remote/mobile coverage -> RemoteDispatcher envelopes + pnpm check protocol/type validation
JSON evidence -> records statuses, counts, fixture sizes, and classifications only
```

## Scenario: Local Integration Checks

### 1. Scope / Trigger

- Trigger: modifying root Cargo/pnpm quality gates, SQLite/Git/PTY smoke
  binaries, or explicit ACP Agent smoke entrypoints.
- This is an infra contract governing root quality commands and local smoke
  entrypoints across the workspace.

### 2. Signatures

- Default check: `pnpm check`.
- Rust check: `pnpm check:rust`.
- Frontend check: `pnpm check:frontend`.
- Local smoke: `pnpm smoke:db`, `pnpm smoke:git`, `pnpm smoke:pty`.
- Explicit real Agent smoke: `pnpm smoke:codex`, `pnpm smoke:claude`,
  `pnpm smoke:agents`.
- Explicit real Agent session smoke: `pnpm smoke:session:codex`,
  `pnpm smoke:session:claude`, `pnpm smoke:sessions`.
- Explicit real ACP smoke: `pnpm smoke:acp:opencode`.

### 3. Contracts

- `pnpm check` must never start real Codex or Claude Code sessions.
- `pnpm check:rust` formats the explicit Vibex workspace package list before
  checking and testing the workspace.
- The Vibex workspace has no Claude or Codex Rust SDK path dependencies. CI
  must not clone `claude-code-api-rs`, `codex-sdk-rs`, or recreate an `sdk/`
  checkout area.
- `pnpm smoke:db` defaults to `target/stage0/vibex-smoke.db`; `VIBEX_DB_PATH`
  may override the path.
- `pnpm smoke:git` must accept an unborn Git repository where `HEAD` has no
  commit yet.
- `pnpm smoke:claude` may read `VIBEX_CLAUDE_MODEL`; it uses the managed Claude
  ACP Adapter and must not enable a Native SDK fallback.
- Real Codex and Claude smokes must use an explicit disposable workspace outside
  the development root. They must pass the safe path through the typed ACP
  runtime configuration or `CreateAgentSessionRequest.workspaceRoot`.
- The development root is resolved at runtime by
  `vibex_agent::forbidden_agent_smoke_root()`: it defaults to the parent of the
  repository checkout that produced the build and may be overridden with an
  absolute `VIBEX_AGENT_SMOKE_FORBIDDEN_ROOT`. No absolute developer path may be
  hardcoded in source, spec, or evidence.
- Real ACP smokes must also use an explicit disposable workspace outside the
  development root, must resolve the ACP Provider through typed
  `AcpProviderConfig` from the catalog/profile service, and must record redacted
  evidence instead of raw native ACP payloads.
- ACP smoke setup must ensure its managed Adapter process starts outside the
  development root before accepting user work.
- `VIBEX_AGENT_SMOKE_WORKSPACE` may override the disposable workspace only when
  it is an absolute path that resolves outside the development root. Empty,
  relative, equal-to-root, or nested-under-root overrides are validation
  failures before starting a real provider.
- Real Agent smoke JSON should include `workspacePath` so failures can be
  audited without guessing the provider cwd.
- `pnpm smoke:acp:opencode` may start or attempt `/usr/bin/opencode acp`, but it
  must stay outside `pnpm check`, must not join `pnpm smoke:agents` by default,
  and may return a `blocked` JSON status when the generic ACP adapter boundary
  returns a structured `process/*`, `provider/*`, or `capability/*` error.
  After a concrete runtime client exists, failures should be more specific than
  the disabled-runtime `capability/acp_runtime_unavailable` placeholder.
- For PATH-launched OpenCode in the supported `>=1.17.9, <2.0.0` range (last
  exercised against `1.18.11`), the proven ACP transport is stdio
  newline-delimited JSON-RPC 2.0 through `opencode acp`. A successful smoke
  must exercise `AgentProvider::create_session` and
  `AgentProvider::send_turn`; `opencode serve` is reference material only and
  must not be counted as ACP smoke success.
- OpenCode ACP smoke may include a redacted `session/new` model/config snapshot
  with response keys, config categories, model counts, current model summary,
  and bounded model samples. It must not store the raw `session/new` payload.

### 4. Validation & Error Matrix

- A Claude or Codex Rust SDK path dependency appears in a crate manifest,
  `Cargo.lock`, or CI checkout -> remove it; online execution is ACP-only.
- Git path missing or not a work tree -> typed validation error.
- Git unborn branch -> return branch from `symbolic-ref`, `shortCommit: null`,
  and do not fail.
- Codex or Claude binary missing -> process/discovery error from explicit smoke,
  not from `pnpm check`.
- OpenCode ACP binary missing -> process/discovery error from
  `pnpm smoke:acp:opencode`, not from `pnpm check`.
- ACP runtime client intentionally disabled -> explicit smoke records
  `status=blocked` plus the structured `capability/acp_runtime_unavailable`
  error; this is evidence, not a deterministic-check failure. Once an explicit
  runtime is selected, startup/handshake failures should use concrete
  `process/*` or `provider/*` codes such as
  `process/acp_opencode_exited_before_handshake`.
- Provider auth/rate-limit/service failure -> explicit smoke may receive
  streaming events but report provider failure in its JSON summary.
- Real Agent smoke workspace under the resolved development root ->
  validation error before provider spawn.

### 5. Good / Base / Bad Cases

- Good: `pnpm check` passes with no network and no Provider auth.
- Base: `pnpm smoke:git` returns branch and dirty state in a new repository with
  no commits.
- Base: `pnpm smoke:acp:opencode` records path/version/config/capability
  evidence and either a completed create-session/send-turn boundary result or a
  structured blocker when no production ACP process client or provider
  handshake is wired.
- Base: `pnpm smoke:acp:opencode` records a bounded OpenCode ACP
  `session/new` model/config snapshot when the local provider returns optional
  config metadata; missing optional fields are recorded as unavailable rather
  than failing an otherwise valid session.
- Bad: CI recreates an `sdk/` checkout or a crate adds a Claude/Codex Native SDK
  path dependency; both restore a removed runtime surface.
- Bad: an ACP smoke starts OpenCode from the Vibex checkout or stores raw ACP
  provider payloads, env values, auth tokens, or terminal logs as evidence.

### 6. Tests Required

- Unit test id/error/event serialization in `crates/core`.
- Unit or smoke test SQLite open/migrate/sentinel round-trip.
- Unit or smoke test Git status against the current repository and a non-Git
  directory.
- Unit or smoke test PTY spawn/read/resize/terminate with a deterministic marker.
- Compile the managed Codex and Claude ACP smoke binaries in default Rust checks.
- CI must run `cargo metadata --no-deps` or an equivalent Cargo command without
  checking out external Rust SDK repositories.
- Run real Agent smoke only through explicit local commands.
- `cargo test -p vibex-agent-acp` must assert ACP event mapping, disabled
  runtime structured errors, and smoke evidence redaction helpers.
- `pnpm smoke:acp:opencode` must be run manually only when real OpenCode local
  evidence is required.

### 7. Wrong vs Correct

#### Wrong

```toml
[dependencies]
native-agent-sdk = { path = "../native-agent-sdk" }
```

Native SDK path dependencies restore a removed online runtime surface.

#### Correct

```toml
[dependencies]
vibex-agent-acp = { path = "../agent-acp" }
```

Route online Agent work through Vibex's typed ACP integration instead of adding
a Claude or Codex Rust SDK dependency.

#### Wrong

```rust
CreateAgentSessionRequest {
    workspace_root: ".".to_string(),
    // ...
}
```

This can run a real Codex or Claude Code provider from the Vibex development
checkout when the smoke is invoked from the repository.

#### Correct

```rust
let workspace_path = resolve_agent_smoke_workspace("codex", "session")?;
CreateAgentSessionRequest {
    workspace_root: workspace_path.display().to_string(),
    // ...
}
```

Resolve and print a disposable smoke workspace outside the resolved
development root before any real provider starts.

#### Wrong

```bash
pnpm check && /usr/bin/opencode acp
```

This mixes deterministic validation with a real ACP provider process and does
not prove the Vibex typed ACP config path.

#### Correct

```bash
pnpm smoke:acp:opencode > target/opencode-acp-smoke.json
```

Run real OpenCode ACP only through the explicit smoke command, using the typed
catalog/profile config path and a disposable smoke workspace.

## Scenario: Workspace Feature Unification And Canonical JSON

### 1. Scope / Trigger

- Trigger: adding a workspace member or dependency enables a behavior-changing
  feature on a shared crate, especially `serde_json/preserve_order`.
- Cargo workspace checks may unify features even when the new application does
  not depend on the service whose tests change.

### 2. Signatures

```text
stable_json_text(&serde_json::Value) -> String
pnpm check:rust -> cargo check/clippy/test --workspace --locked
```

### 3. Contracts

- JSON stored inside a protocol string, timeline payload, correlation input, or
  golden fixture must recursively sort object keys before serialization.
- `serde_json::Value::to_string()` is not a canonicalization boundary: its map
  order changes when `preserve_order` is unified into the build.
- A dependency-graph change must run the full workspace test command. Focused
  package tests alone may compile a different feature set and miss the drift.
- Golden files record the established contract. Do not update them when the only
  cause is a newly unified serialization feature.

### 4. Validation & Error Matrix

- Full workspace golden differs only inside nested JSON strings -> restore
  recursive canonicalization at the producer boundary.
- `cargo tree --workspace -e features -i serde_json` shows `preserve_order` ->
  verify every persisted or compared JSON string uses an explicit stable form.
- Structured JSON object field order changes but semantic values are equal -> do
  not treat display order as a protocol change unless the contract says
  otherwise.
- Canonical serialization fails -> emit the boundary's existing bounded
  fallback; never leak raw provider input while reporting the failure.

### 5. Good / Base / Bad Cases

- Good: ACP event `rawInput` recursively sorts keys, so adding GPUI leaves live,
  transcript, and expected timeline fixtures byte-stable.
- Base: typed DTO serialization keeps its declared struct field order and does
  not need generic object sorting.
- Bad: update a golden fixture from `{"kind":"update","path":"..."}` to
  `{"path":"...","kind":"update"}` after a dependency enables `preserve_order`.

### 6. Tests Required

- Unit-test canonical JSON with maps inserted in reverse key order and with a
  nested object.
- Run the affected focused golden test for fast feedback.
- Run `cargo test --workspace --locked` to exercise the unified feature graph.
- Keep protocol and parity checks green when canonical JSON crosses those
  layers.

### 7. Wrong vs Correct

#### Wrong

```rust
let raw_input = value.to_string();
```

#### Correct

```rust
let mut entries = object.iter().collect::<Vec<_>>();
entries.sort_unstable_by_key(|(key, _)| *key);
let canonical = Value::Object(entries.into_iter()
    .map(|(key, value)| (key.clone(), sorted_json_value(value)))
    .collect());
let raw_input = serde_json::to_string(&canonical)?;
```

## Compatibility Policy

Claude Code and Codex protocols may change frequently. Adapters need:

- Version detection.
- Capability probing.
- Raw fallback where available.
- Raw event diagnostics.
- Tests around unknown fields and unsupported operations.

Do not make the UI or database schema depend on one provider's latest event
shape.

## Security Review Checklist

- Secrets are stored only in approved secret storage or encrypted records.
- Logs, audit logs, and injection previews are redacted.
- Remote device permissions are enforced server-side.
- Pairing codes expire.
- Relay cannot decrypt business payloads.
- Dangerous terminal, file, Git, and config export operations require explicit
  confirmation when initiated remotely.

## Performance Review Checklist

- Terminal output is throttled and buffered.
- Timeline events are paginated and sequence-based.
- Large file/screenshot transfer is chunked.
- Git status/diff can handle large repositories without blocking UI.
- Provider raw logs are bounded by retention.
- `NativeBackend::mutate_sidebar_organization` skips session queries for
  `SetFolderCollapsed`, `SetProjectCollapsed`, `SetWorkspaceCollapsed`, and
  `SetGroupCollapsed`. These operations only change UI-state flags; listing
  sessions also computes timeline recency, making each fold pay for history it
  never uses. Keep revision checks, folder/group validation, atomic persistence,
  and the post-save snapshot reread. The sidebar backend regression must prove
  folds persist with session storage unavailable while session mutations still
  require the authoritative membership lookup.

## Anti-Patterns

- Do not add backend features by first adding UI-specific endpoints.
- Do not duplicate separate Claude and Codex service stacks above the adapter
  layer.
- Do not assume mobile can hold a full IDE state model.
- Do not treat Relay as required infrastructure for local or LAN usage.
