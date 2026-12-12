# ACP Runtime Callbacks and Adapter Contracts

This document defines the ACP adapter boundary, frozen wire schema contracts,
attachment ownership and native routing, permission and form-elicitation
callback loops, composer command discovery and execution, canonical event
normalization, empty completed turn handling, runtime configuration state and
operation gating, and session restore compatibility.

Related specifications:
- ACP runtime architecture: [acp-runtime.md](../../architecture/acp-runtime.md)
- Agent session protocol: [agent-session-protocol.md](./agent-session-protocol.md)
- ACP auth & terminal tools: [acp-auth-and-terminal.md](./acp-auth-and-terminal.md)
- Runtime options & per-Agent quirks: [acp-options-and-quirks.md](./acp-options-and-quirks.md)
- ACP Agent registry & process lifecycle: [acp-agent-registry.md](./acp-agent-registry.md)

## Provider Adapter Contracts

- `AgentManager::register_runtime` accepts only an exact ACP
  `AgentRuntimeRouteKey` and an `AgentProvider` whose kind is ACP. One active
  route is allowed per concrete Agent; missing or non-ACP routes fail closed.
- `crates/agent-acp` is the only online adapter boundary. Treat negotiated and
  compatibility-scoped capability evidence as authoritative.
- Model command, args, env, cwd template, models, modes, and disabled tools as
  ACP Provider configuration, not UI-specific settings or Native SDK options.
- On Linux, every ACP adapter, probe, and managed-install child spawned from an
  AppImage must remove launcher markers and package-only runtime paths from the
  inherited environment. Preserve host path-list entries in order, and apply
  explicit Provider environment overlays after sanitation so a configured
  value remains authoritative. In particular, AppImage `PYTHONHOME` and
  `PYTHONPATH` must never prevent host Python from importing its standard
  library in an Agent shell.
- The AppImage policy is `vibex_core::process_environment`, not an adapter-local
  rule, and it applies to every host binary the runtime launches — the ACP
  adapter, the terminal-shell child, the managed install, and the computer-use
  helper and `cua-driver` it starts. A driver that inherits the mount's
  `LD_LIBRARY_PATH` loads the bundle's `libglib`/`libdbus` against the host's
  D-Bus session and fails with `AccessibilityBridgeMissing` before reaching
  `org.a11y.Bus`. New spawn sites call the shared entry point instead of
  copying the key lists.
- A launch failure caused by a missing workspace must not be reported as
  `runtime_switch_configuration_unavailable`: that sentence sends the reader to
  the settings page for a problem that lives on disk. `resolve_workspace_cwd`
  raises `agent_workspace_missing` with the path in the message, and the
  temporary session root is recreated before resolution because its row
  outlives a `/tmp` sweep. A reader project directory is never recreated.
- ACP-native handles live in durable `RuntimeBinding` records and in-memory
  attachment state. Adapter-local `ProviderBinding` values may be synthesized
  from that exact current fence, but are never persisted as session authority.
- `crates/agent-claude` and `crates/agent-codex` own only read-only transcript
  import, pure-Serde parity replay, and fixture sanitization. They must not
  implement `AgentProvider`, depend on Native SDK crates, or provide online
  smoke binaries.
- Incoming ACP `session/request_permission` requests must be converted at the
  adapter boundary into provider-neutral `PermissionRequest` timeline events
  with bounded titles and details that preserve the adapter's text. Do not
  persist the raw ACP permission envelope; the structured fields are the
  record.
- If the adapter has not implemented a full provider-side approval callback
  lifecycle, it may conservatively cancel/deny the native ACP request only after
  recording the provider-neutral permission event and returning an incomplete
  turn so the Agent session can move to `needs_input`.
- Backend runtime gates must check provider capabilities before mutating
  permission state or attempting unsupported operations such as interrupt.
  Unsupported ACP operations return `capability/*_unsupported` errors instead
  of writing timeline/permission side effects first.
- Default validation must not start Claude, Codex, OpenCode, or another real
  ACP process. Real managed-Adapter startup belongs to explicit environment and
  login-gated smoke tasks.
- Unit tests for the ACP process environment boundary must cover mixed
  AppImage/host path lists, package-only Python overrides, removed launcher
  markers, and an unrelated inherited sentinel that remains untouched.

## Permissions

Permission requests are timeline events and durable records. They must include:

- The requested action and provider-native request id.
- Human-readable title and details.
- A risk category such as command, file change, patch, network, or custom tool.
- Project/workspace/session context.
- Allowed responses.
- Resolution metadata including responder device and timestamp.

Sensitive files such as `.env`, private keys, token files, and credential stores
default to asking the user even when the provider has a permissive mode.

## ACP Adapter Wire-Freeze And Conservative Capability Baseline

### 1. Scope / Trigger

- Scope: `crates/agent-acp` owns the generic ACP adapter boundary, schema
  wire-freeze, and deterministic event mapping.
- `crates/agent` remains provider-neutral and must not depend on ACP protocol
  or CLI dependencies.

### 2. Signatures

Rust adapter surface:

```text
AcpAgentProvider: AgentProvider
AcpAgentProvider::capabilities_static() -> ProviderCapabilities
AcpClient::create_session(AcpCreateSessionRequest) -> AcpSession
AcpClient::resume_session(ProviderBinding) -> AcpSession
AcpClient::send_turn(AcpSendTurnRequest) -> AcpTurn
AcpClient::resolve_permission(AcpPermissionResolution) -> ()
```

Workspace package:

```text
crates/agent-acp
```

### 3. Contracts

- `crates/agent-acp` pins the official
  `agent-client-protocol-schema = "=1.6.0"` crate and uses its explicit `v1`
  module for stable outbound request types. Do not reintroduce `sacp` as an
  indirect schema source.
- Schema upgrades must preserve Vibex's frozen wire contract:
  `initialize.clientCapabilities` retains the adapter extension keys `auth`,
  `mcpServers`, and plain `meta`; session MCP descriptors retain the Vibex
  shape; unknown prompt content blocks and tolerant inbound raw envelopes are
  never discarded.
- ACP is registered as an `AgentProvider` under an exact ACP
  `AgentRuntimeRouteKey`; `AgentManager` continues to own Vibex session state,
  durable `RuntimeBinding` authority, timeline append, permission persistence,
  and live-event fanout.
- `AcpAgentProvider::capabilities_static()` stays conservative as the static
  baseline (dynamic runtime capabilities are discovered through the capability
  probe in [acp-agent-registry.md](./acp-agent-registry.md)). Do not claim
  unsupported model lists, dynamic modes, permission resolution, interrupt, or
  tool features just because an individual fixture can emit those events.
- ACP-native identifiers may be stored only in the internal durable
  `RuntimeBinding`/attachment boundary. Adapter-local `ProviderBinding` values
  are synthesized from that current fence; secret-like values are omitted from
  persistence and diagnostics.
- ACP output must map into existing `TimelinePayload` variants. Unknown ACP
  event kinds become provider notices or redacted diagnostics, not new public
  timeline variants.
- Permission requests emitted through ACP use the existing `PermissionRequest`
  payload and move sessions to `needs_input` through `AgentManager`.
- For PATH-launched OpenCode in the supported `>=1.17.9, <2.0.0` range (last
  exercised against `1.18.11`), Vibex treats `opencode acp` as stdio
  newline-delimited JSON-RPC 2.0. The minimal executable flow is
  `initialize` with ACP protocol version `1`, `session/new` with
  `{ cwd, mcpServers: [] }`, then `session/prompt`; streamed chunks arrive as
  `session/update` notifications and must be mapped to provider-neutral
  timeline events or redacted diagnostics.
- OpenCode `session/new` may include optional `configOptions`, including a
  `model` category with current value and model options. Vibex may summarize
  those fields in redacted binding metadata and explicit smoke evidence, but
  must not persist the raw `session/new` payload or treat this runtime snapshot
  as the default Provider settings capability source.

### 4. Validation & Error Matrix

- Unregistered ACP provider -> `capability/provider_unregistered`.
- Unsupported ACP permission resolution on a fixture or static-only adapter ->
  `capability/acp_permission_resolution_unsupported`.
- OpenCode ACP initialize/session/prompt response shape mismatch ->
  `provider/acp_opencode_protocol_mismatch` or
  `provider/acp_opencode_handshake_unsupported` with response-key summaries
  only.
- Missing optional OpenCode model/config fields in `session/new` -> continue
  session creation when `sessionId` is present and record an unavailable
  redacted snapshot.
- ACP provider/process failures -> `provider/acp_*` or `process/acp_*` with
  redacted diagnostics.
- Secret-like binding metadata or native resume tokens -> omitted from persisted
  binding metadata/native fields.

### 5. Good/Base/Bad Cases

- Good: a deterministic ACP fixture drives a durable initial switch through
  `AgentManager`, commits a safe `RuntimeBinding`/attachment fence, emits
  provider-neutral timeline events, and can put the session into `needs_input`
  via a mapped permission request.
- Base: static ACP capabilities stay conservative so callers cannot assume
  unprobed runtime support before negotiation.
- Bad: UI code branches on raw ACP event payloads; `crates/agent` imports
  ACP-specific protocol crates; raw ACP payload dumps or secrets are stored in
  binding metadata.
- Bad: treating OpenCode `serve` HTTP behavior as evidence that the ACP adapter
  works; OpenCode ACP verification must exercise `opencode acp`.

### 6. Tests Required

- `cargo test -p vibex-agent-acp` must cover frozen wire serialization,
  conservative `capabilities_static()`, binding redaction, event mapping, and
  `AgentManager` fixture integration.
- `cargo test -p vibex-agent` must continue to pass to prove the
  provider-neutral manager and existing Mock behavior are not regressed.
- `pnpm check:rust` and `git diff --check` must pass.

## Scenario: ACP Session Attachment Ownership And Native Routing

### 1. Scope / Trigger

