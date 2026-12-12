# ACP Agent Registry and Process Lifecycle

This document defines the durable contracts for ACP process-tree ownership,
spawn snapshots and profile-stale detection, the ACP Provider configuration
catalog, capability probing, background Agent bootstrap, Config Center Agent
registry gating, managed Agent installation, and the managed Adapter
compatibility registry.

Related specifications:
- ACP runtime architecture: [acp-runtime.md](../../architecture/acp-runtime.md)
- Provider Profile configuration: [provider-config.md](./provider-config.md)
- Provider runtime projection: [provider-projection.md](./provider-projection.md)
- ACP runtime callbacks & wire contracts: [acp-runtime-callbacks.md](./acp-runtime-callbacks.md)

## Scenario: ACP Process Registry And Process-Tree Lifecycle

### 1. Scope / Trigger

- Trigger: ACP session create/restore needs one owner for process identity,
  spawn/initialize de-duplication, optional multi-session reuse, crash fan-out,
  and complete process-tree shutdown.
- This is an infra/runtime contract in `crates/agent-acp`. Process ownership is
  separate from session attachment identity and native-session routing; P2-04
  formalizes the latter boundary.

### 2. Signatures

```text
ProcessAcquireKey {
  route_key: AgentRuntimeRouteKey,
  provider_profile_id: ProviderProfileId,
  process_spawn_fingerprint: String,
  workspace_scope: WorkspaceScope
}

WorkspaceScope::new(absolute_existing_path) -> VibexResult<WorkspaceScope>

decide_process_reuse(
  requested: bool,
  descriptor_support: Option<CapabilitySupport>,
  expected_compatibility_identity: Option<&str>,
  evidence: Option<&MultiSessionContractEvidence>
) -> ProcessReuseDecision

AcpProcessRegistry::acquire_reusable(key, spawn, initialize)
  -> VibexResult<ProcessLease<AcpProcess>>
AcpProcessRegistry::acquire_dedicated(key, spawn, initialize)
  -> VibexResult<ProcessLease<AcpProcess>>

ProcessLease::attach() -> VibexResult<()>
ProcessLease::detach() -> VibexResult<usize>
ProcessLease::subscribe_crashes() -> VibexResult<Receiver<AcpProcessCrash>>
ProcessLease::snapshot() -> VibexResult<AcpProcessSnapshot>
```

```text
AcpProcessSnapshot {
  process_instance_id: AcpProcessInstanceId,
  process_spawn_fingerprint: String,
  status: Starting | Ready | Closing | Closed | Crashed,
  protocol_version: Option<i64>,
  attached_session_count: usize,
  pending_request_count: usize
}
```

### 3. Contracts

- `ProcessAcquireKey` contains only route, Provider Profile, versioned spawn
  fingerprint, and canonical workspace scope. Session id, binding id, native
  session id, and PID must never participate in process identity.
- A per-key async lock covers `lookup ready -> spawn -> initialize -> register
  ready`. Registry state locks must never be held across `await`. Different
  keys may initialize concurrently.
- Native `session/new`, `session/load`, model/config application, prompt, and
  event routing run after the process acquire lock has been released.
- Dedicated process mode is the default. Shared reuse requires all of:
  explicit request, exact descriptor `safe_multi_session == Supported`, an
  exact compatibility-identity match, `RealManagedAdapter` evidence, verified
  interleaved session routing, and verified crash isolation. Profile feature
  strings, fixtures, mocks, or either evidence source alone cannot unlock it.
- The runtime reserves one attachment count immediately after process acquire
  and before native `session/new`/`session/load`. Startup failure releases only
  that reservation and shuts the process down only when the remaining count is
  zero. This prevents one failed concurrent attachment from terminating a
  shared process still being attached elsewhere.
- Every spawn receives a unique `AcpProcessInstanceId`. Crash, close, and
  eviction compare both key and instance id, so a late old-instance callback
  cannot evict a replacement registered under the same key.
- Unexpected exit marks the instance `Crashed`, evicts it from reusable lookup,
  and broadcasts one bounded recoverable `acp_process_exited` event. A later
  acquire may create a replacement.
- Shutdown is idempotent and ordered: reject new prompts, cancel active native
  sessions, resolve pending host requests, close ACP stdin, wait to a deadline,
  kill the Unix process group or Windows Job Object if needed, reap, then fail
  and clear all pending state.
- A test-only shortened graceful deadline must still leave scheduler and OS
  process-reaping headroom under concurrent workspace checks. The harness outer
  deadline must exceed the inner graceful deadline; scheduler contention alone must
  not turn a graceful exit fixture into a process-group kill.
- Snapshot, crash event, fallback metadata, and logs must not include PID,
  native session id, prompt text, environment values, or secrets.

### 4. Validation & Error Matrix

- Relative workspace -> `validation/acp_workspace_scope_relative`.
- Missing canonical workspace -> `validation/acp_workspace_scope_missing`.
- Empty spawn fingerprint -> `validation/acp_process_spawn_fingerprint_empty`.
- Reuse not requested -> dedicated, with no fallback reason.
- Descriptor absent/unknown/unsupported -> dedicated with
  `acp_multi_session_descriptor_not_verified`.
- Expected compatibility identity absent -> dedicated with
  `acp_multi_session_identity_missing`.
- Exact contract evidence absent -> dedicated with
  `acp_multi_session_contract_missing`.
- Fixture/mock/unknown evidence, identity mismatch, or either verification
  false -> dedicated with `acp_multi_session_contract_not_verified`.
- Both exact real evidence sources pass -> shared reuse is allowed.
- Spawn/initialize/registration/ready failure -> shut down any spawned process,
  remove the failed entry, return the typed cause, and allow retry.
- Attach to non-ready/closed instance -> `process/acp_process_not_ready`.
- Unexpected exit -> one recoverable `acp_process_exited` broadcast; duplicate
  reports are ignored.
- Graceful fixture exits before the inner deadline -> no `kill_process_group` event.
  A live leader or descendant after the deadline -> group kill, reap, and bounded
  close.

### 5. Good/Base/Bad Cases

- Good: concurrent same-key acquires with complete real evidence spawn and
  initialize once; each caller reserves an attachment before `session/new`.
- Good: an old process reports EOF after its same-key replacement is ready;
  only the old instance changes state and the replacement remains reusable.
- Base: built-in Claude/Codex descriptors do not prove safe multi-session, so
  requested pooling conservatively falls back to dedicated processes.
- Bad: a profile `features` string alone enables sharing.
- Bad: `session/new` fails for one caller, which observes zero committed
  bindings and kills a process another caller is still attaching to.
- Bad: shutdown kills only the adapter leader and leaves its Agent CLI or shell
  descendants alive.
- Bad: use a 250 ms test-only process deadline that intermittently records a group
  kill when workspace tests and build smoke contend for CPU.

### 6. Tests Required

- `cargo test -p vibex-agent-acp process_registry` must assert same-key
  de-duplication, different-key concurrency, dedicated isolation, the complete
  evidence matrix, failure cleanup/retry, crash fan-out, instance-aware
  eviction, bounded snapshots, and concurrent idempotent shutdown.
- ACP runtime tests must prove `session/new` is outside the acquire lock and one
  failed concurrent `session/new` does not shut down another attachment's
  shared process.
- Unix lifecycle integration must prove graceful exit avoids group kill and a
  timed-out adapter leader plus descendant are group-killed and reaped.
- Run the graceful and forced lifecycle tests together and in the full workspace
  suite; the outer graceful-test timeout must remain larger than the test-only
  process deadline.
- `cargo test -p vibex-agent-acp`, `cargo test -p vibex-agent`,
  `cargo test -p vibex-config-switch`, and `cargo check --workspace --all-targets`
  must pass without starting real providers.

### 7. Wrong vs Correct

#### Wrong

```rust
if config.features.contains(&"safe_multi_session".to_string()) {
    reuse_process_by_profile(profile_id).await?;
}
```

This lets mutable profile metadata bypass compatibility evidence and collapses
process identity across route, workspace, and spawn configuration.

#### Correct

```rust
let decision = decide_process_reuse(
    requested,
    Some(descriptor.safe_multi_session.support),
    Some(descriptor.expected_compatibility_identity()),
    exact_real_contract_evidence.as_ref(),
);
let lease = if decision.allows_shared_process() {
    registry.acquire_reusable(key, spawn, initialize).await?
} else {
    registry.acquire_dedicated(key, spawn, initialize).await?
};
lease.attach()?; // provisional reservation before session/new
```

The Registry owns exact process identity and initialization. Reuse requires both
evidence sources, and attachment accounting protects concurrent startup.

For lifecycle tests, retain scheduling headroom:

```rust
#[cfg(test)]
const ACP_GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

tokio::time::timeout(Duration::from_secs(3), process.shutdown()).await?;
```

## Scenario: ACP Spawn Snapshot, Fingerprint And Profile Stale

### 1. Scope / Trigger

- Trigger: an ACP process is acquired, a Provider Profile/config/secret reference is saved, or the runtime needs to decide whether an existing process can still be reused.
- Ownership: `crates/agent-acp` owns the immutable launch snapshot, canonical fingerprint, process status and bounded status event; `crates/config-switch` owns the post-readback listener; desktop wiring shares the listener-enabled service with the ACP runtime.
- This contract is process-scoped. Model, Mode, Reasoning Effort and other session config remain outside the snapshot and belong to the session-config task.

### 2. Signatures

