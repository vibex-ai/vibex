# ACP Authentication and Terminal Tools

This document defines dynamic ACP Agent authentication discovery, default
Agent-account authentication source and model discovery, and ACP terminal tool
and terminal-auth contracts.

For Provider Profile secret storage and keychain transactions, see
[provider-config.md](./provider-config.md).

Related specifications:
- ACP runtime callbacks: [acp-runtime-callbacks.md](./acp-runtime-callbacks.md)
- ACP Agent registry & process lifecycle: [acp-agent-registry.md](./acp-agent-registry.md)
- Agent session protocol: [agent-session-protocol.md](./agent-session-protocol.md)

## Scenario: ACP Dynamic Agent Authentication

### 1. Scope / Trigger

- Trigger: the Management Center opens an enabled Agent and needs to discover
  the Agent's current authentication choices after `initialize`.
- Trigger: a user submits an Agent, environment-variable, or terminal method,
  or invokes logout when the Agent advertises it.
- This boundary spans ACP initialize/authenticate/logout, Provider Profile
  secret references, the shared PTY host, and generation-fenced GPUI state.

### 2. Signatures

```text
AgentProvider::list_auth_methods(agent_id, provider_profile_id?)
  -> AgentAuthCatalog {
       agent_id, methods[], supports_logout, status, refreshed_at_ms
     }
AgentProvider::authenticate_agent(AgentAuthenticateRequest {
  operation_id, agent_id, provider_profile_id?, method_id
})
  -> AgentAuthenticateResult { method_id, terminal? }
AgentProvider::cancel_agent_authentication(
  AgentAuthenticationCancelRequest { operation_id, agent_id }
) -> bool
AgentProvider::logout_agent(AgentLogoutRequest) -> ()

AgentAuthMethod {
  id, name, description?, kind: agent | environment | terminal,
  environment[], credential_link?
}
AgentAuthEnvironmentVariable {
  name, label?, secret, optional, configured
}
```

The ACP adapter also owns the wire builders:

```text
initialize -> authMethods[] and agentCapabilities.auth.logout
authenticate({ methodId })
logout({})
```

### 3. Contracts

- `AgentAuthCatalog` is rebuilt from the selected Agent's actual
  `initialize.authMethods`; static provider tables may supply defaults for
  command/profile setup but never invent the visible method list. A narrow
  compatibility fallback may append a documented CLI terminal-login method
  when an Agent omits it, but only when both the exact Agent id and configured
  launch shape match. Auggie, Kiro, and Poolside replace their trailing ACP
  mode with `login`; Pi preserves its launcher prefix and appends
  `--terminal-login`. Every fallback preserves the resolved
  command/environment/cwd and remains hidden without a terminal host.
- Method ids remain exact and are bounded, deduplicated, and checked against
  the same initialize result before `authenticate` is sent. Unknown method
  shapes are ignored or conservatively treated as Agent-owned methods by the
  typed ACP schema; malformed entries never reach the UI.
- Agent methods call ACP `authenticate` directly. Environment methods require
  an ACP Provider Profile, save each exact advertised key, then call
  `authenticate` with that Profile's projected environment. Terminal methods
  use the shared PTY host and return a `TerminalAuthActionDescriptor` that names
  the exact command, arguments, cwd, and env values.
  CodeWhale's verified `codewhale-terminal-auth` method replaces the trailing
  `serve --acp` launch mode with its advertised `auth set --provider ...`
  arguments while preserving any managed launcher prefix such as
  `node <script>`; an unexpected launch shape fails closed instead of appending
  auth arguments to the ACP server command.
- `supports_logout` is true only when `agentCapabilities.auth.logout` is an
  object. Logout is optional and must be rejected as an unsupported capability
  when the Agent did not advertise it.
- Secret environment values never cross `AgentAuthCatalog`, descriptors,
  errors, Debug output, or UI state. The catalog exposes only `configured`.
- A terminal auth process advertises `clientCapabilities.auth.terminal` only
  when a real terminal host exists. Headless hosts filter terminal methods and
  never return a fake terminal id. The reserved `_meta["terminal-auth"]` key is
  advertised alongside it, so an Agent that gates its terminal login on the
  spec's `_meta` still reports the method as `Terminal` kind instead of falling
  back to a silent `Agent` method.