- Trigger: an ACP process creates, loads, prompts, updates, requests permission,
  creates a terminal, crashes, or is reused by more than one Logical Session.
- `AcpProcess` is a transport resource. Every session-scoped side effect must
  first resolve a `SessionAttachmentRegistry` fence; dedicated processes do not
  get a routing exception.

### 2. Signatures

```rust
SessionAttachmentAcquireKey {
    binding_id: RuntimeBindingId,
    native_session_id: Option<String>,
    process_instance_id: AcpProcessInstanceId,
    activation_generation: u64,
}

SessionAttachmentEventFence {
    binding_id: RuntimeBindingId,
    activation_generation: u64,
    process_instance_id: AcpProcessInstanceId,
    native_session_id: String,
}

SessionAttachmentRegistry::acquire(session_id, key, operation)
SessionAttachmentRegistry::activate(fence)
SessionAttachmentRegistry::route(process_instance_id, native_session_id, method)
SessionAttachmentRegistry::apply_current(fence, synchronous_operation)
SessionAttachmentRegistry::acquire_prompt(fence)
SessionAttachmentRegistry::mark_crashed(fence)
AcpProcess::request_with_registration_barrier(
  session/new | session/load | session/resume
)
```

Inbound session-scoped ACP envelopes:

```text
notification: session/update { params.sessionId, params.update }
request: session/request_permission { id, params.sessionId, ... }
request: terminal/create { id, params.sessionId, ... }
```

### 3. Contracts

- A live attachment is keyed by surrogate `RuntimeBindingId`; a
  `VibexSessionId` selects current attachment state but is never reused as the
  binding id.
- Opening or selecting a session for history inspection requests a Viewer lease.
  Viewer attachment may keep an already materialized runtime warm, but it must
  not create a process or restore a native session. Actual message/command work
  materializes through an internal worker lease; an Owner lease is reserved for
  clients that explicitly request runtime ownership.
- The native route lookup key is exactly
  `(AcpProcessInstanceId, native_session_id)`. Delivery then checks all four
  fence fields and requires the attachment to be committed and current.
- Same-key concurrent acquire executes `session/new` or `session/load` once.
  Different keys may run concurrently. Load/new run after process acquire and
  outside the process acquire lock; failed/losing attachment candidates release
  their `ProcessLease::attach()` reservation.
- An attachment record retains the exact normalized acquire key, including
  whether `native_session_id` was `None` or `Some(id)`. The final event fence
  cannot reconstruct that distinction, so existing-attachment de-duplication
  must compare the stored key instead of synthesizing a key from the returned
  native id.
- Per-key acquire locks are weak registry entries with RAII cleanup. Success,
  error, panic, waiter cancellation, and cancellation while the load/new future
  is running must all release the strong lock owner; later lookup prunes any
  dead weak entry so cancelled unique keys cannot grow the lock table.
- A created attachment starts `Prepared`. Prepared events are quarantined and
  have zero timeline/config/permission side effects; `activate` atomically
  inactivates the previous current attachment and commits the new generation.
- Missing, empty, unknown, old-process, old-native, old-generation, and
  old-binding events never fall back to a default or unique session. A request
  that needs an ACP response is cancelled or rejected immediately.
- Active turn sink/chunk state, tool-call merge state, available commands,
  model/mode/config state, pending permissions, and pending terminal-create
  requests belong to `AcpSessionAttachment`. `AcpProcess` owns only transport
  requests, initialization capabilities, child lifecycle, terminal host, and
  immutable launch metadata.
- Prompt admission uses the attachment prompt gate, revalidates the fence after
  waiting, claims the active turn, and enqueues `session/prompt` synchronously
  under `apply_current`. The prompt mutex is not held for the response round
  trip. An RAII guard clears prompt/turn/host-request state on error, timeout,
  or future cancellation.
- An async session-config response such as `session/set_model` or
  `session/set_config_option` re-enters `apply_current` before mutating model,
  mode, or config state; a response that became stale while awaiting I/O has
  zero attachment side effects.
- `session/new`, `session/load`, and `session/resume` use a bounded response
  registration barrier: after the response yields or confirms its native id,
  the stdout reader waits only until the exact route is registered and activated
  before reading immediately following notifications.
- An ACP Agent may publish `available_commands_update` before the corresponding
  registration response. While a registration-barrier request is pending, an
  update for an unknown exact native route is retained in a process-local map
  keyed by native session id, capped at 16 catalogs with latest-update-wins
  replacement. The validated response drains that catalog into the new
  attachment before route registration. Updates for an already registered
  pooled-session route are delivered normally, and every other unroutable event
  keeps the normal diagnostic path. The buffer does not infer identity or become
  process-global session authority.
- An Agent may also publish its catalog after the registration response. The
  reader barrier is released as soon as the route is registered, so that update
  can arrive while a prepared attachment is not yet committed. The command
  catalog (`available_commands_update`) is then applied at that exact fence
  instead of being quarantined: Agents publish it outside turns and never replay
  it, so quarantining leaves a rebuilt attachment reporting an empty command
  catalog for its whole lifetime. Ordered turn events keep the committed-only
  quarantine.
- Config-option updates (`config_option_update`/`config_options_update`) are
  state-only too, but they rewrite the runtime configuration state — revision
  and applied generation — that an in-flight `apply_session_config` fences on.
  The DeepSeek Harness bridge publishes one while it answers `session/set_mode`,
  so applying it to the prepared attachment would stale-confirm the very
  mutation that asked for the mode. They keep the committed-only quarantine
  while the attachment is prepared; the confirmed mutation owns the effective
  values, and Agents whose option set only arrives as a trailing update
  (Copilot) are folded in by the registration path that arms the initial probe
  slot before `session/new`.
- Each created attachment subscribes to `ProcessLease::subscribe_crashes()`
  before load/new. Broadcast plus process snapshot closes the registration race;
  `mark_crashed(fence)` makes fan-out idempotent. Detach removes the route before
  cancelling state and decrements exactly one process reservation.
- Debug output masks prompt/env values and represents native session ids as a
  short SHA-256 fingerprint. Fence, route diagnostics, terminal request Debug,
  and OpenCode stderr diagnostics must not contain the raw id.

### 4. Validation & Error Matrix

- Empty attachment native id -> `validation/acp_attachment_native_session_id_empty`.
- Operation returns a different expected native id ->
  `conflict/acp_attachment_native_session_mismatch`.
- Live binding has a different acquire key ->
  `conflict/acp_attachment_key_conflict`.
- Same binding/process/generation but a different expected native id, including
  `None` versus `Some(id)`, -> `conflict/acp_attachment_key_conflict` before the
  load/new closure runs.
- Cancelled attachment acquire -> no attachment, route, or live key-lock entry;
  the exact key remains retryable.
- Duplicate `(process, native)` route ->
  `conflict/acp_native_session_route_conflict`; original route remains.
- Missing event `sessionId` -> process diagnostic
  `acp_event_session_id_missing`; requests fail closed.
- Empty event `sessionId` -> process diagnostic `acp_event_session_id_empty`.
- Unknown process/native route -> process diagnostic
  `acp_event_session_route_unknown`.
- Pre-response `available_commands_update` for an unknown native route while a
  registration request is pending -> bounded pending catalog with no
  `acp_event_session_route_unknown` warning; without that pending request it is
  an ordinary unroutable diagnostic.
- More than 16 pending command catalogs -> evict the oldest native-session
  catalog; never grow process memory without a bound.
- Binding or generation mismatch -> process diagnostic `acp_event_fence_stale`.
- Prepared attachment -> quarantine `acp_event_attachment_prepared`, except for
  `available_commands_update`, which applies at the same fence. A
  `config_option_update` that arrives while `apply_session_config` is in flight
  must not be applied to the prepared attachment: it would bump the runtime
  configuration revision and turn the mutation's confirmation into
  `acp_session_config_confirmation_stale`.
- Non-current/inactive attachment -> `acp_attachment_not_current` or
  `acp_event_attachment_inactive`.
- Second active prompt -> `conflict/acp_turn_already_running`.
- Activation generation regression ->
  `conflict/acp_attachment_generation_regression`.

### 5. Good/Base/Bad Cases

- Good: two native sessions on one verified pooled process interleave updates,
  model state, permissions, and interrupts; each modifies only its attachment.
- Good: Codex ACP announces `/compact` before answering `session/new`; the
  created attachment exposes `/compact` through live command discovery.
- Base: one pooled session has a committed route while another is registering;
  a command update for the committed session is delivered there, not captured
  by the pending-registration buffer.
- Good: process crash broadcasts once; both affected attachments receive one
  recoverable error carrying their own fence, then a rebuild uses a newer
  generation and rejects late old-process events.
- Base: concurrent duplicate acquire returns `Existing`; its extra process
  reservation is detached without closing a pooled process still in use.
- Base: a permission request has no recognized native id; Vibex returns
  `cancelled` and records only a bounded process diagnostic.
- Bad: `AcpProcess` stores a default native id or first `VibexSessionId` and
  routes a missing-id update to it.
- Bad: permission/tool/config maps are keyed only by native id in process-global
  state, allowing pooled sessions to drain or merge each other's state.

### 6. Tests Required

- Registry unit tests assert same-key at-most-once, exact expected-native key
  comparison, different-key parallelism, error/cancellation retry and lock
  cleanup, binding/route conflict, and original-route preservation.
- Fence tests independently mutate binding, generation, process instance, and
  native id; every mismatch must have zero attachment side effects.
- Prompt tests assert same-attachment conflict, different-attachment isolation,
  replacement while waiting, enqueue fence atomicity, and future-cancellation
  cleanup.
- Mock ACP integration asserts pooled update/model/tool/permission isolation,
  target-only interrupt/close, missing/unknown dedicated routing rejection, and
  terminal/permission fail-closed responses.