```rust
ProcessSpawnConfigSnapshot {
  agent_id: AgentId,
  adapter_id: AcpAdapterId,
  adapter_version: String,
  adapter_binary_identity: String,
  provider_profile_id: ProviderProfileId,
  profile_revision: i64,
  command: String,
  args: Vec<String>,
  cwd_policy: String,
  base_url: Option<String>,
  model_provider_id: Option<String>,
  non_secret_env: BTreeMap<String, String>,
  secret_reference_versions: BTreeMap<String, String>,
  mcp_revision: Option<String>,
  skills_revision: Option<String>,
  native_state_home_id: NativeStateHomeId,
}

ProcessSpawnConfigSnapshot::process_spawn_fingerprint()
  -> String // versioned sha256 token

AcpProcessRegistry::acquire_reusable_with_snapshot(key, snapshot, spawn, initialize)
AcpProcessRegistry::acquire_dedicated_with_snapshot(key, snapshot, spawn, initialize)
AcpProcessRegistry::refresh_config_status(process_instance_id, current_snapshot)
  -> VibexResult<Option<ProcessConfigStatusEvent>>

ProviderConfigService::with_profile_change_listener(listener)
ProviderProfileChangeListener::on_provider_profile_saved(profile_id, updated_at_ms)
// A service may compose multiple listeners; each runs after readback.
```

`ProcessConfigStatus` is `Current`, `StaleLiveMutationAvailable`,
`StaleRestartRequired`, `PreparingReplacement`, or `ReplacementFailed`.

### 3. Contracts

- Build the snapshot from an explicit process-field allowlist. Do not serialize or hash the whole API DTO, `ProviderProfile`, or `SessionRuntimeConfigState`.
- Canonical encoding is domain-separated, length-delimited, ordered by fixed field order, with sorted `BTreeMap` keys and preserved vector order. The digest is the only externally observable fingerprint value.
- `profile_revision` is a deterministic revision of the process-effective projection, not the wall-clock `updated_at_ms`; equivalent saves therefore recover the original fingerprint.
- Secret references stay opaque: the snapshot carries reference metadata/version (or a keyed digest supplied by the secret owner), never the resolved value. Literal and process-environment entries are the user's own values and are carried into the snapshot as configured; a key whose name contains `token` or `secret` is not special-cased.
- The launch path materializes effective args/env once, uses that materialization for the child and the acquire key, and never resolves a secret in the stale-refresh-only path.
- The process acquire key remains `(route_key, provider_profile_id, process_spawn_fingerprint, workspace_scope)`. Session, binding, native session and PID are not process identity.
- A registered process retains its immutable launch snapshot and current observed fingerprint/status. Profile save refresh compares against the launch snapshot, emits one bounded event for a new observed fingerprint, and does not terminate or mutate the process. Active turns and host requests continue until the later switch coordinator applies its policy.
- Base URL, API key/reference, Provider/Model Provider, command/args, adapter/binary, environment, MCP and Skills drift is restart-required unless a negotiated descriptor explicitly marks every changed field live-mutable. No current adapter may assume in-process Base URL/API key mutation.
- Saving an equivalent process projection transitions stale back to `Current`; a no-op save is silent. The listener runs only after successful database write and readback and cannot roll back a persisted Profile.
- Status events contain process/profile ids, old/new fingerprint tokens, status and changed field names only. They do not contain URL query credentials, env values, prompt text, native session ids or secret references' resolved values.

### 4. Validation & Error Matrix

- Empty process fingerprint -> `validation/acp_process_spawn_fingerprint_empty`.
- Invalid/empty secret reference metadata -> `validation/acp_secret_reference_version_invalid`.
- Refresh for a removed process -> `process/acp_process_instance_missing`; the config write remains committed and the runtime skips that lost instance.
- Unknown/unsupported live mutation capability -> classify as `StaleRestartRequired`, never silently mutate the old process.
- Registry lock failure -> `process/acp_process_registry_lock_poisoned`; no process shutdown is attempted by stale detection.
- Snapshot/key fingerprint mismatch -> `validation/acp_process_spawn_snapshot_mismatch`; the process is not spawned or registered.
- New attachment against a non-current process configuration -> `process/acp_process_config_stale`; existing attachments remain alive.

### 5. Good/Base/Bad Cases

- Good: changing Base URL emits one `StaleRestartRequired` event, leaves an active ACP turn alive, and lets the later switch coordinator prepare a replacement.
- Good: saving the same values twice emits no second event; changing back to the launch projection emits `Current`.
- Good: changing only Model/Mode/Effort/session state does not change the process fingerprint.
- Base: an unmanaged command without a readable binary uses a hashed command identity; a managed adapter descriptor contributes its exact compatibility identity.
- Bad: `sha256(serde_json::to_vec(&profile))` includes default Model, display metadata, secret references or future fields and makes unrelated saves restart processes.
- Bad: resolving an API key solely to hash it, printing the snapshot with the key, or killing the old process during an active turn.

### 6. Tests Required

- Snapshot unit tests assert fixed field ordering, map-order invariance, vector-order sensitivity, session-field exclusion, deterministic content revision, and no secret material in Debug.
- Fingerprint tests mutate each process-scoped field and assert a different digest; equivalent profile save/revert asserts the original digest.
- Registry tests assert snapshot registration, status transition, event idempotence, changed field names, active attachment count preservation and zero shutdown calls during stale refresh.
- Config service tests assert listener invocation after profile/config/secret readback and no invocation after validation/storage failure.
- ACP mock integration saves a Profile while a live process exists, receives `StaleRestartRequired`, then restores the original value and receives `Current` without process replacement.

### 7. Wrong vs Correct

#### Wrong

```rust
let fingerprint = sha256(serde_json::to_vec(&profile)?);
profile_save(profile)?;
process.shutdown().await; // interrupts an active turn
```

#### Correct

```rust
let snapshot = build_process_spawn_snapshot(profile, config, resources)?;
let key = ProcessAcquireKey::new(route, profile.id.clone(),
    snapshot.process_spawn_fingerprint(), workspace)?;
registry.refresh_config_status(process_id, rebuild_snapshot_after_save(profile)?)?;
// Mark stale and publish a bounded event; replacement/active-work policy is a
// later coordinator concern, so the current process remains alive.
```

## Scenario: ACP Provider Configuration Catalog

### 1. Scope / Trigger

- Trigger: command-based ACP Provider configuration and bundled presets for
  concrete ACP Agents, including the managed Claude/Codex Adapters.
- This is a cross-layer Provider contract because typed Rust DTOs flow through
  `ProviderConfigService`, management handles, and desktop Provider settings.

### 2. Signatures

Service / management operations:

```text
provider_list_acp_catalog_presets() -> AcpProviderCatalogListResponse
provider_create_acp_profile(AcpProviderProfileCreateRequest) -> ProviderProfile
provider_get_acp_profile_config(providerProfileId) -> AcpProviderConfig
provider_update_acp_profile_config(AcpProviderProfileUpdateRequest) -> ProviderProfile
```

Stable `ProviderOptions` storage:

```text
ProviderProfile.kind = acp
ProviderProfile.providerOptions.entries[
  key = "acp.config.v1",
  value = JSON-encoded AcpProviderConfig
]
```

### 3. Contracts

- `AcpProviderConfig` owns command, args, env references, cwd template, models,
  modes, features, and disabled tools. UI code must not parse private
  `ProviderOptions` entries directly.
- The bundled catalog includes OpenCode plus concrete Agent presets. Managed
  Claude uses `claude-agent-acp` backed by
  `@agentclientprotocol/claude-agent-acp@0.71.0`; managed Codex uses
  `codex-acp` backed by `@agentclientprotocol/codex-acp@1.8.0`. The
  Compatibility Registry, not UI strings or PATH guessing, owns exact managed
  versions.
- An enabled ACP Agent may seed one typed `kind = acp` runtime profile from its
  bundled preset. This runtime profile is separate from Claude/Codex
  configuration-only profiles whose kinds remain `claude` or `codex`.
- ACP validation is deterministic and side-effect-free. It must not start
  `opencode`, inspect shell startup files, check auth, or touch the network.
- `ProviderConfigService` is the only owner of ACP config encode/decode and
  validation. Generic ACP profile create/update paths must not bypass typed ACP
  config validation.
- Injection preview expands ACP config into redacted command, arg, env, cwd,
  model, mode, feature, and disabled-tool fields. It must not show the raw
  `acp.config.v1` JSON blob.
- Credential values may be configured literally, taken from the process
  environment, or held as a secret reference. The preview names the source and
  the key; a secret reference never contributes its resolved value.

### 4. Validation & Error Matrix

- Missing ACP config -> `acp_config_missing`.
- Unknown catalog preset -> `acp_preset_not_found`.
- Missing command -> `acp_command_empty`.
- Blank or duplicated provider option key -> `provider_option_key_empty` or
  `provider_option_key_duplicate`.
- Invalid env key -> `acp_env_key_invalid`.
- Duplicated env key -> `acp_env_key_duplicate`.
- Credential-like literal env value -> `acp_env_literal_secret_rejected`.
- Invalid secret env reference -> `acp_env_secret_reference_invalid`.
- Empty or traversal cwd template -> `acp_cwd_template_empty` or
  `acp_cwd_template_traversal`.

### 5. Good/Base/Bad Cases

- Good: A user creates an ACP preset, edits command args or cwd, sees
  command/args/env/cwd in injection preview, and no process is started.
- Good: enabling built-in Claude/Codex seeds an ACP runtime profile that uses
  the fixed managed Adapter command while existing configuration-only profiles
  remain available to API probe/import flows.
- Base: A custom ACP profile with safe literal env metadata validates and stores
  only Vibex-owned ProviderOptions.
- Bad: UI parses `acp.config.v1` JSON directly, stores a plaintext token in
  ProviderOptions or logs, or validation starts the provider binary.

### 6. Tests Required

- `cargo test -p vibex-config-switch acp` must assert preset listing, profile
  creation/update, validation failures, and preview redaction.