- Every ACP child is launched with stdio pipes and must detach itself from the
  desktop's controlling terminal before entering its background process group.
  Some CLIs open `/dev/tty` for interactive services even in ACP mode; leaving
  the child attached lets job control deliver `SIGTTIN`, which stalls
  `initialize` and prevents authentication discovery from completing.
- Auth discovery and mutation results are fenced by `(agent_id,
  provider_profile_id?)` and a monotonically increasing UI generation. A late
  result may not replace a newly selected Agent/auth scope or reattach a terminal.
- Every authenticate call carries a product-level
  `AgentAuthenticationOperationId`. The ACP runtime reserves it before process
  initialization, associates it with the dedicated temporary auth process, and
  permits at most one active authentication per Agent. Operations for different
  Agents remain independent and may run concurrently with normal Agent work.
- Cancelling an active operation marks it cancelled before awaiting process
  shutdown, closes its full process group, fails any pending initialize or
  authenticate request, and normalizes the final result to
  `agent_authentication_cancelled`. Cancellation does not expose or accept an
  ACP process instance id. Cancelling an operation that already finished is an
  idempotent `false`; the same Agent may immediately start a new operation with
  a new id after the old operation finishes.
- A terminal monitor retains the final output in the shared terminal buffer,
  classifies exit code `0` without a signal as success, and reports non-zero or
  signaled exits as `agent_terminal_auth_failed`. Closing or changing scope
  kills the temporary terminal; it is not persisted as a normal workspace
  terminal.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Agent is missing, disabled, or not ACP-enabled | `agent_auth_*_unsupported` or the normal enabled-agent validation error; no process is left running. |
| Provider Profile is missing for an environment method | `agent_auth_profile_required`. |
| Profile belongs to another Agent or is not ACP | `agent_auth_profile_mismatch` / `agent_auth_profile_kind_invalid`. |
| Requested method id was not in the latest initialize catalog | `agent_auth_method_not_advertised`; do not send `authenticate`. |
| A second authentication starts for the same Agent | `agent_authentication_in_progress`; do not launch another process. |
| Cancel targets an active operation for another Agent | `agent_authentication_operation_agent_mismatch`; do not stop either process. |
| Cancel targets an active operation | shut down its temporary process and complete authenticate with `agent_authentication_cancelled`. |
| Cancel targets an operation that already finished | return `false`; do not affect a newer operation. |
| Agent does not advertise logout | `agent_logout_not_advertised`; do not send `logout`. |
| Terminal host is unavailable | do not expose terminal methods; never fabricate a successful descriptor. |
| Auth terminal exits non-zero or by signal | `agent_terminal_auth_failed` with exit metadata only. |
| Auth discovery or authenticate initialize fails | return the structured ACP/provider error and shut down the temporary process. |

### 5. Good / Base / Bad Cases

- Good: an Agent advertises browser, environment, and terminal methods; the
  UI renders all three, stores the Profile's exact environment keys, opens a
  PTY for terminal login, and refreshes the catalog after completion.
- Good: two Profiles for one Agent keep independent keychain references and
  switching Profiles changes only the projected credentials used for auth.
- Good: one browser login waits indefinitely, another Agent continues to work,
  and Stop closes only the waiting login; a new login can then start normally.
- Base: an Agent advertises no auth methods; the detail view shows its normal
  unavailable/not-verified state without static login controls.
- Bad: render a generic `API_KEY` field for every Agent, call `authenticate`
  with a stale method id, or include an env value in a descriptor/log.
- Bad: treat a terminal process that exits with a signal as authenticated or
  keep its workspace terminal after the user leaves the Agent.
- Bad: put authentication behind a global management mutex, cancel by raw ACP
  process id, or drop only the UI future while leaving the auth process alive.
- Bad: assume `--acp` prevents every interactive terminal access; a CLI that
  opens `/dev/tty` from a background process group can be stopped before it
  answers ACP, leaving a leaked authentication process behind.

### 6. Tests Required

- `cargo test -p vibex-agent-acp auth::tests --locked` covers method parsing,
  bounds, exact ids, logout capability, terminal-value preservation, the
  fail-closed Auggie/Kiro/Poolside/Pi CLI login mappings, and CodeWhale
  terminal auth argument replacement across direct and managed launchers.
- `cargo test -p vibex-agent-acp agent_auth_methods_authenticate_terminal_and_logout_round_trip --locked`
  covers all method kinds and exact wire calls.