- Mock ACP registration tests send `available_commands_update` before successful
  `session/new`, `session/load`, and `session/resume` responses and assert each
  created attachment exposes the command; unit tests assert the pending catalog
  remains capped at 16 and a repeated native-session update replaces its earlier
  value.
- Crash tests assert registration-race coverage, single fan-out per attachment,
  exact reservation decrement, rebuild generation increment, and rejection of
  late old-process events.
- Leak tests scan Registry Debug, ACP debug log, OpenCode stderr error Debug, and
  terminal request Debug for raw native ids, prompt text, env values, tokens,
  and secrets.

### 7. Wrong vs Correct

#### Wrong

```text
session/update without sessionId
  -> process.default_native_session_id
  -> process.active_turns[native]
```

#### Correct

```text
raw ACP envelope(processInstanceId, params.sessionId)
  -> SessionAttachmentRegistry native route
  -> full four-field fence + committed/current check
  -> attachment-local normalization/state update
  -> otherwise quarantine or bounded process diagnostic
```

#### Wrong

```rust
// The returned fence loses whether acquire expected None or Some(native_id),
// and a strong map entry survives future cancellation.
existing.fence == fence_rebuilt_from(&requested_key, &existing.fence.native_session_id)
acquire_locks: HashMap<SessionAttachmentAcquireKey, Arc<Mutex<()>>>
```

#### Correct

```rust
existing.acquire_key == requested_key
acquire_locks: HashMap<SessionAttachmentAcquireKey, Weak<Mutex<()>>>
// Each acquire owns an RAII guard that removes the matching weak entry when
// the final strong lock owner exits, including cancellation paths.
```

#### Wrong

```text
available_commands_update before session/new response
  -> exact route missing -> unroutable diagnostic -> discard
response -> register route -> command catalog stays empty
```

#### Correct

```text
registration request pending + unknown exact route + available_commands_update
  -> bounded pending catalog[nativeSessionId]
response validates nativeSessionId
  -> drain catalog into attachment -> register/activate route -> release barrier
```

#### Wrong

```text
available_commands_update after session/new response, prepared durable rebuild
  -> route registered, attachment prepared -> quarantine -> discard
commit -> attachment reports Some([]) -> composer loses every slash command
```

#### Correct

```text
available_commands_update after session/new response, prepared durable rebuild
  -> route registered, attachment prepared, state-only update
  -> apply at the exact fence -> commit keeps the announced catalog
```

#### Wrong

```text
config_option_update published before the session/set_mode response,
prepared durable rebuild
  -> route registered, attachment prepared, config-option update applied
  -> runtime config revision +1 -> set_mode response confirms against the old
     revision -> acp_session_config_confirmation_stale
  -> runtime_switch_configuration_unavailable, session stays on its previous
     runtime
```

#### Correct

```text
config_option_update published before the session/set_mode response,
prepared durable rebuild
  -> route registered, attachment prepared -> config-option update quarantined
  -> apply_session_config confirms the requested field -> commit publishes the
     new effective mode
```

## Scenario: ACP Permission Callback Loop

### 1. Scope / Trigger

- Trigger: An ACP agent sends `session/request_permission` while a Vibex turn is
  streaming, and the user resolves that request through Vibex.
- This is a cross-layer contract because a native JSON-RPC request flows through
  `AcpRuntimeClient`, `AcpAgentProvider`, `AgentManager`, permission storage,
  persisted timeline items, and UI/remote resolution commands.

### 2. Signatures

ACP runtime:

```text
agent -> Vibex JSON-RPC:
session/request_permission {
  id,
  params: {
    sessionId,
    toolCall?,
    options?: [{ optionId | id, name | label, kind | type }]
  }
}

AcpClient::resolve_permission(AcpPermissionResolution {
  binding: ProviderBinding, // synthesized from current RuntimeBinding fence
  resolution: PermissionResolution
}) -> ()
```

Provider-neutral manager:

```text
AgentManager::resolve_permission(ResolvePermissionRequest)
  -> TimelineItem

PermissionRepository::insert_request(PermissionRequest)
PermissionRepository::resolve(PermissionResolution)
PermissionRepository::pending_for_session(VibexSessionId)
```

### 3. Contracts

- Every ACP permission request must allocate one stable Vibex `RequestId` and
  persist it as both the timeline permission `id` and ACP
  `provider_request_id` when no better native id exists.
- `AcpSessionAttachment.pending_permissions` owns the native JSON-RPC `id`,
  parsed ACP option summaries, and attachment fence until exactly one
  resolution, cancellation, detach, or process crash drains it.
- `PermissionRequest.response_options` persists every recognized ACP option as
  `{ optionId, label, response }` in Agent order. `label` is the bounded Agent
  display name, preserved as written; `response` is the provider-neutral semantic kind.
  `allowed_responses` remains the compatibility fallback for old records and
  non-ACP permission producers.
- UI clients render `response_options` when non-empty and return the selected
  `optionId` as `PermissionResolution.provider_resolution_id`. They must not
  collapse multiple options with the same semantic response: an Agent may offer
  both a session-wide allow and a command-prefix allow as distinct
  `allow_always` options.
- Timeline permission payloads must include the details for tool kind, tool-call
  id, raw input summary, option kinds, or source exactly as the Agent supplied
  them. Bound the length; do not keyword-filter the text.
- `Approve` prefers `allow_once`, then `allow_always`; `AlwaysAllowForSession`
  prefers `allow_always`, then `allow_once`; `Deny` prefers `reject_once`, then
  `reject_always`. Option aliases such as `approve`, `deny`, and hyphen/space
  variants must be normalized before selection.
- If no compatible ACP option exists, Vibex must answer the native request with
  `{ "outcome": { "outcome": "cancelled" } }` rather than hanging the agent.
- Duplicate resolution attempts are idempotent: storage may append an audit
  timeline resolution item, but the native ACP JSON-RPC response must not be
  sent more than once.
- Permission resolution reloads the Logical Session's current durable
  selection/binding/generation and validates the exact ACP attachment before
  synthesizing the adapter-local binding. It does not read a legacy session
  provider binding or resolve by ProviderKind.
- While a permission is pending, the provider turn remains running or the
  session remains `needs_input`; once the permission is resolved and the agent
  finishes streaming, the session settles to `idle`.
- Resolving a permission or elicitation may settle the session to `idle` only
  when no user-input request is still pending **and** no provider turn is still
  in flight. The persisted state cannot carry that second fact: a mid-turn card
  parks the state in `needs_input` while the turn keeps streaming, so the state
  alone cannot tell "the turn is over" from "the turn is blocked on this card".
  A resolution that settles early unblocks auto-continue, whose next prompt the
  ACP attachment rejects with `acp_turn_already_running`; the recoverable error
  then re-arms the loop and the turn does not finish. When the turn is still in
  flight, a `needs_input` session returns to `running` and the turn settles the
  session when it completes.
- Turn interrupt, session close, process shutdown, process exit, or missing
  active turn sink must drain pending ACP permissions with a cancelled response
  where the child process is still reachable.
- Draining the native callbacks is not enough for an interrupt: the durable
  request rows must be resolved in the same step. Cancelling only the JSON-RPC
  callback leaves `permission_requests` / `elicitation_requests` rows `Pending`,
  so the provider turn that is still unwinding re-reads them at its own
  boundary and re-parks the session in `needs_input` immediately after the
  interrupt set it to `idle`. The row then keeps asking for an answer no surface
  can give, because no resolution item ever reaches a client. `interrupt`
  therefore resolves each still-pending request for the session — denying
  permissions with note `interrupted`, cancelling elicitations — and appends and
  publishes the matching `PermissionResolution` / `ElicitationResolution`
  timeline item before it settles the state. A request the reader answered
  concurrently already has a resolution and is skipped rather than clobbered.
- Control-plane answers are admitted by the runtime the session is executing
  on, not by the next prompt's admission gate. `resolve_permission`,
  `resolve_elicitation`, and `interrupt` require a durable current binding —
  effective selection present, `current_agent_id` matching the selection,
  `BindingState::Current`, the session's activation generation — and
  deliberately ignore the desired selection, `runtime_selection_status`, and
  `pending_switch_id`. A switch that is only waiting for the running turn has
  not moved anything yet, so the card it waits behind is still answerable; using
  the prompt gate here produced `session_runtime_not_ready` for every answer,
  the turn could never end, and the switch could never commit. `send_message`
  keeps the strict gate, because a new prompt really does have to run on the
  target runtime.
- A pending permission is a compare-and-set, not an absorbing write:
  `PermissionRepository::resolve` updates only `WHERE status = 'pending'` and
  returns `permission_request_not_pending` when it loses the race. Callers treat
  that as "somebody else owns the answer" — the interrupt drain skips the row
  and a reader's late submission appends an audit resolution item — instead of
  overwriting the first answer or failing the whole stop.
- A card can expire, and expiry is not a denial. Producers that wait on a card
  publish their deadline as `expires_at_ms` (browser and computer use already
  did). `AgentManager::expire_pending_user_input_requests` sweeps every row past
  its deadline onto `PermissionRequestStatus::Expired` with
  `resolution_json = NULL`, appends a System `PermissionResolution` with
  `response: deny` and note `expired` so every client drops the card, settles
  the session, and then asks the owning runtime to answer the native callback
  best-effort. The desktop runtime installs this sweep at startup
  (`DEFAULT_USER_INPUT_EXPIRY_INTERVAL`, one second); a manager without it keeps
  working, only without the lifecycle. A runtime switch waiting on
  `pending_permission` calls the same sweep through
  `ActiveWorkGate::expire_user_input`, so a card nobody can answer releases the
  wait instead of renewing the switch lease forever.

- A client-side pending-request index is a live-stream projection and can
  outlive the card it describes, because a drain path can cancel the native
  callback without a resolution item ever reaching a lagged client. A row may
  report `needs_input` from that index only while the persisted state can still
  be parked on it (`needs_input`, or `running` for a card that arrived mid-turn);
  once the session settled, failed, or closed, the persisted state wins. The
  index is also scoped to the live turn: a new prompt supersedes whatever the
  previous turn left unanswered, while a `steer` joins the running turn and
  supersedes nothing.