- `cargo test -p vibex-core provider` must pass after changing ACP DTOs.
- `pnpm check:rust` must pass after changing ACP config DTOs or Provider
  settings wiring.

### 7. Wrong vs Correct

#### Wrong

```text
Claude Agent -> ProviderProfile.kind = claude -> dispatch a Native SDK runtime
```

#### Correct

```text
Claude configuration/API profile -> kind = claude (not catalog eligible)
Claude online runtime profile -> kind = acp + claude-agent-acp preset
Provider-backed SessionRuntimeSelection -> exact Agent/Provider Profile -> managed ACP route
```

## Scenario: ACP Capability Probe And Runtime Gating

### 1. Scope / Trigger

- Trigger: profile-scoped ACP capability probing and cached effective
  capability summaries for ACP Provider Profiles.
- This is a cross-layer Provider contract because `ProviderCapabilities` flows
  from typed ACP config through SQLite, `ProviderConfigService`, management
  handles, and Provider settings UI.

### 2. Signatures

Service / management operations:

```text
provider_list_capability_summaries() -> Vec<ProviderCapabilitySummary>
provider_run_capability_probes(ProviderRunCapabilityProbesRequest)
  -> ProviderRunCapabilityProbesResult
```

SQLite schema version 11 owns:

```text
provider_capability_probe_records(
  capability_record_id, provider_profile_id, provider_kind, status, summary,
  capabilities_json, source, checked_at_ms, expires_at_ms, diagnostics_json
)
```

### 3. Contracts

- `crates/core` is the source of truth for `ProviderCapabilityProbeStatus`,
  `ProviderCapabilityProbeResult`, `ProviderCapabilitySummary`, and capability
  probe run request/result DTOs.
- ACP probing is deterministic by default. It projects capabilities from typed
  `AcpProviderConfig` only and must not start OpenCode, start an ACP session,
  inspect auth, or touch the network.
- Explicit OpenCode ACP smoke may start `opencode acp` and record a redacted
  runtime `session/new` model/config snapshot, but that evidence is separate
  from default Provider settings capability probes.
- A fresh `pass` capability probe is authoritative for ACP Provider settings
  summaries. Missing, stale, failed, or invalid ACP probe state falls back to
  conservative `ProviderCapabilities::conservative(ProviderKind::Acp,
  "acp-foundation-static")`.
- Capability diagnostics are redacted `ProviderBindingMetadata` only. Do not
  store raw provider payloads, command output, env values, tokens, auth data, or
  plaintext provider config blobs.
- Non-ACP profiles may return unsupported capability probe summaries without
  changing existing Claude, Codex, Mock, health, usage, failover, import/export,
  MCP, Skills, Prompts, or Hooks behavior.

### 4. Validation & Error Matrix

- Missing ACP config -> failed probe result with conservative capabilities.
- Invalid ACP config -> failed probe result with redacted error code diagnostic.
- Expired capability record -> stale summary and conservative effective
  capabilities.
- Non-ACP capability probe -> unsupported summary/record, not a command-level
  provider failure.
- OpenCode runtime model/config snapshot unavailable during explicit smoke ->
  smoke evidence records an unavailable redacted snapshot, not a default
  capability-probe failure.
- Storage failures -> `storage/provider_capability_record_*`.

### 5. Tests Required

- `cargo test -p vibex-db provider_health_and_usage_records_round_trip` or a
  more specific capability repository test must cover capability record
  persistence and `ProviderCapabilities` JSON round-trip.
- `cargo test -p vibex-config-switch capability` must cover deterministic ACP
  capability projection and redacted diagnostics.
- `cargo check --workspace --all-targets --locked` must pass after changing
  capability DTOs or Provider settings UI.
- Real OpenCode session smoke must remain a separate explicit task and must not
  run as part of default capability validation.

## Scenario: Desktop Runtime Background Agent Bootstrap

### 1. Scope / Trigger

- Trigger: desktop startup reconciles already-added managed ACP Agents after
  the authoritative runtime is ready. User-driven Add/Upgrade/Uninstall work
  remains owned by Config Center.
- Runtime-option probing runs in the post-activation background bootstrap for
  already-enabled, installed Agents that have no successful persisted snapshot.
  The same bootstrap scans enabled configured models for missing model-scoped
  snapshots without delaying runtime readiness.

### 2. Signatures

```rust
DesktopRuntime::start(config) -> Arc<DesktopRuntime>
DesktopRuntime::spawn_agent_bootstrap() -> VibexResult<()>
AgentInstallService::ensure_installed(agent_id).await
RuntimeOptionCatalogService::probe_agent(agent_id).await
RuntimeOptionCatalogService::probe_missing_enabled_profile_models().await
RuntimeOptionCatalogService::probe_profile_models(provider_profile_id).await
ProviderProfileMutationEvent::{Saved, Deleted}(provider_profile_id)
```

### 3. Contracts

- Runtime readiness requires the local authoritative services, lifecycle,
  gateway, and startup reconciliation, but not network-backed adapter installs
  or Agent process capability probes.
- Start reconciliation only after `DesktopRuntime::activate` succeeds. Own
  the task in `DesktopRuntime.tasks` so shutdown aborts any download/npm child
  through its existing kill-on-drop lifecycle. Bootstrap only includes Agent
  snapshots that are both `added` and Registry-managed; a removed Agent is
  never silently reinstalled.
- Use the listener-enabled runtime `ProviderConfigService`. Managed command
  reconciliation must still invalidate ACP process configuration and publish
  Provider Profile changes.
- After managed-install reconciliation, startup scans added, enabled, installed
  Agents for a missing successful runtime-option snapshot. Each missing or
  previously failed snapshot is probed in the background; existing successful
  snapshots remain ordinary SQLite cache reads. A successful probe publishes
  `RuntimeOptionsChanged` so open clients refresh their runtime catalog.
- Provider Profile save/delete consumers publish `ProfilesChanged` immediately.
  A saved ACP Profile then asynchronously probes only enabled models without a
  successful model-scoped snapshot; it never clears the Agent fallback or waits
  for the probe before the save completes. Successful probes publish a
  coalesced `RuntimeOptionsChanged`; failures do not block the mutation.
- Explicit detected-version refresh may reconcile legacy projection rows, but
  it publishes a profile event only when the effective compatibility rows or
  projection state changed. An idempotent refresh is silent; otherwise the
  `ProfilesChanged` consumer would start the same version probe again.
- After a Provider mutation, clients rebuild the Profile/model projection. A
  newly configured model uses the Agent's cached controls while its background
  probe runs; an unchanged model keeps its durable snapshot without another
  process launch.
- A model switch may publish its runtime options through
  `config_option_update` rather than the `session/set_model` response. The
  background probe waits for that bounded update before persisting the model
  snapshot; an explicitly empty model field remains authoritative over the
  Agent fallback.
- While a client fetches the updated Profile/model projection, it retains the
  last complete runtime catalog. A provisional catalog with empty Agent
  evidence is allowed only when no catalog exists yet; it must never replace
  visible reasoning, mode, or feature controls during an asynchronous refresh.

### 4. Validation & Error Matrix

- Runtime activation fails -> `DesktopRuntime::start` fails; do not spawn the
  background bootstrap.
- Runtime task ownership lock fails -> return
  `process/desktop_runtime_task_lock_failed` from startup.
- Managed install/reconciliation fails after readiness -> emit a bounded
  warning and keep the runtime available; do not fall through to an option
  probe.
- Provider save/delete succeeds -> publish one coalesced `ProfilesChanged`
  event and remote Provider invalidation immediately. A successful model probe
  may publish a later `RuntimeOptionsChanged`; a failed probe only records its
  error and leaves fallback controls available.
- Repeating an explicit detected-version refresh without a projection change
  -> publish no additional `ProfilesChanged` event.
- Agent has no successful runtime-option snapshot at startup -> probe it in the
  background and persist either the option snapshot or the failed-attempt
  record. A probe failure must not make the runtime unavailable.
- Agent has a successful snapshot while a Provider changes -> preserve and use
  it as fallback. A successful model snapshot takes precedence only for its
  exact `(provider_profile_id, model_id)` key.

### 5. Good/Base/Bad Cases

- Good: an existing managed installation is repaired in the background while
  the workbench opens; completed command reconciliation publishes Provider
  changes without starting an Agent option probe.
- Base: exact adapters are installed and an Agent has no snapshot; the
  workbench remains ready while the background probe persists options and
  refreshes the runtime catalog.
- Good: adding a Provider Profile updates models immediately, reuses the
  Agent's cached controls while the background model probe runs, then publishes
  model-specific options when the probe succeeds.
- Good: a repeated Config Center snapshot with the same detected CLI version
  leaves the Profile listener quiet and does not start another refresh cycle.
- Bad: `build_agent_manager` or `activate` awaits a managed download, an ACP
  probe, or complete catalog enrichment before reporting the runtime ready.
- Bad: a Profile save calls `probe_agent`, blocks on `session/new`, or reuses a
  successful snapshot for a different model id.
- Bad: a Profile event installs a catalog built from an empty evidence map over
  an existing enriched catalog, causing non-model controls to disappear.

### 6. Tests Required

- `vibex-desktop-runtime` asserts activation precedes background bootstrap and
  manager construction contains no adapter installation.
- Runtime source assertions require Agent and model missing-snapshot probing
  plus `RuntimeOptionsChanged` in the background bootstrap, while rejecting
  Agent refreshes in Provider mutation consumers.
- Provider mutation tests assert `ProfilesChanged` is published immediately;
  ACP model probes may produce a later `RuntimeOptionsChanged`.
- Config-switch tests assert the first detected-version projection change emits
  an event while the next identical refresh emits none.