- `cargo test -p vibex-agent-acp hanging_agent_authentication_can_be_cancelled_without_blocking_and_restarted --locked`
  asserts independent discovery while login waits, process-backed cancellation,
  stable cancelled completion, idempotent late cancel, and successful restart.
- The no-terminal-host test asserts `auth.terminal == false` and that terminal
  methods are filtered from the catalog.
- `cargo test -p vibex-agent-acp process_environment::tests --locked` asserts
  an ACP child cannot reopen the controlling terminal; run it once under a
  pseudo-terminal to cover the job-control boundary.
- `cargo test -p vibex-config-switch agent_auth_environment --locked` covers
  exact key names, blank preservation, explicit clear, keychain rollback, and
  secret-free projections.
- Desktop Management tests cover method rendering, masked inputs, logout
  visibility, terminal exit classification, and Agent/auth-scope generation
  fencing.

### 7. Wrong vs Correct

#### Wrong

```rust
let method = static_provider_auth(agent_id).unwrap_or(default_api_key());
render_api_key_field(method);
```

#### Correct

```rust
let catalog = agent.list_auth_methods(agent_id, profile_id).await?;
for method in catalog.methods {
    render_dynamic_auth_method(method);
}
let operation_id = AgentAuthenticationOperationId::new();
agent.authenticate_agent(AgentAuthenticateRequest {
    operation_id: operation_id.clone(),
    agent_id: agent_id.clone(),
    provider_profile_id: profile_id,
    method_id,
}).await?;
agent.cancel_agent_authentication(AgentAuthenticationCancelRequest {
    operation_id,
    agent_id,
}).await?;
```

The Agent owns the method contract; Vibex owns the common UI, Profile secret
reference, `authenticate(method_id)`, and terminal lifecycle.

## Scenario: ACP Default Account Authentication Source And Model Discovery

### 1. Scope / Trigger

- Trigger: an ACP Agent exposes a browser, terminal, or Agent-owned login path
  whose credentials live in the Agent's normal default state home, and a
  session must use that account without a Provider Profile.
- This is the contract for the one `AgentAuthContext` allowed per Agent. It
  complements the dynamic method contract above; a method describes an action,
  while the context is the durable runtime identity.
- Login, verification, model discovery, runtime switching, logout, timeline
  attribution, and usage facts must all use the same context revision.

### 2. Signatures

```text
AgentAuthContextService::ensure_default(agent_id)
  -> AgentAuthContext
AgentAuthContextService::list()
  -> Vec<AgentAuthContext>
AgentAuthContextService::authenticate(
  AgentAuthContextAuthenticateRequest {
    operation_id, auth_context_id, expected_context_revision, method_id
  }
) -> AgentAuthContextAuthenticateResult
AgentAuthContextService::verify(
  AgentAuthContextVerifyRequest {
    auth_context_id, expected_context_revision, operation_id?
  }
) -> AgentAuthContextMutationResult
AgentAuthContextService::refresh_models(
  AgentAuthContextRefreshModelsRequest {
    auth_context_id, expected_context_revision
  }
) -> AgentAuthContextMutationResult
AgentAuthContextService::logout_preview(auth_context_id)
  -> AgentAuthContextLogoutPreview
AgentAuthContextService::logout(
  AgentAuthContextLogoutRequest {
    auth_context_id, expected_context_revision,
    confirmed_affected_session_count
  }
) -> AgentAuthContextMutationResult

RuntimeAuthSource =
  ProviderProfile { provider_profile_id }
  | AgentAccount { auth_context_id }

RuntimeModelSelection = Explicit { model_id } | AgentDefault

AgentAuthModelCatalogSnapshot {
  auth_context_id, auth_context_revision, runtime_fingerprint,
  discovery_source, status, models[], last_success_at_ms?,
  last_attempt_at_ms, last_error_code?
}
```

### 3. Contracts

- `ensure_default` is idempotent and the database `UNIQUE(agent_id)` constraint
  is the final fence. No UI or API may add, copy, name, or select a second
  account for the same Agent.
- The context stores only a bounded redacted account hint and the method id
  used for the latest successful action. It never stores token, cookie,
  credential-file contents, or the raw state-home path.