- A resolution settles its request for the whole session, not for the turn that
  happens to hold both items. A `steer` or interrupt splits the projected turn
  list, so the resolution a drain appends can land in the turn the steer opened
  while the card it answers stays in the earlier turn. Every client projection
  must therefore settle each turn's pending set against the session's
  resolutions, not only against the items that fall inside that turn.
- A permission banner and its dismissal must read one shared answer: the request
  is unresolved, not acknowledged, and the session's persisted state can still
  be parked on it. Recording a dismissal for a request the state can no longer
  answer hides the banner with nothing to bring it back, and rendering the
  banner from a wider set than the dismissal records brings it back on every
  frame. Both were the stuck "waiting for review" banner after an interrupt.

### 4. Validation & Error Matrix

- Unknown session -> `validation/session_not_found`.
- Missing/stale current RuntimeBinding or attachment fence ->
  `conflict/runtime_binding_missing` or a bounded ACP attachment mismatch; no
  native response is sent to another attachment.
- Provider does not support permission callbacks ->
  `capability/<provider>_permission_resolution_unsupported`.
- Permission request id is unknown ->
  `validation/permission_request_not_found`.
- Native ACP process is gone before first resolution ->
  `conflict/acp_permission_process_missing`.
- Duplicate native resolution after pending state was removed -> no-op success.
- Missing compatible ACP option for selected Vibex response -> cancelled ACP
  outcome response.
- Unknown option id, or an option id whose semantic response does not match the
  submitted response -> `validation/permission_response_option_invalid`; do not
  resolve the durable request or answer the native callback.

### 5. Good/Base/Bad Cases

- Good: ACP sends `session/request_permission`; Vibex persists a timeline
  permission with `provider_request_id`; user approves; runtime sends selected
  allow option once; the blocked turn continues and returns to `idle`.
- Good: User denies; runtime sends selected reject option once and timeline
  state records the denial.
- Good: ACP offers `Allow for session` and `Allow commands starting with cargo`
  as separate allow options; the UI preserves both labels and the runtime sends
  the exact selected option id.
- Base: User interrupts while permission is pending; runtime replies cancelled,
  sends `session/cancel`, and clears pending native state.
- Base: UI retries the same resolution due to reconnect or double-click; manager
  records the retry as audit if needed, and runtime does not send a second
  native JSON-RPC response.
- Bad: `AgentManager` updates storage but does not call provider
  `resolve_permission`, leaving the ACP child blocked forever.
- Bad: Runtime holds a pending-permission lock while writing to child stdin.
- Bad: Missing active turn sink leaves `session/request_permission` unanswered.
- Bad: `resolve_permission` settles the session to `idle` from a mid-turn card
  because the persisted state reads `needs_input`. Auto-continue then starts a
  second prompt against the live turn; the ACP prompt gate answers
  `conflict/acp_turn_already_running`, and because that error is recoverable the
  session flips to `error` and the countdown fires again.

### 6. Tests Required

- Runtime unit/integration tests with a mock ACP process must assert approve,
  reject, interrupt/cancel, duplicate resolution no-op, and process close paths.
- Manager-level tests must assert permission timeline persistence includes
  `provider_request_id`, `resolve_permission` delegates to the provider, and
  duplicate resolution succeeds without a second provider callback.
- Manager-level tests must assert that resolving a card recorded while a turn is
  still in flight leaves the session out of `idle` (and back in `running`), so a
  client's auto-continue cannot race a live turn; the completed turn then
  settles the session to `idle`.
- End-to-end ACP provider tests must assert a mid-turn permission blocks the
  turn until resolution, then streams post-resolution output and settles the
  session to `idle`.
- Regression tests must cover option normalization for `kind`, `type`, and
  `name` fields plus hyphen/space/case variants.
- Persistence and UI projection tests must assert option id/label/order survive
  database and timeline round trips. Runtime tests must assert exact-id
  selection and reject an id/semantic-kind mismatch.

### 7. Wrong vs Correct

#### Wrong

```text
session/request_permission -> persist timeline item -> immediately return cancelled
```

This surfaces a permission card but prevents the user decision from reaching the
ACP agent.

#### Correct

```text
session/request_permission
  -> pending_permissions[request_id] stores native rpc id + options
  -> timeline PermissionRequest(provider_request_id=request_id, response_options)
  -> UI returns the exact option id in provider_resolution_id
  -> AgentManager::resolve_permission
  -> AcpClient::resolve_permission
  -> JSON-RPC response selected/cancelled exactly once
  -> provider turn completes
```

## Scenario: ACP Form Elicitation Callback Loop

### 1. Scope / Trigger

- Trigger: any ACP Agent sends the unstable `elicitation/create` request with a
  session-scoped `form` while a turn is active.
- This contract spans ACP capability negotiation and typed schema decoding,
  provider-neutral Timeline/Core DTOs, SQLite request state, native and Remote
  mutation APIs, and the shared desktop/mobile workbench.
- Support is capability-based for every ACP Agent. It must not branch on
  Claude, Codex, OpenCode, or another Agent id.

### 2. Signatures

ACP transport:

```text
initialize.clientCapabilities.elicitation = { form: {} }

agent -> Vibex JSON-RPC:
elicitation/create {
  id,
  params: {
    message,
    mode: {
      form: {
        scope: { session: { sessionId, toolCallId? } },
        requestedSchema
      }
    }
  }
}

Vibex -> agent JSON-RPC result:
{ action: "accept", content } | { action: "decline" } | { action: "cancel" }
```

Provider-neutral service and storage:

```text
AgentProvider::resolve_elicitation(ProviderElicitationResolution {
  session_id,
  binding,
  execution_identity: { binding_id, activation_generation, model_id },
  resolution
}) -> ()
AgentManager::resolve_elicitation(ResolveElicitationRequest) -> TimelineItem
ElicitationRepository::insert_request(ElicitationRequest)
ElicitationRepository::resolve(ElicitationResolution) // pending-only CAS
ElicitationRepository::pending_for_session(VibexSessionId)

RemoteAgentRequest::ResolveElicitation {
  auth,
  request: ResolveElicitationRequest
} -> RemoteAgentResolveElicitationResponse { item }

elicitation_requests(
  request_id PRIMARY KEY,
  session_id REFERENCES agent_sessions,
  status,
  request_json,
  resolution_json,
  requested_at_ms,
  resolved_at_ms
)
```

### 3. Contracts

- The ACP schema dependency enables its `unstable` feature explicitly. Vibex
  advertises only `elicitation.form`; URL mode and non-session scopes are not
  claimed or inferred.
- Each admitted callback gets one Vibex `RequestId`. The attachment keeps the
  native JSON-RPC id in `pending_elicitations`; Timeline and SQLite keep only
  the provider-neutral request, fields, status, and optional `tool_call_id`.
- Decode string, finite number, integer, boolean, and enum-backed string-array
  fields. Deterministically project required membership, defaults, bounds,
  titles, descriptions, enum values, and enum labels. Durable numbers use
  canonical finite decimal strings so Core DTOs retain `Eq`; only the ACP
  adapter converts them back to JSON numbers.
- Pattern-constrained strings and recognized-but-unrenderable property types
  become `Unsupported` fields. A required unsupported field disables Accept but
  still permits Decline. A malformed, oversized, URL-mode, server-scoped, or
  otherwise unnormalizable request receives `cancel` immediately and creates no
  Timeline or database state.
- Admission is bounded to 32 pending callbacks per attachment, 32 fields per
  form, 64 options per field, 128 characters per field id, 512 characters per
  label, and 4096 characters per message/description.
- `ElicitationRequest` and `ElicitationResolution` are append-only Timeline
  variants. An unresolved request makes the Logical Session `needs_input`; the
  session returns to `idle` only when both pending permissions and pending
  elicitations are empty and no turn is running.
- Accept validates every required field, answer id, answer type, option value,
  uniqueness, length, numeric bound, and item-count bound. Decline and Cancel
  carry no answers.
- Resolution order is provider callback first, then the SQLite pending-only CAS
  and user Timeline append. A callback error leaves the durable request pending
  for retry. The ACP runtime removes its pending callback only after the JSON-RPC
  result enters the process write queue; a closed stdin leaves it retryable.
- `AgentManager` serializes resolutions by request id with weak async keyed
  locks. Therefore concurrent desktop/Remote answers cannot send one value to
  the Agent while persisting another; after the winner commits, losers receive
  `elicitation_request_not_pending` without a provider callback.
- The manager passes the exact durable binding id and activation generation to
  the ACP runtime. Before touching pending state, runtime matches that identity,
  native session id, and Provider Profile against the current attachment.
- Native desktop and shared mobile UI render the same typed fields and fence
  duplicate submissions per elicitation request. Agent mutation tasks are held
  by mutation request id so answering a form cannot cancel an in-flight send,
  permission response, or another elicitation response.
- Remote resolution is an interactive, idempotency-required mutation. It uses
  `ResolveElicitation` authorization, an elicitation-specific audit target, and
  validates nested session/request ids before manager dispatch.

### 4. Validation & Error Matrix

- Envelope request/session id mismatch ->
  `validation/elicitation_resolution_target_mismatch`.
- Unknown request -> `validation/elicitation_request_not_found`.
- Request already accepted/declined/cancelled or loses the SQLite CAS ->
  `conflict/elicitation_request_not_pending`.
- Accept omits a required field, names an unknown field, uses the wrong answer
  type, violates a bound, repeats a multi-select value, or selects an unknown
  option -> `validation/elicitation_answer_invalid` with bounded `fieldId`.
- Decline/Cancel includes answers -> `validation/elicitation_non_accept_answers`.
- ACP profile lacks callback support ->
  `capability/acp_elicitation_resolution_unsupported`.