- Runtime catalog tests assert startup/list paths perform no provider or Agent
  process call and Provider changes preserve the Agent snapshot.
- Desktop tests assert the startup brand overlay is released before overview and
  authoritative timeline restoration, while its spinner delay remains five
  seconds.

### 7. Wrong vs Correct

#### Wrong

```rust
prepare_managed_acp_adapters(&config_service, &db_path).await?;
runtime_catalog.refresh_missing().await?;
let runtime = DesktopRuntime::ready();
```

#### Correct

```rust
runtime.activate().await?;
runtime.spawn_agent_bootstrap()?;
Ok(runtime)
```

The runtime becomes usable first; the owned background task converges managed
Agent commands only. Agent setup owns the separate one-time option probe.

## Scenario: Managed ACP Companion Compatibility

### 1. Scope / Trigger

- Trigger: a managed ACP Adapter can use either a separately installed companion
  runtime or a private runtime bundled by the Adapter itself.
- This contract applies to the verified installation, update-check, cache
  reuse, and startup-repair paths owned by `AgentInstallService`.

### 2. Contracts

- Install a separate companion only when the Adapter requires Vibex to provide
  its executable through an environment variable. Do not duplicate a runtime
  that the Adapter already bundles and selects as its documented fallback.
- `@openma/deepseek-harness-acp` standalone mode discovers external Harness
  installations first and then falls back to an exact private runtime archived
  inside the Adapter package. Vibex therefore installs only the Adapter; it does
  not separately resolve the large `@deepseek-ai/dsh` dependency graph.
- The DeepSeek launch path must leave `DSH_PATH` unset when no explicit external
  Harness command was configured so the Adapter can select its private runtime.
  Installation manifest validation must likewise not require a separate `dsh`
  executable or companion version for this Adapter-bundled runtime.
- Adapters that still need a Vibex-managed companion record its version in the
  installation manifest and validate the companion launcher before cache reuse.

### 3. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| DeepSeek standalone install is requested | Install only `@openma/deepseek-harness-acp`; let its launcher select the bundled private runtime. |
| DeepSeek manifest has no companion version or managed `.bin/dsh` | Accept it when the Adapter entry point and selected Node runtime are valid; those fields belong only to separately managed companions. |
| Vibex adds `@deepseek-ai/dsh` to the DeepSeek managed package set | Reject in review: the duplicated graph makes installation network-heavy and can exceed the bounded npm timeout. |
| A separately managed companion manifest omits or changes `runtime_version` | Installation is unusable and startup repair is required. |
| Adapter and required companion launcher are present | Reuse the installation without an unnecessary companion network probe. |

### 4. Tests Required

- Installation policy tests assert DeepSeek has no separately managed npm
  companion while Agents that require one retain their normal policy.
- Manifest loading tests accept DeepSeek with no `runtime_version` and no
  managed `.bin/dsh`, while retaining those checks for real companions.
- Launcher tests preserve DeepSeek's `DSH_PATH` integration for explicit
  external Harness overrides without requiring it for managed installation.

## Scenario: Config Center Agent Registry And Selector Gating

### 1. Scope / Trigger

- Trigger: Config Center lists, enables, discovers, and selects concrete online
  Agents after the ACP-only cutover.
- This is a cross-layer contract because `AgentId`, config rows, discovery
  snapshots, Provider Profiles, Runtime Option Catalog, typed management
  operations, shared Rust DTOs, and `AgentManager::create_session` must enforce
  the same online boundary.

### 2. Signatures

Core DTOs:

```text
AgentId -> lowercase kebab id such as mock, claude, codex, opencode
AgentRuntimeKind = acp
AgentDefinition
AgentConfig
AgentDiscoveryRecord
AgentSnapshotEntry
AgentListRequest { includeDisabled }
AgentUpdateConfigRequest { agentId, enabled?, labelOverride?, ... }
AgentRefreshSnapshotRequest { agentId, cwdScope? }
SessionRuntimeSelection {
  agentId, providerProfileId, modelId, reasoningEffort?, modeId?
}
CreateAgentSessionRequest { runtime: SessionRuntimeSelection, ... }
build_runtime_option_catalog(agents, profiles, evidenceByProfile)
  -> SessionRuntimeOptionCatalog
AgentProviderRolloutManifestEntry::supports_model_provider_configuration()
  -> bool
model_provider_configurable_agent_ids() -> BTreeSet<AgentId>
ProviderProfileRepository::list()
  -> profiles owned by model-provider-configurable Agents
ProviderProfileRepository::list_all()
  -> every ACP-compatible runtime profile
ProviderConfigService::list_runtime_profiles()
  -> ProviderProfileRepository::list_all()
```

Runtime / management operations:

```text
agent_list(AgentListRequest) -> AgentListResponse
agent_update_config(AgentUpdateConfigRequest) -> AgentSnapshotEntry
agent_refresh_snapshot(AgentRefreshSnapshotRequest) -> AgentRefreshSnapshotResponse
agent_list_catalog() -> AgentCatalogListResponse
agent_list_runtime_options() -> SessionRuntimeOptionCatalog
```

SQLite schema version 16 owns:

```text
agent_configs(
  agent_id, runtime_kind, source_kind, label_override, description_override,
  enabled, order_index, command_json, env_json, params_json,
  created_at_ms, updated_at_ms, deleted_at_ms
)

agent_discovery_records(
  discovery_record_id, agent_id, cwd_scope, install_status, config_status,
  runtime_status, binary_path, version, native_config_paths_json,
  models_json, modes_json, diagnostics_json, discovered_at_ms
)
```

### 3. Contracts

- `vibex-core` owns the Agent contracts and built-in definitions for `claude`,
  `codex`, and concrete ACP-backed Agents such as `opencode`. Every definition
  uses `runtime_kind = acp`; other crates must reuse these definitions.
- ACP is a connection/adapter protocol, not a user-facing Agent. ACP-backed
  Agents keep a concrete visible `agent_id` and label. Online identity is the
  exact `AgentRuntimeRouteKey { agent_id, Acp, adapter_id }`, not a generic
  `acp` Agent row or `ProviderKind` value.
- Claude/Codex model-provider or native-import profiles may retain
  `ProviderProfile.kind = claude | codex` for configuration, API probes, and
  provenance. Only enabled profiles with `kind = acp` are eligible for the
  Runtime Option Catalog or online session creation.
- `ProviderConfigService::list_agents` merges built-ins, persisted
  `agent_configs`, and latest cached `agent_discovery_records`. It must not
  spawn provider runtimes, ACP processes, or Agent probes.
- The GPUI Config Center Agent sidebar renders every supported Agent in one
  card list. Added/enabled Agents come first, added/disabled Agents follow,
  and unadded Agents come last; each group sorts case-insensitively by display
  name. Unadded Agents expose their Add action on the card instead of a
  separate catalog dropdown.
- The rollout manifest is the only Agent-level authority for model-provider
  configuration visibility. An entry supports the surface only when its
  capability mode is `ReplaceableProvider` and its evidence/switch contract is
  not `Unverified`. Database and GPUI code must consume
  `model_provider_configurable_agent_ids()` instead of repeating Agent ids.
- `ProviderProfileRepository::list` returns local defaults and profiles whose
  Agent belongs to that capability-derived set. `list_by_agent` remains able to
  read internal ACP runtime profiles for Agent-managed, cloud-credential,
  local-model, marketplace, and conservative Agents; hiding a model-provider
  editor must not delete or make those runtime records unreadable.
- Runtime Option Catalog construction uses `list_runtime_profiles` (backed by
  `ProviderProfileRepository::list_all`) rather than the Config Center list, so
  Agent-owned ACP profiles continue to produce session options even when their
  model-provider editor is intentionally hidden.
- For an added Agent outside the capability-derived set, Config Center keeps
  the installation and Agent-owned authentication surfaces but omits the
  provider count, model-provider card, profile rows, import action, and create
  action. A supported Agent keeps the card even when it currently has zero
  profiles so the user can create the first one.
- The GPUI Config Center Agent surface does not load, render, or mutate Provider
  failover recommendations or queues. Backend failover storage and service
  contracts remain independent of this presentation rule.
- `agent_refresh_snapshot` may perform low-cost filesystem/PATH detection and
  cache a discovery record for an added Agent even while it is disabled. The
  detection may update install/config status, but runtime status remains
  `disabled` and no Agent or ACP process is spawned. For the explicit
  OpenCode refresh path only, Vibex may run the resolved CLI with `--version`
  to record its detected semantic version; this is a bounded metadata probe,
  not an ACP/runtime/session start. Removed Agents are not probed.
- Cached detected versions survive ordinary PATH refresh only while the same
  executable remains installed. A failed explicit version probe, changed
  executable, or missing binary clears the active version identity so Provider
  projection falls back to the conservative surface.
- Discovery keeps Agent installation separate from online runtime readiness.
  For Claude and Codex, `install_status` and `binary_path` resolve the native
  `claude` / `codex` CLI (or fall back to a self-contained Adapter), while
  `runtime_status` resolves the configured `claude-agent-acp` / `codex-acp`
  launch command. A native CLI with no Adapter is `installed + unavailable`,
  never `missing` or `ready`.
- The conversation selector consumes `SessionRuntimeOptionCatalog`. Catalog
  construction publishes only added/enabled Agents, enabled ACP profiles, and
  configured Models. It does not publish configuration-only Claude/Codex
  profiles and has no hardcoded ProviderKind fallback.
- Configured Codex models may obtain per-model reasoning evidence through the
  pinned managed Codex app-server `model/list` operation. This is a bounded,
  short-lived stateless probe: it must not call ACP `session/new`, create a
  native thread, expose credentials, or keep a child process alive. Probe
  failure keeps the configured models selectable with empty Effort metadata.