- Every Agent with a valid built-in ACP runtime configuration may use its
  ordinary process environment and normal default state home for authentication
  discovery and an Agent-account launch. The Agent-account path does not apply
  Provider projection or inject a Provider-specific state home.
- A compatibility descriptor enhances that baseline with exact
  credential/provider environment keys to unset, verified logout support, and
  direct model discovery. Absence of a descriptor means conservative inherited
  environment and ACP session evidence; it does not mean the default state home
  is unsupported.
- `authenticate` re-reads the current method catalog, rejects methods whose
  effect requires a Provider Profile, persists one operation row, and uses the
  same Agent/account launch context as verification and later sessions.
  Interactive terminal/browser work returns an execution location and a
  terminal descriptor carrying the exact command and values; completion is
  followed by verification in a fresh process.
- A method is only an update of shared credentials when its `authenticate`
  actually performs one. An `Agent` method that answers with an empty result and
  no terminal descriptor changed nothing, so it must not be presented as
  replacing credentials: "re-authenticate" exists to change them. OpenCode is
  the reference case — its login is a capability-gated terminal method, and
  advertising the reserved `_meta["terminal-auth"]` key is what makes the method
  arrive as `Terminal` kind with a real login command instead of a silent no-op.
- Method kind is not evidence that a sign-in will do anything, so the offer is
  gated on the client being able to carry the change. The rule lives once on
  `vibex_core::AgentAuthMethod::is_client_drivable` / `AgentAuthCatalog` so the
  desktop and TUI cannot drift. A method is drivable when:
  - it is `Terminal` kind (the catalog holds a login command), or
  - the Agent advertises `supports_logout` and the method is `Agent` kind (the
    Agent owns a credential store it can rewrite), or
  - the exact `(agent_id, method_id)` pair appears in
    `ACP_AGENT_HOST_BROWSER_LOGIN_METHODS`: the pinned build answers
    `authenticate` by starting a browser flow.
  The logout clause is what keeps Codex: its `chat-gpt` method is `Agent` kind
  with no terminal descriptor, but the adapter opens the browser itself and
  blocks until the OAuth round trip finishes. The browser clause is what keeps
  Cursor (`cursor_login`), Grok (`grok.com`), Gemini (`oauth-personal`), Cline
  (`cline`, `cline-pass`, `openai-codex`), CodeBuddy (its four login methods) and
  Antigravity (`oauth-personal`, `oauth-business`): they open a browser but
  advertise no logout capability, so gating on logout alone hid a working
  sign-in and told the user the credential was managed outside Vibex.
  `glm-acp-agent` and `zcode` are the counterexamples the rule exists for —
  `glm-acp-agent`'s `authenticate` returns an empty result while the credential
  is configured out of band, and ZCode's bridge does not implement
  `authenticate` at all (`Method not found`), so both explain that the credential
  lives outside Vibex instead of offering an action that changes nothing.
  The granularity is per method, not per Agent: Grok's `xai.api_key`, Gemini's
  `gemini-api-key`/`vertex-ai`/`gateway`, Codex's `api-key` and Cursor's API-key
  surface sit beside a browser method and still fail closed, because they answer
  with an immediate error (or an empty result) rather than a sign-in. The same
  gate applies to the composer's authentication menu, which must not run an
  undrivable method either.
- `ACP_AGENT_HOST_BROWSER_LOGIN_METHODS` is evidence, not configuration. Every
  pair was established by launching the pinned build, sending `initialize` and
  then `authenticate`, and observing a browser launch. A release that changes
  this must be re-probed when its pin moves; adding a pair without that
  observation would re-introduce the no-op button the gate removed.
- Verification shuts down old account-source processes first, increments the
  context revision for a credential change, probes models with that exact
  revision, then commits `Authenticated` and the snapshot. A successful RPC
  alone, a non-empty `authMethods` list, or a credential file is not proof.
- The revision fence a caller holds before a sign-in is not the fence that
  exists after it. Verification advances the context revision as it commits the
  credential change, while the durable operation keeps the revision it was
  opened against; a follow-up keyed on that previous revision — the
  post-sign-in model refresh, for instance — is rejected by the compare-and-set
  fence as `agent_auth_context_revision_conflict`. Read the committed context and
  fence on its revision. The failure stays latent on paths that never open a
  login, which is why it only appears once an interactive method actually runs.