- Current runtime binding/attachment is missing or stale -> bounded runtime or
  attachment conflict, including `acp_elicitation_attachment_mismatch`; never
  route by ProviderKind or guess another session.
- ACP process stdin is closed before the response is queued ->
  `process/acp_process_stdin_closed`; keep both native callback and durable row
  pending.
- Invalid/unroutable/unsupported inbound form, no active turn sink, or pending
  limit reached -> return ACP `cancel`; persist nothing.
- Remote device lacks approval authority or omits mutation idempotency -> deny
  before manager dispatch and emit no provider callback.

### 5. Good/Base/Bad Cases

- Good: a generic ACP Agent requests a required single choice plus optional
  text; desktop submits typed answers, the Agent receives one `accept`, and the
  persisted resolution matches it exactly.
- Good: stdin closes during response; the first submission fails, reconnect
  restores the write path, and retry sends the same pending callback once.
- Good: desktop and mobile submit different answers concurrently; one wins the
  request lock and both provider callback and Timeline contain that answer.
- Base: the form contains an optional unsupported field; UI identifies it as
  unavailable and can submit the supported required fields.
- Base: the form contains a required unsupported field; Accept is disabled but
  Decline remains available.
- Bad: detect `AskUserQuestion` by Agent name or tool title and synthesize a
  private UI payload instead of decoding ACP `elicitation/create`.
- Bad: remove the pending native RPC id before checking the process write result.
- Bad: use one GPUI task slot for send and elicitation mutations, so opening or
  answering the form drops the active send task.

### 6. Tests Required

- Core tests assert required/type/enum/bounds/multi-select validation, target
  matching, non-Accept answer rejection, and unsupported-pattern behavior.
- ACP protocol/runtime tests assert unstable capability serialization, typed
  form decoding, bounds, session routing, unsupported mode cancellation,
  accept/decline/cancel encoding, duplicate no-op, and callback preservation on
  write failure.
- Manager tests assert request persistence drives `needs_input`, provider
  failure remains retryable, concurrent conflicting resolutions deliver and
  persist one identical winner, and the final pending request returns to idle.
- Database tests assert migration 36, request/status round trip, pending query,
  resolution JSON, and pending-only CAS behavior.
- Backend/Remote tests assert capability exposure, nested id validation,
  approval authorization, audit target, interactive timeout, and mandatory
  mutation idempotency.
- Desktop-model and shared UI tests assert both Timeline kinds project, drafts
  validate before submit, duplicate submits are fenced per request, and native,
  Web, and mobile builds consume the same typed contract.

### 7. Wrong vs Correct

#### Wrong

```text
remove pending_elicitations[requestId]
-> ignore process.send(response) failure
-> resolve SQLite with whichever concurrent caller wins
```

#### Correct

```text
request-keyed manager lock
-> reload and validate pending durable request + exact runtime fence
-> queue ACP JSON-RPC response while native callback remains pending
-> remove native callback only after queue success
-> pending-only SQLite CAS + Timeline ElicitationResolution
-> release lock; later attempts observe not-pending
```

## Scenario: Composer Agent Command Discovery And Execution

### 1. Scope / Trigger

- Trigger: Agent composer command entry uses `/`, `@`, and `$` across Codex,
  Claude Code, ACP/OpenCode, prompts, skills, and workspace references.
- This is a cross-layer contract because Rust DTOs flow through
  `AgentManager`, typed Backend adapters, and the shared desktop composer.

### 2. Signatures

Provider trait:

```text
AgentProvider::discover_commands(AgentCommandDiscoverRequest)
  -> AgentCommandDiscoverResponse
AgentProvider::execute_command(handle, AgentCommandExecuteRequest, ProviderTurnRequest)
  -> ProviderTurnResult
AcpClient::list_session_commands(session_id)
  -> Option<Vec<AcpRuntimeCommand>>
```

Runtime / session service operations:

```text
agent_discover_commands(AgentCommandDiscoverRequest)
  -> AgentCommandDiscoverResponse
agent_execute_command(AgentCommandExecuteRequest)
  -> AgentCommandExecuteResult
```

Discovery request shape:

```text
AgentCommandDiscoverRequest {
  agent_id?,
  provider_profile_id?,
  session_id?,
  workspace_id?,
  trigger?,
  query?,
  limit?
}
```

Command discovery must use a concrete `agent_id`, or derive it from the
session's current durable selection. A Provider Profile id is required only
when the durable auth source is a Provider Profile; an Agent-account session
keeps `provider_profile_id=None`. ProviderKind is not part of the request and
cannot distinguish ACP Agents.

### 3. Contracts

- Provider slash commands must be emitted by the provider adapter with
  `source_kind=provider`, `trigger=slash`,
  `selection_behavior=insert`, and
  `execution_behavior=provider_command`.
- Selecting a provider command inserts command text only; it must not start a
  provider turn until the user sends.
- Send-time provider slash commands call `agent_execute_command`, which
  validates the current selection/binding/generation fence and delegates to
  the exact ACP route's `AgentProvider::execute_command`.
- Session-scoped slash discovery always calls the exact Agent provider even
  when its static `ProviderCapabilities.slash_commands` hint is false. Static
  capabilities may describe a pre-session fallback, but they must not hide a
  live Agent catalog.
- User slash prompts use `source_kind=prompt` and
  `execution_behavior=expand_prompt_and_send`.
- `$` skills and `@` references are insert-only in this contract and must not
  execute directly.
- No immediate `client_builtin` command is registered by default. Future
  immediate execution requires `source_kind=client_builtin`,
  `selection_behavior=execute_immediately`, and `destructive=false`.
- Desktop may merge workspace file references and local skill manifests at the
  desktop runtime layer, but provider commands stay owned by provider adapters.
- A live ACP `available_commands_update` catalog is authoritative for an
  attached session. `Some(commands)` means an attached authoritative catalog,
  including `Some([])`; `None` means no attachment exists, or the attached Agent
  never published a catalog, and either way permits a pre-session fallback.
  Before a Logical Session exists, the provider adapter
  may expose the built-in catalog of an exact pinned managed Adapter; the Codex
  fallback must match the selected `codex` Agent, a `codex-acp` launch shape,
  and a Profile with `slash_commands` enabled.
- Provider execution accepts only command text beginning with one `/name`
  token, requires an optional request `command_name` to match that token, and
  requires the current session catalog to advertise the same Provider slash
  command. Unknown or stale commands fail before `session/prompt`.
- The exact slash command text must begin the ACP prompt's first text block.
  A pending Context Bridge remains pending for the next ordinary turn and must
  not be prefixed to a provider slash command; adapters such as Codex recognize
  commands only at the beginning of that text block.
- ACP/OpenCode provider slash commands are profile-aware. Generic ACP profiles
  must not receive the OpenCode command catalog unless their typed profile
  config identifies an OpenCode-compatible runtime or catalog marker.

### 4. Validation & Error Matrix

- Current session does not advertise the requested Provider command ->
  `capability/acp_slash_command_not_available`; no provider turn.
- Non-slash provider command trigger -> `validation/provider_command_trigger_invalid`.
- Empty provider command text -> `validation/provider_command_empty`.
- Command text does not begin with one `/name` token ->
  `validation/provider_command_text_invalid`.
- Optional `command_name` differs from the text token ->
  `validation/provider_command_name_mismatch`.
- Direct execution of `skill` or `reference` -> `capability/agent_command_source_not_executable`.
- Unregistered immediate client built-in -> `capability/client_builtin_command_unregistered`.
- Missing session on execution -> `validation/session_not_found`.

### 5. Good/Base/Bad Cases

- Good: Claude Code `/review` is discovered as a provider command, inserted
  into the composer, edited by the user, and executed only after Send.
- Good: OpenCode ACP `/status` is discovered through the ACP adapter and
  executes by sending the slash command text through the ACP provider turn.
- Good: an Agent-account session with a stale static slash capability still
  exposes its live `/review` catalog with no unrelated Provider Profile id.
- Base: an attached Agent publishes an empty live catalog; discovery returns no
  provider commands and does not revive a static Codex fallback.
- Bad: UI hard-codes Claude/Codex/OpenCode commands without provider adapter
  participation.
- Bad: Selecting `/review` immediately starts execution before the user presses
  Send.
- Bad: Multiple ACP sources share one ProviderKind-based static catalog when
  their command sets diverge; discovery must remain Agent/auth-source-aware.
- Bad: prefix a Context Bridge before `/review`, causing the Agent to parse the
  request as ordinary conversation text.

### 6. Tests Required

- Provider adapter tests assert deterministic command discovery for every
  static catalog added.
- Codex ACP tests assert the pinned built-in catalog is available with no
  `session_id`, live session commands replace that fallback, an explicitly
  empty live catalog suppresses it, and Generic ACP Profiles never inherit it.
- Manager tests assert a session catalog is queried despite a false static
  slash capability, Agent-account discovery preserves a null Profile id,
  unknown commands do not reach the provider, and valid command text reaches
  `execute_command` unchanged. Parser tests cover missing, empty, nested, and
  argument-bearing slash tokens.
- Desktop runtime tests assert `$` local skills and `@` references are merged
  without duplicating provider entries.
- Desktop UI tests assert canonical `crates/core` DTOs are consumed and command
  selection remains insert-only.
- Manual UI smoke covers in-session composer and new-session composer for `/`,
  `@`, and `$`.

### 7. Wrong vs Correct

#### Wrong

```rust
// UI-local hard-code bypasses provider capability and execution validation.
if agent_id == "claude" {
    suggestions.push(ComposerSuggestion::immediate("/review"));
}
```

#### Correct

```text
composer -> agent_discover_commands -> AgentManager -> live AgentProvider catalog
selection -> insert text only
send -> validate current catalog -> preserve pending bridge
  -> AgentProvider::execute_command with first text block beginning `/name`
```

## Scenario: ACP Canonical Event Normalization And Raw Extensions