- Managed Codex modes come from the exact adapter compatibility contract. For
  `codex-acp@1.8.0`, typed ACP configuration publishes `read-only`, `agent`, and
  `agent-full-access`; existing managed profiles with no modes are reconciled
  to this set without changing profile identity or model defaults.
- Catalog selections use `reasoningEffort = null` and `modeId = null` to mean
  "use the Adapter's converged default." Effective matching still requires an
  exact Model and validates Effort/Mode only when the selection explicitly sets
  them.
- `AgentManager::create_session` accepts one complete
  `SessionRuntimeSelection`, rejects disabled/deleted Agents or a non-ACP,
  disabled, wrong-Agent Profile, and requires a concrete Model before inserting
  a Logical Session.
- Online manager registration accepts only an ACP `AgentRuntimeRouteKey` and an
  ACP `AgentProvider`, with one active route per Agent. There is no Native route,
  placeholder Adapter derivation, or ProviderKind-based fallback.

### 4. Validation & Error Matrix

- Invalid `AgentId` shape -> `validation/invalid_agent_id`.
- Unknown agent id -> `validation/agent_not_found`.
- Empty agent label override -> `validation/agent_label_empty`.
- Agent disabled or deleted on session create ->
  `validation/agent_disabled`.
- Missing/blank concrete Model -> `validation/runtime_selection_model_required`.
- Profile missing, disabled, non-ACP, or owned by another Agent ->
  `validation/provider_profile_not_found` or
  `validation/provider_profile_route_mismatch`.
- Non-ACP profile during catalog construction -> omit it; never reinterpret it
  as an online profile.
- `AgentProviderCapabilityMode != ReplaceableProvider`, unverified projection
  evidence, or unverified switching -> omit the Agent from model-provider
  configuration lists and controls; retain its internal per-Agent profiles.
- Rollout manifest validation failure while deriving the configuration set ->
  propagate the structured manifest error; do not fall back to a stale static
  Agent whitelist.
- Agent list storage failures -> `storage/agent_config_*` or
  `storage/agent_discovery_*`.
- Missing exact ACP route after enabled-Agent resolution ->
  `capability/provider_unregistered`.
- Explicit refresh of an added, disabled Agent -> update filesystem/PATH
  discovery while keeping `runtime_status = disabled`; no ACP/runtime/session
  spawn. OpenCode may additionally run its bounded `--version` metadata probe.
- Native Claude/Codex CLI found but configured ACP command missing ->
  `install_status = installed`, `runtime_status = unavailable`, and bounded
  `acp_runtime_command_missing` diagnostics.
- Native/non-ACP route registration ->
  `validation/runtime_route_transport_invalid`.

### 5. Good/Base/Bad Cases

- Good: disabling `codex` removes every Codex ACP option from the selector and
  a direct create with a Codex `SessionRuntimeSelection` fails before session
  insertion or Adapter work.
- Good: Claude has both a configuration-only `kind = claude` API profile and an
  online `kind = acp` managed-Adapter profile; only the latter appears in the
  Runtime Option Catalog.
- Good: `codex` is on PATH but `codex-acp` is not; Config Center reports Codex
  installed and its online runtime unavailable instead of asking the user to
  reinstall Codex.
- Base: opening Config Center calls `agent_list({ includeDisabled: true })`;
  OpenCode appears as an ACP-backed concrete agent with cached/unknown status
  and no `opencode acp` process is started.
- Base: local-Agent search temporarily adds OpenCode in a disabled state;
  explicit refresh finds the `opencode` executable, then the UI may enable it.
- Good: explicit OpenCode refresh records the CLI's detected semantic version,
  the compatible range resolves, and the API Key/Endpoint/Model/Wire API
  controls appear without pinning a bundled CLI version.
- Good: GLM, Copilot, Qwen Code, and other Agents with documented typed
  projectors appear in the model-provider list without adding their ids to SQL
  or GPUI constants.
- Base: Gemini uses its Agent-owned cloud credential flow; Config Center shows
  installation/authentication but no model-provider card, while its seeded ACP
  runtime profile remains available through `list_by_agent`.
- Good: Google Antigravity 1.0.0 accepts a Profile-scoped `GEMINI_API_KEY` and
  `GOOGLE_GEMINI_BASE_URL`; it appends `/v1beta/models/...` to the configured
  origin and selects the Profile model through `AGY_ACP_DEFAULT_MODEL` (for
  direct Provider Profiles in `gemini-api-key` mode) or `AGY_LLM_GATEWAY_MODELS`
  (for internal `model-gateway` bindings in `gateway` mode). Vibex gives each
  Antigravity Profile a private `GEMINI_HOME`, strips a trailing `/v1` or
  `/v1beta` from the endpoint before launch, explicitly selects the advertised
  `gemini-api-key` authentication method after `initialize` outside gateway
  mode, enables ACP terminal callbacks for shell tools, and maps built-in
  thinking-level families such as `gemini-3.7-flash` or `gemini-4-neon` to
  their default `-high` ACP variant while keeping custom/namespaced ids such as
  `models/any/gemini-4-neon` verbatim. For built-in thinking families that do
  not already expose a native `thinking_level` option, Vibex exposes `low`,
  `medium`, and `high` as a synthetic reasoning-effort option; choosing one
  replaces an existing thinking suffix or appends it before sending
  Antigravity's `model` config option. Provider model runtime-option probing
  uses the same authenticated launch and records this option only when
  applicable alongside the Agent's advertised modes. It uses restart-and-resume
  switching with `AGY_ACP_DEFAULT_MODEL` in process identity rather than
  relying on the ignored `GEMINI_MODEL` process variable. Antigravity
  advertises session listing at `sessionCapabilities.list`; the runtime accepts
  that standard shape as well as the legacy top-level `listSessions` boolean.
- Bad: a newly supported typed projector persists successfully but disappears
  after refresh because `ProviderProfileRepository::list` still contains only
  `claude`, `codex`, and `opencode`.
- Base: a catalog option omits Effort/Mode; the Adapter converges defaults and
  the committed attachment still matches the selection because Model is exact.
- Good: a configured Codex model receives only the reasoning efforts returned
  for that exact model by stateless `model/list`; no generic effort list is
  fabricated when the probe is unavailable.
- Good: a Codex Profile whose Models declare `capabilities.reasoningEfforts`
  also gets a private `model_catalog_json` catalogue beside its `config.toml`
  (`vibex-models.json`, resolved relative to `CODEX_HOME`). Codex answers
  `model/list` from a catalogue that only describes OpenAI's own model ids, so
  an alias id such as `daily` reported an empty `supportedReasoningEfforts`;
  codex-acp publishes its `reasoning_effort` config option only when that list
  is non-empty, and `session/set_config_option` therefore failed with
  `Invalid params`. The projected catalogue makes the declaration the answer.
- Base: the catalogue **replaces** Codex's bundled catalogue rather than
  extending it, so it lists every enabled Model of the binding, declares
  `visibility: "list"`, and carries every `ModelInfo` field Codex deserializes
  without a default. An entry it omits silently regains bundled metadata.
- Base: each entry carries the reduced developer prompt Codex assembles for an
  unknown model (`crates/config-switch/assets/codex-model-instructions.md`, the
  byte-identical prompt an alias id already ran under). An entry with an empty,
  null or missing prompt is not rejected — it runs the session with no system
  prompt at all.
- Base: `default_reasoning_level` is a declared thinking level (preferred
  `xhigh` → `high` → `medium`, else the shallowest declared one), never
  `off`/`none`: Codex applies it to the first turn. `off` is projected as the
  Responses spelling `none`, and a declaration's own wire spelling wins.
- Base: a Model that declares no levels is still listed, with an empty
  `supported_reasoning_levels` and no `default_reasoning_level`; a Profile
  where no Model declares levels projects no catalogue at all and keeps its
  previous single-overlay output byte for byte.
- Bad: frontend hides a disabled agent but backend still accepts direct session
  creation.
- Bad: `agent_list` starts `opencode acp`, Claude, Codex, or any other runtime
  just to render settings.
- Bad: UI sends `providerKind = claude`, manager derives the Agent/Adapter, or a
  configuration-only Claude profile is treated as online execution authority.

### 6. Tests Required

- `cargo test -p vibex-core agent` covers `AgentId` validation.
- `cargo test -p vibex-core model_provider_configuration_support_follows_the_rollout_contract --locked`
  asserts built-in/typed support and managed/cloud/local/conservative exclusion.
- `cargo test -p vibex-db agent` covers config/discovery persistence and latest
  discovery selection.
- `cargo test -p vibex-db provider_profile_list_uses_model_provider_capability_whitelist --locked`
  asserts a typed catalog Agent is globally visible while an unsupported
  Agent's internal profile remains readable only through its Agent-scoped path.
- `cargo test -p vibex-desktop-runtime runtime_catalog_keeps_agent_owned_profiles_visible --locked`
  asserts runtime option catalog construction retains an unsupported Agent's
  ACP profile through the full runtime listing path.
- `cargo test -p vibex-config-switch agent` covers registry merge, enabled
  filtering, low-cost PATH refresh for an added disabled Agent, removed-Agent
  skip behavior, native CLI versus ACP runtime readiness, profile-kind
  separation, and ACP-only catalog filtering.
- `cargo test -p vibex-agent agent` covers disabled-Agent gating, exact route
  lookup, non-ACP registration rejection, and no ProviderKind fallback.
- `cargo test -p vibex-agent-acp --lib` covers exact Claude/Codex managed route
  ids and optional Effort/Mode effective-config matching.
- `cargo test -p vibex-desktop management` covers the unified Agent list order,
  card actions, and absence of the catalog drawer and failover controls.