- Discovery prefers a direct Agent model catalog, then session config evidence,
  a verified compatibility descriptor, and live-session evidence. If no real
  model list exists, it stores `AgentDefaultOnly` and publishes
  `RuntimeModelSelection::AgentDefault`; `session/new` receives no model
  override. A concrete model is selectable only when the same context revision
  proved it available.
- Snapshot cache identity is
  `(auth_context_id, auth_context_revision, runtime_fingerprint)`. Login,
  relogin, logout, an authentication-required runtime error, Agent/adapter
  version change, or state-home identity change invalidates older snapshots.
- A structured authentication-required error from a live turn invalidates only
  the binding's exact account revision. The service shuts down processes for
  that source, marks the context `AuthenticationRequired`, and never silently
  changes the session to a Provider Profile.
- Logout first previews affected logical session ids, then stops all account
  source processes before sending the Agent logout RPC. It increments the
  context revision, clears model snapshots, and leaves affected sessions with
  their desired source but a re-authentication/recovery state.
- Remote and UI projections contain status, labels, action availability,
  bounded hints, and model descriptors only. Native paths, process ids, ACP
  payloads, secrets, and OAuth/device-code values are local/short-lived.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Agent id is absent from the built-in ACP catalog, or its Agent ACP config is invalid | `agent_not_found` or the typed ACP config validation error; do not create a context. |
| Agent has no enhanced auth compatibility descriptor | use the ordinary Agent environment, no descriptor env-unsets, no enhanced logout/direct-catalog claim. |
| A second context is inserted for one Agent | SQLite uniqueness conflict; preserve the first context. |
| Context id is missing or belongs to another Agent | `agent_auth_context_not_found` or `agent_auth_context_agent_mismatch`; no process. |
| Expected revision is non-positive or stale | `agent_auth_context_revision_invalid` or `agent_auth_context_revision_conflict`; no external action. |
| Method is not in the latest catalog | `agent_auth_method_not_advertised`; do not call authenticate. |
| Method effect requires Provider Profile | `agent_auth_method_requires_provider_profile`; do not use it as an Agent account login. |
| Another operation is active for the context | `agent_authentication_operation_in_progress`; no second process. |
| Verification discovers authentication is absent | `agent_authentication_required`; context revision/status and snapshot are updated consistently. |
| Explicit model is absent from the current snapshot | `agent_auth_model_no_longer_available`; keep the old effective source. |
| No model enumeration evidence | `AgentDefaultOnly` catalog; run with `AgentDefault`, never a sentinel model id. |
| Logout impact count changed after preview | `agent_auth_context_in_use_changed`; require a fresh preview. |
| Logout is unsupported | `agent_logout_not_advertised`; do not send the ACP call. |
| Account process shutdown fails before logout | return the shutdown error and do not send logout. |

### 5. Good / Base / Bad Cases

- Good: Codex is logged in outside Vibex; the first catalog read creates one
  unverified context, verification observes the same default home, and a new
  session can select `AgentAccount` without a Provider Profile.
- Good: a relogin changes the account hint and entitlement, keeps the same
  context id, increments revision, and makes the previous model snapshot
  ineligible.
- Base: the Agent reports no models. The source remains selectable as
  “Agent automatically chooses” and the actual model, if later reported, is
  recorded only as effective evidence.
- Base: a catalog Agent without a dedicated compatibility descriptor exposes
  browser and environment methods. Browser/Agent-owned login uses its ordinary
  default environment; the environment method remains a Provider Profile
  action, and no enhanced logout/direct-model claim is fabricated.
- Bad: create a synthetic Provider Profile, set `model_id = "default"`, reuse
  a prior revision's model list, or let a Provider API-key variable leak into
  the Agent-account process.
- Bad: call logout while an account process still owns a token, or silently
  fail over an authentication error to a different billing/organization source.

### 6. Tests Required

- Core serde tests cover both tagged source variants, `AgentDefault`, bounded
  hints, and legacy Provider selection aliases.
- DB tests cover `UNIQUE(agent_id)`, CAS revision updates, operation uniqueness,
  snapshot primary-key isolation, invalidation, and migration 45/46/47 data
  preservation without synthetic Profiles.
- ACP tests assert login, model discovery, and real session launches share the
  same source fingerprint/home and that Registry env-unset keys are applied.