### 1. Scope / Trigger

- Trigger: an ACP live `session/update` or adapter transcript record needs to
  become an authoritative provider-neutral Timeline event.
- `crates/agent-acp/src/events.rs` owns semantic normalization. Runtime,
  transcript import, and UI code must not independently parse provider tool
  kind strings.

### 2. Signatures

```text
AgentEventInput { source, compatibilityIdentity, nativeEventId, toolName,
  title, status, rawInput, outputSummary, rawOutput, content, locations, meta }
AgentEventEnricher::enrich(input) -> Vec<CanonicalAgentEvent>
CanonicalAgentEvent = AgentMessage | Reasoning | Plan | ToolCall |
  CommandExecution | FileOperation | WebSearch | TodoUpdate | Collaboration |
  ImageGeneration | PermissionRequest | SystemNotice
normalize_agent_event(enricherKind, input) -> Vec<NormalizedAgentEvent>
stable_event_correlation_id(identity, nativeEventId, canonicalKind, ordinal)
  -> String
```

`ToolCallPayload`, `CommandPayload`, `FileOperationPayload`, `WebSearchPayload`,
`TodoUpdatePayload`, `CollaborationPayload`, and `ImageGenerationPayload` may
carry `rawExtension?: AgentEventRawExtension`. Absence preserves legacy JSON.

### 3. Contracts

- Exact Compatibility Registry identity selects Claude, Codex, or Passthrough
  enrichment. Codex advanced kinds require explicit structured fields; Claude
  markers without exact-version evidence and every ambiguous payload fall back
  to generic `ToolCall`.
- Correlation ids hash a fixed versioned domain, exact compatibility identity,
  native event id, canonical kind, and ordinal. Live and transcript inputs with
  equivalent native evidence produce the same id; raw native ids are never
  persisted, logged, or included in Debug.
- `AgentEventRawExtension` is schema version 1. It retains at most 16 content
  blocks, 16 locations, and 16 allowlisted meta entries; todo projection keeps
  at most 32 items. Raw input/output are at most 4096 UTF-8 bytes, summaries
  512 bytes, keys 64 bytes, and locations 1024 bytes, including the truncation
  suffix. Constructors and deserialization apply the same bounds;
  unsupported `schemaVersion` values fail closed. Meta keys are canonicalized
  from ACP camelCase (for example `exitCode` -> `exit_code`) before enrichment.
- Live session values, including credential-shaped text, data URLs, prompt/env
  values, warnings, errors, tool input/output, and private paths, are preserved
  in the authoritative Timeline. Keyword detection must never replace them with
  `[redacted]` or `[redacted-sensitive-output]`. The `...(truncated)` form must
  restore internal truncation state after JSON deserialization so bounds and
  round-trip equality remain stable. Permission titles and details, provider
  configuration summaries, notices, and errors shown to the user follow the same
  rule: preserve the text, bound its length, never keyword-filter it. Debug and
  diagnostic projections may carry counts and keys instead of payloads, but they
  must not be the only copy of a value the user-visible surface needs.
  Credential storage remains a reference boundary, not a display filter.
- Attachment-local tool state merges live updates only after native route and
  four-field current-fence validation. Cumulative output emits `snapshot`, then
  suffix-only `append`; exact duplicates carry no raw output, non-prefix
  replacement emits a new `snapshot`. The merge state stores only cumulative
  byte length and a SHA-256 prefix fingerprint, never a growing output copy;
  terminal status, turn cleanup, detach, replacement, or crash clears it.
- File diff normalization preserves `oldText` / `newText` exactly, including
  empty strings. Operation classification prefers a recognized top-level
  `kind` / `operation`, then recognized `_meta.kind` / `_meta.operation`, then
  the exact tool kind (`write_file`, `edit_file`, `delete_file`). Only when all
  explicit evidence is absent may the Codex enricher infer ACP v1 lifecycle:
  missing `oldText` with present `newText` is `Write`; present `oldText` with
  empty or missing `newText` is the legacy Codex deletion fallback. UI and
  persistence code consume `FileOperationKind` and never repeat this inference.
- The Agent manager treats an event whose provider correlation, source,
  redaction state, and canonical payload exactly match the latest streamed
  snapshot for the current turn as a no-op before opening a Timeline write or
  broadcasting a live update. A status transition or a non-empty output
  snapshot/append remains a distinct event. Desktop projections of process
  cards must omit lossless file snapshots and raw extensions that the card
  renderer does not consume.
- Permission requests remain on the typed permission path. Unknown extensions
  may become a bounded generic tool event or diagnostic but cannot bypass the
  permission gate or create provider-specific public Timeline variants.

### 4. Validation & Error Matrix

- Missing/unknown/stale/prepared native route -> quarantine or bounded process
  diagnostic; zero Timeline, permission, config, or tool-state side effects.
- Unknown enricher identity or incomplete advanced marker -> generic
  `ToolCall`; do not infer Command/File/Web/Todo/Collaboration/Image semantics.
- Credential-shaped, data-URL, prompt/env, or private-path session value ->
  preserve it subject only to the field's UTF-8-safe size bound.
- Unsupported raw extension schema version -> deserialization error; a
  bounded extension remains durable with its truncation state.
- Over-limit string, collection, or output -> UTF-8-safe deterministic
  truncation; malformed optional structures -> bounded generic fallback.
- Unknown file `kind` with recognized `_meta.kind` -> use the recognized meta
  operation; if neither source is recognized, use the exact tool hint or the
  bounded ACP v1 lifecycle fallback.
- Repeated cumulative output -> no duplicate raw append; output that replaces
  rather than extends the prior snapshot -> explicit `snapshot`.

### 5. Good/Base/Bad Cases

- Good: the same Codex command fixture normalizes live and transcript records
  to equal `CommandExecution` events and equal hashed correlation ids.
- Good: Codex ACP diff content with `_meta.kind = add | update | delete`
  produces `Write | Edit | Delete`, and a provider's explicit `update` remains
  `Edit` even when `newText` is empty.
- Base: an unmanaged tool with safe bounded raw evidence stays `ToolCall` and
  remains readable when old records omit `rawExtension`.
- Bad: matching `command` by title substring, persisting a native tool id,
  copying the complete cumulative output into every event, or rendering raw
  provider JSON directly in the UI.

### 6. Tests Required

- Core serde tests cover all additive Timeline variants, legacy JSON, exact
  credential/private-path preservation, UTF-8 byte bounds, collection bounds,
  truncation-state round-trip, and payload-free Debug.
- Enricher tests cover all twelve variants, exact identity dispatch, ambiguous
  fallback, stable/non-colliding hashes, structured command/file batch/web/
  todo/collaboration/image classification, ACP v1 file lifecycle inference,
  `_meta.kind` precedence, empty-text preservation, exact file-tool hints, and
  Passthrough non-fabrication.
- Runtime tests cover route/fence ordering, attachment isolation, snapshot /
  append / duplicate / replacement behavior, and state cleanup on completion,
  failure, replacement, detach, and crash. They also assert credential-shaped
  warnings, errors, tool summaries, and raw output reach Timeline payloads
  without redaction placeholders.
- Manager tests cover exact streamed-snapshot suppression, preservation of
  status/output transitions, and bounded desktop projection of lossless file
  payloads.
- Golden tests replay every live/transcript case twice, compare both against
  expected canonical Timeline JSON, verify P1 native baseline references, and
  scan sanitized fixtures and debug output for ids, secrets, and private paths
  while asserting that live serialized Timeline content remains lossless.

### 7. Wrong vs Correct

#### Wrong

```text
session/update -> UI/provider-specific kind parsing -> generic title/summary
              -> persist raw native id and full cumulative output
```

#### Correct

```text
session/update -> exact native route + current fence
  -> attachment-local merge -> exact-identity AgentEventEnricher
  -> top-level/meta/tool file operation evidence -> bounded lifecycle fallback
  -> bounded lossless canonical event + stable hashed correlation id
  -> provider-neutral Timeline -> shared desktop/remote rendering
```

## Scenario: Empty Completed ACP Turn

### 1. Scope / Trigger

- Trigger: `session/prompt` resolves with `stopReason: "end_turn"` while the
  turn was completely silent — no non-empty Agent message, no thought, no tool
  call, no plan update, and not even a title, command-catalogue, mode,
  configuration, or usage `session/update` — and no permission, elicitation, or
  terminal request is pending.
- Observed cause: an Adapter swallows an internal provider failure (invalid API
  key, unreachable endpoint, malformed HTTP 200) and answers the prompt as if it
  completed. Vibex would otherwise treat the turn as successful and persist an
  empty final Agent message, which renders as a vanished answer with no error
  and no recovery hint.
- This guard is transport-agnostic and applies to every ACP Adapter. OpenCode
  keeps its dedicated code from the scenario above.

### 2. Signatures

```text
AcpSessionAttachment::has_turn_output() -> bool
AcpSessionAttachment::has_turn_activity() -> bool
AcpSessionAttachment::turn_cancel_requested() -> bool
AcpSessionAttachment::mark_turn_cancel_requested()
provider/acp_turn_without_output          // every Adapter except OpenCode
provider/opencode_model_api_error         // OpenCode bridge, unchanged
```

### 3. Contracts

- Turn-output evidence is recorded in `record_opencode_stream_progress`, the one
  funnel that every non-empty `agent_message_chunk`, `agent_thought_chunk`,
  `tool_call`, and `plan` update passes through, and stored as
  `ActiveTurn::turn_output_seen`. The recorder's name is historical; the flag is
  generic and must stay the single source of "the user saw something".
- Turn-activity evidence is recorded by `handle_session_update` for every
  recognized `sessionUpdate` kind and stored as `ActiveTurn::turn_activity_seen`.
  It covers acknowledgements that carry no model output, so a locally handled
  slash command is never mistaken for a provider failure.