- `cargo test -p vibex-desktop agent_settings_show_model_provider_configuration_only_when_supported --locked`
  asserts capability gating precedes profile rendering and preserves the
  installation/authentication surfaces.
- `cargo test -p vibex-desktop agent` covers Runtime Option Catalog and
  session-create contract consumption.
- `cargo test -p vibex-config-switch codex_ --locked` covers the Codex
  catalogue contract: a declared thinking depth adds the overlay and the
  `model_catalog_json` line, an undeclared profile stays byte-identical, every
  enabled Model is listed with its declared spellings and context window, and
  the file materializes at `0o600` inside the private `CODEX_HOME`.

### 7. Wrong vs Correct

#### Wrong

```rust
if !snapshot.added || !snapshot.enabled {
    return disabled_without_checking_path();
}
let installed = resolve_binary_path(&runtime_command).is_some();

let agent_id = agent_id_for_provider_kind(request.provider_kind);
let provider = self.provider(request.provider_kind)?;
provider.create_session(request).await?;

const MODEL_PROVIDER_AGENTS: &[&str] = &["claude", "codex", "opencode"];
if snapshot.added {
    render_model_provider_configuration();
}
```

#### Correct

```rust
if !snapshot.added {
    return removed_without_checking_path();
}
let runtime_binary = resolve_binary_path(&runtime_command);
let agent_binary = resolve_native_agent_cli(&agent_id)
    .or_else(|| runtime_binary.clone());
let install_status = install_status_for(agent_binary.as_ref());
let runtime_status = if snapshot.enabled {
    runtime_status_for(runtime_binary.as_ref())
} else {
    AgentRuntimeStatus::Disabled
};

let selection = request.runtime;
let agent = self.resolve_enabled_agent(
    Some(selection.agent_id.clone()),
    ProviderKind::Acp,
    true,
)?;
let profile = ProviderProfileRepository::get(
    &conn,
    &selection.provider_profile_id,
)?.ok_or_else(provider_profile_not_found)?;
if profile.agent_id != selection.agent_id
    || profile.kind != ProviderKind::Acp
    || profile.status != ProviderProfileStatus::Enabled
{
    return Err(provider_profile_route_mismatch());
}
let route = self.route_for_agent(&agent.agent_id)?;
self.runtime(&route)?;
runtime_selection.initialize_new_session(&session_id, selection).await?;

let configurable_agents = model_provider_configurable_agent_ids()?;
if configurable_agents.contains(&agent.id) {
    render_model_provider_configuration();
} else {
    render_agent_installation_and_authentication();
}
```

Backend session creation owns durable enforcement; frontend catalog filtering
is only a convenience. `ProviderKind` remains valid in configuration/provenance
APIs but does not participate in the online route above.

## Scenario: ACP Registry Managed Agent Installation Lifecycle

### 1. Scope / Trigger

- Trigger: the user clicks Add, Upgrade, Roll back to the Vibex-verified
  version, or Uninstall for an ACP Agent whose `AgentDefinition` maps to either
  the verified ACP Registry or a documented Vibex-managed latest CLI channel.
  The right-hand Config Center panel is the user-visible operation surface.
- Agents without a verified Registry distribution or an explicit managed
  latest channel remain external-CLI Agents; Vibex does not download or
  replace their user-installed command.

### 2. Signatures

```text
AgentInstallService::install(agent_id).await
AgentInstallService::rollback(agent_id).await
AgentInstallService::check_update(agent_id).await
AgentInstallService::uninstall(agent_id).await
AgentInstallService::bootstrap_agent_ids() -> Vec<AgentId>
ConfigCenter.agent_mutations[agent_id] -> ManagementMutation
AgentInstallService operation keys:
  agent:<agent_id>
  shared:registry
  shared:runtime:<node|uv>
  shared:download:<artifact_identity>
AgentNodeRuntimeOptions { node_path, npm_path }
AgentUvRuntimeOptions { uv_path }
AgentManagedInstallationRecord {
  agent_id, registry_agent_id, state, command, install_root, updated_at_ms
}
```

### 3. Contracts

- Config Center Add starts the managed installation. The panel shows a
  disabled loading state until the verified command is published; only then
  does the UI set `added = true`/`enabled = true`, refresh runtime capability
  data, and discover authentication methods for the user to choose.
- Agent operations are pending per Agent id in both Config Center and
  `AgentInstallService`. Install, update check, uninstall, Add/remove, toggle,
  and probe for one Agent disable only that Agent's controls; another Agent may
  start and finish an operation concurrently. A second operation for the same
  Agent remains serialized so its durable install/config/auth transitions
  cannot overlap.
- Registry refresh, managed Node/uv publication, and verified download-cache
  publication use separate shared resource keys. Operations for unrelated
  Agents must not share one global lock, while operations that resolve the same
  shared resource must coalesce or serialize before replacing its cache entry.
  Completed UI operations reload the authoritative snapshot; generation fencing
  makes the newest reload win when several Agent operations finish close
  together.
- The upstream Registry response is cached for one hour. Binary archives must
  carry a SHA-256. npm distributions must use an exact version, metadata
  integrity, and the canonical `registry.npmjs.org` tarball URL; the lockfile
  `resolved` URL must match that same canonical artifact.
- Registry `uvx` distributions must use an exact package version in either
  `package==version` or `package@version` form. The package name is a plain
  PyPI identity with optional validated extras, the version must be exact
  SemVer, and it must equal the resolved entry version; ranges, URLs, VCS
  references, and local paths are rejected before `uv` runs.
- Roll back installs the Adapter version Vibex pins in its own catalog for that
  Agent, and is the only install target allowed to move an installation
  backwards. The pin is Vibex's compatibility statement, so a user asking for
  it is not the stale-candidate case the channel target rejects; scoping
  `reject_semver_downgrade` to the channel target is what keeps both rules true
  at once.
- Offer the rollback only where it can actually complete: a usable managed
  installation, a resolved npm or uvx distribution, and a catalog pin that
  differs from the installed version. A binary archive names one release and
  carries no version to swap, and an Agent whose catalog entry is `manual` has
  no pin at all, so neither may show the action. Decide this on the
  platform-resolved distribution, not the entry, because an Agent may publish
  binaries for other platforms and npm for this one. Derive the offer from the
  installation state and the catalog rather than storing it, so a snapshot can
  never advertise a version the catalog has since moved past.
- Move the distribution's exact spec and the entry version together when
  pinning, because the parser, the install fingerprint, and the version the
  record reports all read both. Rewriting only one leaves an entry the
  installer rejects as `agent_npm_spec_invalid`/`agent_uvx_spec_not_exact`.
  Keep the package identity intact: a leading npm scope `@`, a uvx extras
  suffix such as `hermes-agent[acp]`, and whichever uvx separator the Registry
  used all survive the version swap.
- A rollback is not a hold. The Agent keeps tracking its own release channel
  afterwards, so the next update check may report a newer version again; that
  is the user's decision to make, not a state Vibex pins them into.
- A rollback re-probes runtime options after refreshing the snapshot, because
  the Adapter version decides which model catalogue the Agent advertises and
  the options the newer version reported no longer apply.
- Pi is a managed npm bundle: Vibex installs the Registry-pinned `pi-acp`
  Adapter and resolves the latest published `@earendil-works/pi-coding-agent`
  runtime before installing both exact versions in the same isolated tree.
  Both direct packages independently pass metadata, integrity, canonical
  tarball, executable, and lockfile identity checks. The generated launcher
  sets `PI_ACP_PI_COMMAND` to that tree's `.bin/pi` command; it never depends
  on or replaces a user-global Pi installation.
- Four additional Agent CLIs use their official latest published release when
  Add, Upgrade, or Check for updates resolves an installation: CodeWhale uses
  npm `codewhale/latest`; Hermes uses PyPI `hermes-agent` with the `[acp]`
  extra; Kiro uses the stable latest CLI manifest; and Amp uses npm
  `@ampcode/cli/latest`. The resolved release is converted to an exact version
  before installation and recorded in `runtimeVersion`; no floating package
  range reaches npm or uv.
- CodeWhale and Hermes expose ACP from their CLI (`codewhale serve --acp` and
  `hermes acp`). Kiro launches `kiro-cli acp`. Kiro
  archives and their SHA-256 values come from the official manifest; Linux
  installs into a staged private home, macOS retains the private app bundle
  from the DMG, and Windows retains the MSI administrative-extract tree.
  Unsupported manifest platforms fail closed.
- Amp keeps its ACP Adapter and latest CLI in the same isolated npm tree. Its
  generated launcher sets `AMP_CLI_PATH` to that tree's `.bin/amp` command
  before importing the Adapter. This managed latest-channel CLI never probes,
  prefers, replaces, or
  depend on a user-global Agent CLI from `PATH`; only Node/npm and uv toolchain
  discovery may reuse verified user/system executables.
- Minion Code installs the exact `agent-client-protocol==0.8.1` compatibility
  dependency beside its exact Agent package. The install manifest records this
  dependency version, and startup repair, explicit update checks, and
  same-version install cache hits all require that exact manifest entry. A
  legacy Minion manifest without it is `UpdateAvailable` and must be rebuilt
  even when both Agent versions are `0.1.44`.
- Generated Node launchers encode display labels as JavaScript values rather
  than interpolating them inside string literals. Tests syntax-check every
  launcher shape with `node --check` so a label cannot make an otherwise
  verified installation fail before ACP initialize.
- "Latest" is resolved only during Add, explicit Upgrade/install, or Check for
  updates. Desktop startup restores a healthy recorded installation without a
  network lookup or silent upgrade. Check for updates compares both the
  Adapter version, any separately recorded Pi or Amp CLI runtime
  version, and any Agent-scoped exact compatibility dependency recorded in the
  install manifest.