- Catalog tests cover direct/session/compatibility/live discovery precedence,
  `AgentDefaultOnly`, revision invalidation, and stale explicit model rejection.
- Runtime-switch tests cover Provider -> AgentAccount -> Provider, failed
  account verification retaining the old effective source, and account-revision
  authentication-required invalidation.
- Desktop runtime tests cover process shutdown before logout, affected-session
  preview, and no automatic Provider fallback. Remote tests cover redaction and
  permission classes.
- ACP auth tests cover every built-in Agent accepting its valid default ACP
  configuration, plus a catalog Agent without a dedicated compatibility
  descriptor creating one default context and discovering methods. An unknown
  Agent fails before a context is inserted.

### 7. Wrong vs Correct

#### Wrong

```text
authenticate(methodId)
  -> mark the Agent logged in
  -> copy methodId into providerProfileId
  -> reuse the last Provider model list
```

#### Correct

```text
ensure one AgentAuthContext
  -> authenticate(methodId) in the default account context
  -> close auth process and verify with the same launch context
  -> snapshot models under (context, revision, fingerprint)
  -> select RuntimeAuthSource::AgentAccount
  -> send AgentDefault when no concrete model was proven
```

## Scenario: ACP Terminal Tools And Terminal Auth

### 1. Scope / Trigger

- Trigger: an ACP agent asks the Vibex host to create, inspect, kill, release,
  or wait on a terminal through ACP terminal JSON-RPC methods.
- Trigger: an ACP provider needs a terminal-based login flow represented as a
  provider-neutral backend action descriptor.
- This is a cross-layer contract because ACP runtime requests flow through
  provider profile config, capability projection, runtime host seams,
  permission requests, bounded output summaries, and later UI/remote terminal
  surfaces.

### 2. Signatures

Provider config and capability projection:

```text
AcpProviderConfig {
  terminal_tools: bool = false,
  terminal_auth: bool = false
}

ProviderCapabilities {
  terminal_tools: bool,
  terminal_auth: bool
}
```

ACP initialize capabilities:

```text
clientCapabilities.terminal: bool
clientCapabilities.auth.terminal: bool
clientCapabilities.meta.terminal_output: bool
clientCapabilities.meta["terminal-auth"]: bool
clientCapabilities._meta.terminal_output: bool
clientCapabilities._meta["terminal-auth"]: bool
clientCapabilities._meta["subagent-transcript"]: true
clientCapabilities.session.configOptions.boolean: {}
```

The plain `meta` extension and the spec's reserved `_meta` are both emitted on
purpose and are not interchangeable. Agents that gate a feature on the reserved
key read only `_meta`, so an extension-only advertisement silently degrades the
feature rather than merely losing it: OpenCode advertises `opencode-login` as a
capability-gated method and attaches its `opencode auth login` terminal command
only when `_meta["terminal-auth"] === true`. Without the reserved key the method
stays `Agent` kind, and those Agents answer `authenticate` with an empty result
and no side effect — which the UI would otherwise report as a completed
"re-authentication" without opening a login. Both keys are emitted for every
Agent, and as an explicit `false` when the capability is off, so an Agent cannot
mistake silence for a client that never looked. This is the same failure class
the reserved `_meta.terminal_output` key was added for.

`session.configOptions.boolean` is advertised unconditionally: ACP 1.6 says an
Agent MUST only send `type: "boolean"` config options to a client that declared
it, and both `claude-agent-acp` and `codex-acp` read exactly that key before
choosing the shape of their Fast mode and ultracode toggles. Vibex renders a
Boolean option as a native toggle and sends the tagged
`{ sessionId, configId, type: "boolean", value }` request, so it can take the
native form; leaving the capability undeclared silently downgraded those
controls to a two-value `select`. Select options that carry titled groups
(`{ group, name, options }`) — how `codex-acp` 2.6.0+ publishes configured
permission profiles — are flattened in order when read, so a value the session
reports back can be re-selected even though it is not a flat row.

Runtime terminal host seam:

```text
AcpTerminalHost::create(AcpTerminalCreateRequest) -> TerminalId
AcpTerminalHost::kill(TerminalId) -> ()
AcpTerminalHost::release(TerminalId) -> ()
AcpTerminalHost::output(TerminalId, limit: usize) -> AcpTerminalOutput
AcpTerminalHost::wait_for_exit(TerminalId) -> AcpTerminalExitStatus
AcpTerminalHost::terminal_auth_descriptor(AcpTerminalAuthRequest)
  -> TerminalAuthActionDescriptor
```