- `end_turn` + no pending host input + no user cancel + no turn output + no turn
  activity → `provider/acp_turn_without_output`. The turn aborts as `Failed` and
  emits no final Agent message, so the failure reaches the timeline as an error
  card with a recovery hint instead of an empty answer.
- OpenCode keeps `provider/opencode_model_api_error` and its API-root recovery
  hint, and its bridge keeps requiring model-stream progress specifically, so an
  `end_turn` with only non-output updates still fails there.
- A user-requested stop is never a provider failure.
  `AcpRuntimeClient::interrupt` marks `ActiveTurn::cancel_requested` before the
  Adapter receives `session/cancel`; an `end_turn` that arrives afterwards for
  that turn completes normally even with no output.
- `stopReason` travels as a bounded diagnostic. The message and recovery hint
  must not embed stderr, prompt text, model ids, or credentials; they point at
  the Agent's own log instead.

### 4. Validation & Error Matrix

| Condition | Result |
| --- | --- |
| `end_turn`, turn output seen | normal completion |
| `end_turn`, no output, any session update seen | normal completion |
| `end_turn`, no output, permission/elicitation/terminal pending | `needs_input`, no failure |
| `end_turn`, no output, user cancel requested | normal completion |
| `end_turn`, no output, no activity, OpenCode bridge enabled | `provider/opencode_model_api_error` |
| `end_turn`, no output, no activity, any other Adapter | `provider/acp_turn_without_output` |
| non-`end_turn`, not user-cancelled | `provider/acp_turn_stopped_abnormally` (unchanged) |

### 5. Good/Base/Bad Cases

- Good: a Kimi-style Adapter answers `end_turn` after its provider rejected the
  API key; the timeline shows a provider error with a recovery hint instead of a
  blank answer.
- Good: a slash command acknowledges locally with a mode or configuration
  update and no model output; the turn completes without an error card.
- Good: the user stops a turn and the Adapter answers the cancelled prompt with
  `end_turn`; the turn completes without an error card.
- Base: an Adapter streams only a thought and then answers `end_turn`; the turn
  is treated as normal because output was observed.
- Base: an Adapter ends `end_turn` while an approval is pending; the session
  stays `needs_input`.
- Bad: persisting `{"type":"agent_message","data":{"text":"","isFinal":true}}`
  for an Adapter that internally failed.
- Bad: reporting a provider failure after the user explicitly stopped the turn.
- Bad: reporting a provider failure for a command that answered with only a
  non-output session update.

### 6. Tests Required

- Mock-process tests return `end_turn` without message, thought, tool, or
  pending permission activity for a non-OpenCode Agent and assert
  `acp_turn_without_output` with no final Agent message.
- Mock-process tests return `end_turn` after a single non-output session update
  and assert the turn completes without an error.
- Mock-process tests hold the prompt open, deliver `session/cancel`, then answer
  `end_turn` with no output, and assert the turn completes without an error.
- The existing OpenCode empty-`end_turn` test continues to assert
  `opencode_model_api_error`.

### 7. Wrong vs Correct

#### Wrong

```text
session/prompt -> Adapter's provider rejects the API key
               -> Adapter answers end_turn with no content and no update
               -> Vibex persists an empty final Agent message
               -> the timeline shows a user message and nothing else
```

#### Correct

```text
session/prompt -> end_turn
               -> no assistant/thought/tool/plan output, no session update
               -> no pending input and no user cancel
               -> provider/acp_turn_without_output
               -> error timeline item with recovery hint, session error
```

## Scenario: ACP Session Runtime Configuration State And Operation Gate

### 1. Scope / Trigger

- Trigger: a committed ACP attachment changes Model, Mode, Reasoning Effort, or
  another advertised session option, or replays the same preference after a
  process/attachment rebuild.
- This is a cross-layer contract spanning `crates/core` domain state,
  `crates/db` binding CAS, and `crates/agent-acp` discovery, wire selection,
  attachment fencing, and replay.
- Session configuration is not process configuration: these values must never
  enter `ProcessSpawnConfigSnapshot` or its fingerprint.

### 2. Signatures

```rust
SessionRuntimeConfigState {
    preferred_model: Option<String>,
    effective_model: Option<String>,
    preferred_mode: Option<String>,
    effective_mode: Option<String>,
    preferred_reasoning_effort: Option<String>,
    effective_reasoning_effort: Option<String>,
    config_values: BTreeMap<String, SessionRuntimeConfigValueState>,
    state_revision: i64,
    applied_activation_generation: Option<i64>,
}

SessionRuntimeConfigValueState {
    preferred: Option<ProviderSessionConfigValue>,
    effective: Option<ProviderSessionConfigValue>,
}

SessionRuntimeConfigMutationRequest {
    session_id: VibexSessionId,
    expected_revision: i64,
    expected_binding_id: RuntimeBindingId,
    expected_activation_generation: i64,
    patch: SessionRuntimeConfigPatch,
}

AcpRuntimeClient::update_session_runtime_config(request)
    -> SessionRuntimeConfigMutationResult
RuntimeBindingRepository::compare_and_set_session_runtime_config_state(
    conn, binding_id, expected_state, expected_activation_generation, next_state
) -> ()
AcpAgentCompatibility::config_option_aliases_for_runtime(
    adapter_version, compatibility_identity
) -> Option<&BTreeMap<String, Vec<String>>>
SessionConfigPlanner::option_key_for_option(option)
    -> Result<CanonicalSessionConfigKey, CanonicalKeyError>
```

`model`, `reasoning_effort`, `approval_mode`, and `sandbox_mode` are reserved
canonical keys. Mode is the typed `mode_id` field; reserved values cannot be
smuggled through `config_values`. Generic values use the explicit dual shape,
and legacy `{ value, label }` JSON is read as both preferred and effective but
is written back in the dual shape.

### 3. Contracts

- A mutation first validates the committed/current four-part attachment fence,
  expected revision, process `Ready` state, `ProcessConfigStatus::Current`,
  and an idle attachment (no active turn, permission, or terminal-create
  request). Failure at this gate has zero state or wire side effects.
- A semantic preferred change increments `state_revision` once for the whole
  patch. An identical converged patch is a zero-revision/zero-wire no-op. A
  same-revision pending patch may retry only fields whose effective value has
  not converged.
- Preferred state is recorded before any ACP request. Effective state advances
  only after a successful response, no explicit conflicting value, the same
  mutation revision, and a fresh `SessionAttachmentRegistry::apply_current`
  fence check. A stale response has no attachment or transient-store effect.
  An Agent-pushed `config_option_update` reports effective values and replaces
  the option catalogue; it is not a competing writer, so it consumes no
  revision. Otherwise the update an Agent publishes before it answers the
  request that caused it would invalidate that request's own confirmation.
- A patch applies one field at a time, and each field is planned and checked
  against the options the Agent advertises at that moment, because one field can
  publish options the previous state did not carry (OpenCode adds a Model's
  reasoning-effort option with the selection that creates it). A field that
  cannot be applied leaves the fields after it untouched and reported as
  no-ops instead of judging them against options it would have changed.
- Field order is deterministic: Model, Reasoning Effort, Mode, then generic
  canonical keys in ascending order. Partial wire success keeps confirmed
  effective fields and leaves failed fields preferred-only; ACP effects are not
  rolled back.
- Candidate order is negotiated typed live operation, negotiated versioned raw
  operation, advertised Model config option, exact compatibility-identity
  extension, descriptor startup projection (`RestartAndResume`), then
  unavailable. Only an explicit capability negative (`-32601`, method-not-found,
  or an equivalent unsupported diagnostic) advances to the next candidate.
  Authentication, permission, timeout, transport, malformed response, and
  provider errors stop fallback for that field.
- Alias mapping is explicit and scoped by the descriptor's adapter-version
  requirement. Stable config semantics may use a tested minimum-version range;
  quirks, extensions, and event decoders remain exact-identity scoped.
  An explicitly registered option `category` may map a future option id to its
  canonical key. Normalized labels or value containment are never semantic
  evidence, and conflicting id/category claims fail closed as an ambiguity.
- A new/load/rebuilt attachment seeds effective values only from that response.
  The same `RuntimeBindingId` retains preferred state across a crash and gets a
  new activation generation. Intentional close or replacement removes the
  legacy transient state; no incomplete durable binding row is created.
- Profile-only Model IDs and a session-global effort option do not fabricate
  per-Model reasoning capability. Effort is attached to a Model only when a
  live probe or exact extension explicitly associates the two.
- Diagnostics and outcomes contain bounded canonical keys, operation/encoding,
  stable error codes, revision, and generation only. They do not contain raw
  native session ids, prompts, environment values, secrets, or unbounded ACP
  payloads.

### 4. Validation & Error Matrix

- Expected session/binding/revision/generation mismatch -> structured
  `StaleConfirmation` outcome with `acp_session_config_fence_stale` and no
  ACP request.
- Missing/non-ready process -> `StaleConfirmation` outcome;
  stale process-config status -> `RestartRequired` outcome;
  active turn or pending host work -> `Busy` outcome.
- Unknown/reserved key, set-and-clear conflict, empty/overlong value, or
  invalid effort spelling -> `validation/acp_session_config_*` error.
- No version-compatible alias or ambiguous id/category alias ->
  `validation/acp_session_config_key_*`; labels and selected values never
  trigger a reserved mapping.
- No candidate or advertised value -> `Unavailable`; a descriptor startup
  projection -> `RestartRequired` without replacing the process.
- ACP method-not-found/explicit unsupported -> mark only that operation
  negative for the current identity/generation and try the next candidate.
- Permission/authentication/timeout/transport/provider error -> `Failed` and
  no fallback; prior confirmed fields remain effective.
- Response explicitly reports a value different from the target -> `Failed`
  with `acp_session_config_response_mismatch`.
- Fence/revision/CAS failure after an external success ->
  `StaleConfirmation` or `ReconciliationRequired`; never claim effective for a
  replacement generation.

### 5. Good/Base/Bad Cases