- npm Agents select Node/npm in this order: explicit
  `VIBEX_AGENT_NODE_PATH`/`VIBEX_AGENT_NPM_PATH` configuration, system
  `node`/`npm` from `PATH`, then a downloaded Vibex-managed Node.js 22 runtime.
  Explicit and system candidates must be real files, `node --version` must be
  SemVer 22.0.0 or newer (22.19.0 or newer for Pi), and both version probes must
  succeed; rejection falls through to the next candidate without activating a
  partial installation.
- `uvx` Agents select `uv` in this order: explicit `VIBEX_AGENT_UV_PATH`, the
  system `uv` from `PATH`, then a Vibex-managed archive downloaded from the
  official Astral release endpoint. Every candidate must be a real file and
  pass `uv --version` with SemVer 0.5.0 or newer. Invalid explicit/system
  candidates are logged and skipped before managed fallback.
- Managed `uv` archives fetch the matching `.sha256` sidecar and verify the
  archive digest before extraction. Verified releases are cached side by side
  under the Vibex runtime root by detected version and platform; corrupt cache
  entries are discarded and rebuilt.
- `uvx` package installs use a Vibex-owned `UV_CACHE_DIR` and managed Python
  install directory. User/project `UV_*`, `PIP_*`, `PYTHONPATH`, and virtual
  environment settings are removed; the install uses the PyPI default index,
  disables keyring providers, and copies packages instead of linking them.
  Each package is installed into a Python 3.12 relocatable venv inside the
  staged Agent version. Vibex verifies installed metadata has the exact
  Registry version, every declared compatibility dependency has its exact
  version, and the console entry point is unambiguous. It then launches through
  a metadata-based Python launcher so staging publication does not leave
  absolute paths behind.
- npm always uses an isolated Vibex cache and blank user/global npm config,
  regardless of runtime source. The user and global config paths must be
  distinct: npm rejects one file assigned to both configuration levels as a
  duplicate load before package resolution begins. The install root is
  content-addressed by the selected runtime identity, publishes through
  staging, keeps healthy versions side by side, and only prunes old versions
  after the new command is durable. Archive paths, extraction budgets, and
  executable paths are bounded and traversal-safe.
- A usable installed SemVer may not be replaced by a lower Registry or latest
  channel SemVer.
  Exact-version cache hits are idempotent only when the install manifest also
  matches every Agent-scoped runtime compatibility dependency; an invalid or
  legacy cache entry is removed and rebuilt. Pending install/upgrade/uninstall
  rows are reconciled on the next startup using install-root, command-file, and
  manifest compatibility checks, not only a version field.
- Uninstall owns the cross-layer transition: it marks the operation pending,
  removes Agent config and authentication snapshots, removes managed files and
  the installation row, and leaves the Agent disabled/deleted. If a later step
  fails while the old command remains usable, the old command and prior
  `added`/`enabled` state are restored; otherwise the Agent remains removed
  with a bounded Failed state.
- The managed installation record is the source for the actual command and
  installed version. ACP runtime compatibility identity, event enrichers,
  versioned operation evidence, restore policy, and process reuse may use an
  exact static descriptor only when the command/version (and required runtime
  dependencies) exactly match it. Adjacent or latest Registry versions use a
  conservative dynamic identity and do not inherit old evidence.
- Authentication catalog cleanup belongs to the configuration service as well
  as the UI boundary, so a crash between the file operation and panel refresh
  cannot leave stale auth methods for a removed Agent.

### 4. Validation & Error Matrix

- Missing Registry/latest-channel mapping ->
  `capability/agent_managed_install_unavailable`; Vibex falls back to the
  external CLI path.
- Registry parse, unsupported platform, missing checksum, invalid archive,
  canonical npm source, integrity, lockfile, or executable mismatch -> a
  structured validation/capability error; no partial install is activated.
- Invalid npm/PyPI latest metadata, a Kiro manifest/download version mismatch,
  a missing trusted package setup script, or a missing private companion CLI
  fails closed without probing a user-global Agent command.
- Download or extraction timeout -> bounded process error and a persisted
  `Failed`/`UpdateAvailable` state suitable for retry.
- Registry downgrade candidate on the channel target ->
  `conflict/agent_install_downgrade_rejected`. The verified-version target is
  exempt by design; it is the one path whose whole purpose is to go backwards.
- Rollback for an Agent whose catalog entry is `manual` ->
  `capability/agent_verified_version_unavailable`.
- Rollback for an Agent whose platform distribution is a binary archive or the
  Kiro manifest -> `capability/agent_verified_version_unsupported`. Neither
  carries a version to swap, so no partial or mislabelled install is written.
- Missing, unexecutable, malformed, pre-22 Node/npm, or pre-22.19 Node/npm for
  Pi -> reject that candidate and continue through system then managed runtime
  fallback.
- Missing, unexecutable, malformed, or pre-0.5 `uv` -> reject that candidate
  and continue through system then managed runtime fallback. Missing or
  non-exact `uvx` package specs, installed-version mismatches, and ambiguous
  console entry points fail closed without activating a partial install.
- Missing or mismatched Agent-scoped runtime dependency in an otherwise usable
  same-version install -> `UpdateAvailable` and rebuild; do not report it as
  current based on the Agent version alone.
- Identical `npm_config_userconfig` and `npm_config_globalconfig` paths -> an
  invalid internal command configuration; construct distinct blank files and
  do not rely on npm to accept the duplicate load.
- Interrupted operation or unusable command/root -> recovery marks the row
  failed and does not re-enable a missing process.
- Uninstall failure -> preserve the old usable command and configuration when
  possible; never leave an enabled Agent pointing at deleted files.
- A second operation for the same Agent while one is pending -> keep the first
  task and show/retain the same-Agent pending state; do not replace its task
  handle. An operation for a different Agent -> admit it immediately unless it
  waits on the exact same Registry/runtime/download resource key.

### 5. Good/Base/Bad Cases

- Good: clicking Add shows Downloading, verifies the package, enables the
  Agent, detects its authentication methods, and leaves provider profiles and
  native Agent homes untouched.
- Good: Upgrade publishes a new side-by-side version, records the actual
  version in runtime identity, and keeps the old version available until the
  new command is active.
- Base: opening Config Center reads the cached installation state without
  downloading; an explicit Check for updates refreshes the Registry and any
  applicable official latest CLI channel.
- Good: an Agent installed ahead of Vibex's pin offers Roll back with the
  verified version beside the installed one; rolling back installs that exact
  version, the offer disappears because the pin now equals what is installed,
  and the next update check may legitimately report a newer version again.
- Base: an Agent installed at the pinned version, one distributed only as a
  binary archive, and one with a `manual` catalog entry show no Roll back
  action at all.
- Good: removing an Agent deletes its command, installation row, and auth
  catalog; a later startup does not reinstall it unless the user adds it again.
- Good: Codex can continue downloading while Claude is toggled or checked; each
  row shows only its own loading/disabled state, and both completions reconcile
  through fresh authoritative snapshots.
- Base: two actions targeting Codex are serialized, and two installs that need
  the same managed Node archive serialize only the shared runtime/cache step.
- Bad: activate an Agent before checksum/lock verification, use npm's global
  state, assign one blank npm config file to both user and global levels,
  accept an unprobed or pre-22 Node/npm candidate, silently downgrade, accept
  an unprobed or pre-0.5 `uv`, install a ranged/URL `uvx` package, or restore
  an old exact compatibility workaround for a newer binary.
- Bad: store one global Config Center Agent mutation or hold one global install
  mutex across every Agent operation; either makes unrelated Agent controls and
  work wait behind a long download.

### 6. Tests Required

- `cargo test -p vibex-desktop-runtime agent_install` covers cache repair,
  canonical npm sources, lockfile identity, checksum/archive limits, SemVer
  downgrade rejection, explicit/system/managed Node selection and fallback,
  malformed/old Node rejection, distinct empty user/global npm configs,
  Pi's dual-package lock, latest runtime companion, and local launcher,
  Amp latest companion binding, Kiro manifest platform selection, generated
  Node launcher syntax, Minion's exact ACP runtime dependency and legacy
  same-version manifest repair,
  explicit/system/managed `uv` selection and fallback, exact `uvx` and Hermes
  `[acp]` extra parsing, metadata entry-point validation, relocatable Pythoncache recovery, interrupted recovery, and uninstall cleanup.
- `cargo test -p vibex-core agent_config` covers the rollback offer: an npm or
  uvx installation on a version other than the pin offers it, the pinned
  version itself, a binary distribution, an unpinned Agent, and a
  not-installed or external state do not.
- `cargo test -p vibex-desktop-runtime repinned_specs` and
  `pinning_to_the_verified_version` cover the version swap: a leading npm
  scope, a uvx extras suffix, both uvx separators, the unchanged channel
  target, and `agent_verified_version_unavailable` for an unpinned Agent.
  The repinned spec must still parse against its own entry version.
- `cargo test -p vibex-config-switch agent` covers removal of runtime and auth
  snapshots plus managed command/version matching.
- `cargo test -p vibex-agent-acp runtime` covers dynamic managed identities,
  conservative event/pool/restore/evidence behavior, and exact external
  descriptor compatibility.
- Desktop management tests cover Add loading, upgrade loading, rollback
  loading, failed-install detail rendering, and Agent registry refresh events.
- `cargo test -p vibex-desktop agent_mutations_are_keyed_by_their_target_agent
  --locked` asserts every concurrent Agent mutation maps to its target id and
  unrelated ids remain independently actionable.
- `cargo test -p vibex-desktop-runtime
  agent_operation_locks_only_serialize_the_same_agent --locked` holds one Agent
  guard, asserts another Agent acquires immediately, then asserts the queued
  same-Agent guard resumes only after release.