ACP runtime methods served by Vibex:

```text
terminal/create
terminal/kill
terminal/release
terminal/output
terminal/wait_for_exit
```

### 3. Contracts

- Terminal tools and terminal auth are disabled by default in every built-in or
  imported ACP profile unless an explicit typed config flag or compatible
  feature token enables them.
- ACP initialize may advertise `terminal=true` and `auth.terminal=true` only
  when the provider profile enables the feature and the runtime was constructed
  with an `AcpTerminalHost`.
- `terminal/create` is permission-producing. The ACP runtime must emit a Vibex
  `PermissionRequest` before calling `AcpTerminalHost::create`.
- Approval and always-allow both create the host terminal once; deny responds to
  the ACP request with a terminal-denied error and must not create a terminal.
- Pending terminal-create requests must be drained on interrupt, shutdown, or
  process exit so the ACP agent is not left waiting forever.
- Terminal output returned through ACP responses must be bounded but otherwise
  unchanged. Permission details and terminal auth descriptors carry the same
  args and env values the Agent supplied; an Agent command that prints a value
  keeps it in the authoritative session output.
- Terminal auth is represented by `TerminalAuthActionDescriptor`. It includes
  command, args, cwd, env keys, and env summaries with their values, matching
  what the Agent asked to run.

### 4. Validation & Error Matrix

- Terminal tools disabled -> do not advertise terminal capability; if a request
  still arrives, respond with ACP method/capability unavailable.
- Missing `terminal/create.command` -> JSON-RPC invalid params.
- Missing terminal id for kill, release, output, or wait -> JSON-RPC invalid
  params.
- User denies terminal create -> terminal command denied; no host terminal is
  created.
- Terminal host create/output/wait/kill/release fails -> provider/process error
  with redacted diagnostics only.
- Terminal host absent while config asks for terminal support -> do not
  advertise terminal capability; disabled host returns a capability error.
- Interrupt, shutdown, or process exit while create permission is pending ->
  pending ACP terminal create is cancelled or errored, never left hanging.

### 5. Good/Base/Bad Cases

- Good: ACP profile enables terminal tools and the runtime has a terminal host;
  `initialize` advertises terminal support, `terminal/create` emits a permission
  request, approval creates exactly one host terminal, output is bounded, and
  wait returns an exit status.
- Good: ACP profile enables terminal auth and the runtime has a terminal host;
  backend code can produce a `TerminalAuthActionDescriptor` without writing
  secrets into ordinary timeline items.
- Base: terminal tools are disabled; ACP runtime continues to serve sessions,
  filesystem methods, and permission callbacks without advertising terminal
  support.
- Bad: terminal support is advertised solely because a provider feature token is
  present, even though no Vibex terminal host exists.
- Bad: command env values or auth tokens appear in permission details, debug
  logs, terminal output responses, or auth descriptors.

### 6. Tests Required

- Capability tests must assert ACP terminal tools/auth default to disabled and
  become effective only through explicit config/feature projection.
- Runtime tests must assert initialize terminal/auth capabilities are gated by
  both config and host support.
- Runtime tests must assert terminal create parses command, args, cwd, and env
  keys, emits a permission request, calls the mock host only after approval, and
  does not call it after denial.
- Runtime tests must assert terminal output is bounded and content-preserving, wait
  returns exit status, and kill/release delegate to the host.
- Auth tests must assert `TerminalAuthActionDescriptor` carries the exact args
  and env values the Agent supplied.

### 7. Wrong vs Correct

#### Wrong

```text
config.features contains "terminal"
  -> initialize advertises terminal=true
  -> terminal/create directly spawns a process
```

This bypasses Vibex permission handling and can advertise a capability the host
cannot actually serve.

#### Correct

```text
config enables terminal tools + AcpRuntimeClient has AcpTerminalHost
  -> initialize advertises terminal=true
  -> terminal/create stores a pending terminal request
  -> Vibex PermissionRequest is emitted
  -> approval calls AcpTerminalHost::create once
  -> ACP receives { terminalId }
```

The permission system remains the durable approval boundary, and the runtime
host seam keeps terminal execution provider-neutral.