- Good: a four-field patch emits `session/set_model`, then effort, then mode,
  then sorted generic options; one capability-negative Model response falls
  back to its exact advertised config option while an auth error does not.
- Good: a Claude adapter at or above the tested config baseline maps an
  `effort` option with category `thought_level` to `reasoning_effort`, while a
  newer identity still receives no baseline-only event decoder or quirk.
- Good: after a crash, the same binding retains preferred Model, loads a new
  generation's observed Model/Mode, replays only differences, and blocks prompt
  dispatch while an unavailable known preference remains unconverged.
- Base: a Profile contributes Model IDs to the catalog with an empty effort
  set; an explicit session/probe association may add bounded efforts.
- Bad: writing preferred/effective values into the process fingerprint, trying
  `set_config_option` after a permission failure, or accepting a late response
  after the binding/generation changed.
- Bad: using an option label such as `"Model"` or a value containing a model id
  as an alias, or inserting a partial `session_runtime_bindings` row for the
  transient legacy path.

### 6. Tests Required

- Core serde tests cover explicit fields, dual generic values, legacy JSON,
  revision monotonicity, and generation convergence.
- DB tests cover successful CAS, identical-state no-write, stale JSON/revision,
  stale activation generation, and missing binding with zero writes.
- Registry and planner tests cover the minimum-version boundary, exact-only
  policies, category-based future ids, id/category collisions, typed/raw/
  config-option/extension/restart/unavailable priority, generation-scoped
  observed negative, deterministic field order, and catalog no-fabrication.
- ACP mock tests cover Model/Mode/Effort/generic wire shapes, partial success,
  response mismatch, capability-only fallback, auth/timeout no-fallback,
  busy/stale-process zero side effects, pooled attachment isolation, close
  cleanup, and same-binding crash rebuild replay.
- Run `cargo test -p vibex-agent-acp`, `cargo test -p vibex-core runtime`,
  `cargo test -p vibex-db runtime`, workspace check/test, and scoped clippy.
  Default checks remain offline and credential-free.

### 7. Wrong vs Correct

#### Wrong

```text
set_model fails for any reason
  -> try set_config_option
  -> write effective immediately
  -> prompt on whichever attachment answers later
```

#### Correct

```text
validate current fence + idle/process gate
  -> CAS preferred (revision + 1)
  -> map config semantics through the descriptor's version policy
  -> reserve exact identity for quirks/extensions/event decoding
  -> fallback only on capability negative
  -> revalidate fence + revision
  -> CAS effective / mark generation applied
```

## Scenario: ACP Session Restore Compatibility And Stale Detection

### 1. Scope / Trigger

- Trigger: an ACP runtime rebuilds a process for an existing `ProviderBinding`,
  imports a native session, or receives a restore response after the process or
  attachment generation changed.
- `crates/core` owns restore DTOs, `crates/agent-acp` owns current-generation
  capability resolution and the restore gate, and `crates/db` owns exact CAS.

### 2. Signatures

```text
AgentSessionRestoreCompatibilityKey {
  agentId, nativeSessionId, nativeStateHomeId,
  adapterCompatibilityIdentity, agentStateFormatIdentity,
  providerResumeIdentity, workspaceIdentity
}
resolve_restore_compatibility(sourceKey, targetKey, generationEvidence, generation)
  -> Compatible | ProbeRequired { allowedMethods } | Incompatible { reason }
AgentSessionRestoreOutcome = Resumed | Loaded | NotFound |
  AuthenticationRequired | Unsupported | TransientFailure | FatalFailure
RuntimeBindingRepository::compare_and_set_restore_compatibility_key(...)
RuntimeSwitchRepository::compare_and_set_restore_compatibility_result(...)
```

### 3. Contracts

- Restore keys trim and bound identity strings. Native ids are serialized only
  for exact matching; Debug, errors, and diagnostics never print native ids or
  resume tokens.
- Identity comparison is exact across Agent, state home, adapter/state format,
  provider resume identity, and workspace. A mismatch is `Incompatible`.
- `Compatible` requires current-generation `NegotiatedRuntime` or
  `ObservedRuntime` support. Static descriptors and unknown evidence produce
  `ProbeRequired` only.
- The candidate order is typed `session/resume`, then typed `session/load`,
  inside the attachment acquire closure. Only method-not-found,
  explicit unsupported, or stable not-found can advance or use explicit fresh.
- The native session id in a `session/resume` or `session/load` request is the
  authoritative restored identity. Standard ACP restore responses are objects
  that may omit `sessionId`; accept that shape. If an Adapter includes the
  extension field, it must be a string that exactly matches the requested id.
- A restore JSON-RPC error may carry decisive evidence under `error.data` even
  when `error.message` is only `Internal error`. The ACP boundary must inspect
  bounded structured data before discarding it, map a recognized missing native
  resource to the stable redacted `protocolErrorKind=resource_not_found`, and
  never copy the raw data or native id into Debug, diagnostics, or user errors.
  This classification is operation-scoped to `session/resume` and
  `session/load`; the same data on prompt or configuration operations remains a
  provider error.
- Fresh uses a new transient binding id and `nativeSessionId=None` acquire key;
  it must not reuse an old native-id key. Auth/permission, timeout,
  transport/process crash, malformed response, route mismatch, and provider
  failures stop the ordinary restore chain and preserve the source current
  attachment. A deliberate runtime hot switch is the bounded exception: after
  a fatal resume/load failure with no prompt side effect, its journaled
  coordinator may create a quarantined fresh target and bridge the
  authoritative Logical Session timeline. Authentication and transient
  failures still stop the switch.
- Success revalidates the complete fence before config replay or CAS. Stale or
  missing binding/switch rows perform zero writes. The switch result JSON seam
  is an optional bounded cache, not current-binding authority; P5 commit and
  Context Bridge remain out of scope.

### 4. Validation & Error Matrix

- Empty/overlong identity -> `validation/restore_compatibility_identity_*`.
- Identity mismatch -> typed `RestoreIncompatibilityReason`, no wire request.
- Missing generation evidence -> `ProbeRequired`.
- Method-not-found/unsupported -> `Unsupported`; stable missing session ->
  `NotFound`; these are the only automatic fresh candidates.
- Codex `-32603 Internal error` with bounded `error.data.details` matching
  `no rollout found for thread id ...` on resume/load -> `NotFound`; resume
  advances once to load, and a second classified miss may create fresh.
- `-32603 Internal error` without recognized structured missing-resource
  evidence -> `FatalFailure`; no fresh fallback.
- Object response without `sessionId` -> valid restore response; present
  non-string `sessionId`, a different id, or a non-object response ->
  `FatalFailure` with no fresh fallback.
- Auth/permission -> `AuthenticationRequired`; timeout/transport/process ->
  `TransientFailure`; malformed response/native mismatch/provider error ->
  `FatalFailure`; ordinary restore may not fresh-fallback. A deliberate runtime
  hot switch may fresh-and-bridge only the fatal outcome after journaling the
  failed restore operation.
- Binding/switch identity, generation, revision, status, or expected-result CAS
  mismatch -> structured conflict with zero writes.

### 5. Good/Base/Bad Cases

- Good: negotiated resume succeeds once; resume method-not-found advances once
  to load; load not-found creates fresh under a new transient identity.
- Good: Codex ACP returns modes/config options without echoing `sessionId`;
  Vibex retains the requested native id and continues attachment activation.
- Good: Codex reports a missing rollout only in `error.data`; Vibex records the
  redacted `resource_not_found` kind, tries resume/load once each, then creates
  one fresh native session while retaining the Logical Session timeline.
- Good: a same-Profile runtime option change cannot restore the old Codex ACP
  native session; the hot-switch journal records the fatal restore, creates a
  quarantined fresh session, applies the selected options, bridges history,
  commits it, and only then admits the queued message.
- Base: static/unknown capability returns probe-required instead of guessing an
  encoding.
- Base: an unrelated `-32603` on `session/prompt` remains a provider failure
  even if its structured data contains generic session wording.
- Bad: catch-all `session/load` error followed by `session/new`, or fresh retry
  with `Some(oldNativeSessionId)` in the same attachment key.
- Bad: validate a restore response with the `session/new` response contract and
  reject it only because it does not echo `sessionId`.

### 6. Tests Required

- Core serde/Debug tests cover key validation, identity mismatch reasons,
  seven outcomes, and raw-id redaction.
- Resolver tests cover negotiated Compatible, static/unknown ProbeRequired,
  identity mismatches, generation scoping, and deterministic order.
- ACP mock tests cover typed resume/load, fallback, not-found/
  unsupported fresh, auth/timeout/provider/invalid no-fallback, native-id
  mismatch, an omitted optional response `sessionId`, and same-key at-most-once
  effects. Include the exact Codex
  `-32603` + `error.data.details=no rollout found for thread id ...` shape and
  assert one resume, one load, one fresh session, and no raw native id in the
  classified error state.
- Runtime-switch ACP tests separately cover fatal-restore fresh-and-bridge plus
  message continuation for same-Profile option/model, cross-Profile Provider,
  and cross-Agent selections. The ordinary restore tests above must continue to
  reject fatal fallback.
- DB tests cover typed key round-trip, identical no-write, stale generation,
  and switch restore-result CAS/query. Run targeted and workspace Rust checks,
  fmt, and clippy.

### 7. Wrong vs Correct

#### Wrong

```text
require restoreResponse.sessionId == requestedNativeId
session/load error (any category) -> warn -> session/new -> replace route
```

#### Correct

```text
exact key + current evidence
  -> resume (typed) -> load (typed)
  -> keep requestedNativeId; validate response.sessionId only when present
  -> inspect bounded JSON-RPC error.data before dropping provider detail
  -> expose only a stable redacted error kind
  -> classify miss/unsupported separately from auth/transient/fatal
  -> fresh only for an allowed miss, with a new transient binding key
  -> fence + CAS before target state becomes effective
```