### 7. Wrong vs Correct

#### Wrong

```rust
command
    .env("npm_config_userconfig", &blank_config)
    .env("npm_config_globalconfig", &blank_config);
```

npm exits during configuration loading because the same path is assigned to
two configuration levels.

#### Correct

```rust
command
    .env("npm_config_userconfig", &blank_user_config)
    .env("npm_config_globalconfig", &blank_global_config);
```

Both files are private and empty, so the selected explicit, system, or managed
Node/npm runtime stays isolated without triggering npm's duplicate-load guard.

#### Wrong

```rust
self.mutation = Some(ManagementMutation::AgentInstall(agent_id));
let _guard = self.global_install_lock.lock().await;
```

One long Agent download disables every Agent row and queues unrelated work.

#### Correct

```rust
self.agent_mutations.insert(agent_id.clone(), mutation);
let _guard = self.acquire_operation(format!("agent:{agent_id}")).await;
```

The target Agent stays internally serialized while other Agent ids retain their
own UI state and operation lock. Shared artifacts use their own resource keys.

## Scenario: ACP Managed Adapter Compatibility Registry

### 1. Scope / Trigger

- Trigger: Vibex launches a Claude/Codex ACP runtime through a managed adapter
  instead of a built-in SDK route.
- This is a provider-configuration contract because the selected Agent,
  adapter package, exact version, resolved runtime dependency, command, install
  root, health probe, and capability evidence all decide whether the runtime may
  become ready.

### 2. Signatures

```text
AcpCompatibilityRegistry::builtin()
  -> AcpCompatibilityRegistry

AcpCompatibilityRegistry::by_agent(agent_id: &AgentId)
  -> Option<&AcpAgentCompatibility>

AcpCompatibilityRegistry::by_adapter(adapter_id: &AcpAdapterId)
  -> Option<&AcpAgentCompatibility>

ManagedAcpAdapterStore::new(root, npm, node)
ManagedAcpAdapterStore::install_or_verify(descriptor)
  -> VerifiedAcpAdapterInstallation {
       adapter_id,
       adapter_version,
       compatibility_identity,
       binary_identity,
       command
     }

VerifiedAcpAdapterActivation::verify(
  descriptor, installation, health_report, bridge_contract_report,
) -> VerifiedAcpAdapterActivation

BridgeContractReport {
  schemaVersion: 2,
  status,
  adapters: AdapterContractReport[]
}
```

### 3. Contracts

- Registry is the single source of truth for managed ACP adapter package names,
  exact adapter versions, npm integrity, trusted HTTPS registry origin, bin
  names, Node requirements, command variants, and baseline capability policies.
- Built-in managed descriptors are exact baselines: Claude
  `@agentclientprotocol/claude-agent-acp@0.71.0` with bin
  `claude-agent-acp`; Codex `@agentclientprotocol/codex-acp@1.8.0` with bin
  `codex-acp`.
- Codex compatibility identity must include the exact resolved
  `@openai/codex` runtime package from the managed install lock tree, for
  example `adapter=codex-acp@1.8.0;runtime=@openai/codex@0.152.1`.
- `codex-acp@1.8.0` declares `@openai/codex ^0.152.0`, and the managed pin
  `0.152.1` satisfies that range, so the descriptor no longer needs an npm
  override. Registry validation rejects an override while the pin is inside
  the declared requirement (`acp_registry_runtime_dependency_override_unnecessary`);
  the flag returns only if a future pin falls outside the adapter's declared
  range.
  Verification requires both the top-level runtime and every nested lock-tree
  occurrence to match the managed pin, integrity, and trusted registry source.
- A Codex profile with an available API-key reference projects the configured
  provider env key plus `CODEX_API_KEY`, `MODEL_PROVIDER`, and the non-secret
  adapter control value `DEFAULT_AUTH_REQUEST={"methodId":"api-key"}` into the
  child process. Secret values remain child-only and never enter typed ACP
  config, diagnostics, process fingerprints, or logs.
- Managed installs must be under a caller-owned absolute Vibex root, use
  staging plus verified publish, pass the descriptor origin explicitly through
  `npm --registry`, use exact dependencies and `--ignore-scripts`, and must not
  write global npm state, user home native config, or provider profile secrets.
- A registry origin is a credential-free HTTPS origin with no path, query, or
  fragment. Adapter and runtime-dependency `package-lock.json` entries must
  contain a `resolved` tarball URL whose origin and canonical package artifact
  path exactly match that descriptor origin, package, and version. Git, file,
  path, alternate-origin, missing-source, and UI-supplied sources fail closed.
- Install verification reads real `package.json`, `package-lock.json`, bin
  target metadata, dependency versions, dependency integrity, and Node
  requirements. Command output alone is not sufficient evidence.
- Capability resolution priority is `NegotiatedRuntime > ObservedRuntime >
  VersionedRegistry > DeclaredProfile > ConservativeDefault`. An observed
  negative for one ACP operation overrides static positives only for that
  operation and only for the matching identity/generation.
- Quirks, config aliases, and event enricher factories match exact
  compatibility identity. Adjacent versions must not inherit workarounds.
- Real Bridge Version Contract evidence is required before a managed baseline is
  treated as verified. Mock/fixture reports may test aggregation logic, but
  cannot validate production baselines.
- A version is activatable only through `VerifiedAcpAdapterActivation`. Install,
  health, and real contract evidence must describe the same adapter, version,
  compatibility identity, and binary identity. Verification recomputes the
  contract summary from the descriptor case matrix and case results; it never
  trusts a mutable public `gatePassed` field by itself.

### 4. Validation & Error Matrix

- Duplicate `AgentId` or `AcpAdapterId` registration -> validation error.
- Unknown managed agent lookup -> no descriptor; do not fall back to Claude,
  Codex, or a generic ACP descriptor.
- Relative install root or unsafe adapter/package path segment -> validation
  error before filesystem mutation.
- Non-HTTPS, credentialed, non-origin registry URL ->
  `validation/acp_registry_origin_invalid` before npm spawn.
- Adapter package/version/integrity/bin mismatch -> validation or process error;
  installation is not runtime-ready.
- Missing or mismatched lock `resolved` URL ->
  `validation/acp_managed_package_resolved_missing` or
  `validation/acp_managed_package_source_mismatch`; installation is not
  published or activated.
- Codex resolved `@openai/codex` version/integrity mismatch -> validation or
  process error; compatibility identity is rejected.
- `node --version`, adapter `--version`, or ACP `initialize` timeout/exit/wrong
  metadata -> structured health failure with bounded redacted diagnostics.
- Required Bridge Contract case fails or is blocked -> gate fails.
- Install/health/contract identity mismatch ->
  `validation/acp_adapter_activation_identity_mismatch`.
- Fixture evidence, forged summary, or recomputed failed case ->
  `capability/acp_adapter_activation_contract_gate_failed`.
- `when_advertised` Bridge Contract case is not advertised -> case is skipped;
  once advertised, failure fails the gate.

### 5. Good/Base/Bad Cases

- Good: Claude `0.71.0` installs in the managed root, verifies the lock/bin
  metadata and npm origin, passes health probe and the real contract, then
  produces activation evidence for identity
  `adapter=claude-agent-acp@0.71.0`.
- Good: Codex `1.8.0` resolves `@openai/codex@0.152.1`; changing that runtime
  version changes compatibility identity and invalidates stale evidence.
- Base: `session/set_model` or `session/fork` is `not_advertised`; the contract
  report records a skip only when the descriptor marks it `when_advertised`.
- Bad: using `codex-acp@1.8.0` alone as the compatibility identity while
  ignoring the resolved `@openai/codex` package.
- Bad: accepting a successful adapter `--version` command without checking
  package-lock source/integrity, bin containment, runtime dependency,
  initialize metadata, health identity, and recomputed contract cases.
- Bad: accepting an alternate registry or trusting `summary.gatePassed = true`
  when a required case is failed.
- Bad: using fixture/mock Bridge Contract output as proof that a production
  Claude/Codex baseline is verified.

### 6. Tests Required

- `cargo test -p vibex-agent-acp registry --lib` covers descriptor uniqueness,
  route keys, exact identity, capability priority, quirks, and contract matrix.
- `cargo test -p vibex-agent-acp managed_adapter --lib` covers isolated install
  verification, explicit registry argument, resolved-source origin/path,
  lock metadata, bin containment, dependency mismatch, health probe failures,
  and concurrent publish winners.
- `cargo test -p vibex-agent-acp adapter_activation --lib` covers exact identity
  joins, real-evidence enforcement, forged summary rejection, and required-case
  recomputation.
- `cargo test -p vibex-agent-acp bridge_contract --lib` covers report schema,
  required vs `when_advertised` aggregation, blocked cases, and explicit
  capability parsing.
- `pnpm smoke:acp:bridge-contract --output <task report>` must generate the
  real schema-v2 baseline evidence for Claude/Codex and pass redaction scans.
- `cargo test -p vibex-agent`, `cargo check --workspace --all-targets`, and
  `git diff --check` must pass after changing route/export surfaces.

### 7. Wrong vs Correct

#### Wrong

```rust
let identity = format!("adapter=codex-acp@{}", adapter_version);
if command("--version").success() {
    mark_runtime_ready();
}
```

#### Correct

```rust
let verified = store.install_or_verify(descriptor).await?;
let identity = verified.compatibility_identity();
probe.node_version().await?;
probe.adapter_version(&verified).await?;
probe.initialize(&verified).await?;
let activation = VerifiedAcpAdapterActivation::verify(
    descriptor,
    &verified,
    &health,
    &contract,
)?;
```

Runtime readiness is based on registry intent plus managed install inspection
plus health/contract evidence, not on PATH lookup or command exit status.
