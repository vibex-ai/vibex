# ACP Runtime Options and Per-Agent Compatibility

This document defines the Runtime Option Catalog contract alongside per-Agent
ACP dialect notes, extension/transcript compensation rules, Codex runtime home
and semantic event mapping, and the OpenCode model error bridge.

Related specifications:
- Provider runtime projection: [provider-projection.md](./provider-projection.md)
- ACP runtime callbacks: [acp-runtime-callbacks.md](./acp-runtime-callbacks.md)
- Agent session protocol: [agent-session-protocol.md](./agent-session-protocol.md)

## Scenario: Runtime Option Catalog

### 1. Scope / Trigger

Session creation and in-session selectors need one provider-neutral list of
Agent/authentication-source/model combinations. Provider Profiles retain their
configured model list; an Agent default account contributes models discovered
inside its own authenticated state home. Sources remain visible even when
their model catalog is unavailable, so login and retry actions do not disappear.

### 2. Signatures

```text
agent_list_runtime_options() -> SessionRuntimeOptionCatalog
AgentAuthContextService::list() -> Vec<AgentAuthContext>
AgentAuthContextService::refresh_models(request) -> AgentAuthContextMutationResult
RuntimeOptionCatalogService::probe_agent(agent_id) -> RuntimeOptionProbeResult
RuntimeOptionCatalogService::probe_profile_models(provider_profile_id)
  -> ProviderModelRuntimeOptionProbeResult
AgentProvider::probe_agent_session_config(agent_id) -> AgentSessionConfigProbe
AgentProvider::probe_session_config_for_model(profile_id, model_id)
  -> AgentSessionConfigProbe
ProviderConfigService::get_agent_acp_runtime_config(agent_id) -> AcpProviderConfig
AcpRuntimeClient::profile_session_config_evidence()
  -> Map<ProviderProfileId, AgentSessionConfigProbe>
build_runtime_option_catalog(agents, profiles, evidence_by_profile)
  -> SessionRuntimeOptionCatalog

agent_runtime_option_snapshots(
  agent_id PRIMARY KEY,
  session_config_json,
  last_success_at_ms,
  last_attempt_at_ms,
  last_error_code
)

provider_model_runtime_option_snapshots(
  provider_profile_id,
  model_id,
  agent_id,
  session_config_json,
  last_success_at_ms,
  last_attempt_at_ms,
  last_error_code,
  PRIMARY KEY(provider_profile_id, model_id)
)

agent_auth_model_catalog_snapshots(
  auth_context_id, auth_context_revision, runtime_fingerprint,
  discovery_source, status, catalog_json, last_success_at_ms,
  last_attempt_at_ms, last_error_code,
  PRIMARY KEY(auth_context_id, auth_context_revision, runtime_fingerprint)
)
```

### 3. Contracts

- Store at most one successful fallback runtime-option snapshot per `agent_id`
  for Provider Profile projection. It contains modes, reasoning controls, and
  generic session options only; it must not be used as an Agent account model
  catalog. The old Agent fallback probe still clears reported models before
  persistence.
- Agent account model snapshots are keyed by context id, positive context
  revision, and runtime fingerprint. Their model descriptors and per-model
  reasoning/mode/features are evidence from that exact authenticated launch.
- A model descriptor's label is the name the Agent published for that model id,
  and the id itself only when the Agent published no name. The name is what
  separates accounts: one Agent may serve the same model id through more than one
  gateway or plan — OpenCode offers `opencode/deepseek-v4.1-flash` on its
  pay-as-you-go account beside `opencode-go/deepseek-v4.1-flash` on the Go
  subscription — and the id alone cannot say which one the authenticated account
  is entitled to use. The probe therefore carries the names beside the ids; a
  name is bounded like any other catalog label, and a name that looks like a
  credential is dropped rather than published.
- Account discovery normally switches each enumerated model inside the same
  short-lived authenticated ACP session and captures the resulting reasoning,
  mode, and generic options. A direct catalog such as Codex `model/list`
  remains authoritative for model ids and reasoning levels, while
  model-scoped ACP responses supply modes and generic options. One model's
  current controls must never be copied across every model.
- Agents with process-scoped model selection are the explicit exception:
  Copilot receives `--model <id>` at process launch, so discovery starts one
  short-lived authenticated process per model and never sends
  `session/set_model` on that process. A Copilot runtime model change is
  therefore `RestartAndResume`, not live ACP mutation; the initial discovery
  process may only enumerate models and collect profile-level fallback
  controls.
- A source summary is published independently from `options`. An authenticated
  Agent account with no enumerated models publishes one `AgentDefault` option,
  not a guessed model id. The serialized projection key is `agent-default`;
  it is not sent to ACP as a model override. Reasoning, mode, and generic
  controls advertised by that default session remain selectable and are fenced
  against the same snapshot as explicit-model controls.
- Persist whether an account snapshot contains complete model-scoped runtime
  options, and whether the discovery that built it kept the Agent's own Model
  names. Older snapshot JSON remains readable but defaults to incomplete;
  desktop startup refreshes an authenticated incomplete snapshot once and
  publishes the normal runtime-option invalidation. Complete current snapshots
  never launch an Agent process during ordinary startup catalog reads.
- An Agent-level probe launches the configured Agent command with its Agent
  args and Agent env. It must not list or load a Provider Profile, resolve a
  Provider secret, materialize a Provider projection, or use a Provider model.
  A synthetic `ProviderProfileId` may exist only as in-process bookkeeping.
- Trigger the Agent fallback probe when an installed Agent is added, discovered in bulk,
  detected after installation, or enabled and installed at desktop startup without a
  successful persisted snapshot. A failed first attempt may be retried by the
  next startup bootstrap or an explicit Agent action. Ordinary enable/disable
  and Provider Profile create/update/delete never trigger an Agent fallback probe.
- A successful snapshot is immutable while the Agent remains added. Later
  calls return `cached_agent_ids` without launching the CLI. Removing the
  Agent deletes its snapshot so a later re-add can probe once again.
- Saving a configured ACP Provider Profile schedules a background probe for
  each enabled model without a successful `(provider_profile_id, model_id)`
  snapshot. A successful model snapshot is reused while that model id remains
  configured, even when unrelated Profile fields change. Removing or replacing
  a model deletes its stale row; deleting a Profile deletes all model rows.
- Model probes project exactly one target model into the short-lived ACP
  process. The probe must capture the model switch response and any bounded
  `config_option_update` that the Agent emits for that switch; GLM publishes
  model-specific thought levels through the update while returning an empty
  `session/set_model` result. A failed model probe records its attempt and error
  without blocking the Provider save or removing an existing successful model
  snapshot.
- Claude Provider Profile model probes are advisory for model-gated `auto`
  mode, but they are still the evidence the picker drew the choice from, so the
  switch path reads them instead of denying the value outright. For an explicit
  configured model, keep `auto` when the model-scoped probe (or, with no probe
  answer, the profile's live evidence) advertises it, and normalize it to
  `default` only when that evidence is silent or says otherwise. Preserve
  root-level `bypassPermissions` selections so they reach the adapter's
  `session/set_mode` request unchanged. The real session remains the final
  authority: a Claude session that answers a requested `auto` with another mode
  is describing the mode it runs, so the applied state converges on that answer,
  the durable selection settles onto it, and the reader gets one system notice
  naming the substitution instead of a failed switch.
- When `session/new.configOptions` advertises the model as a config option, the
  model probe uses `session/set_config_option` first because Agents such as
  OpenCode return the selected model's complete mode, effort, and generic option
  set only from that response. If the operation is rejected, the probe falls
  back to `session/set_model` and re-registers its bounded config-update waiter.
- Ordinary catalog reads load the SQLite Agent fallback, persisted Provider
  model snapshots, current in-memory Profile evidence, and current-revision
  Agent account snapshots; they never start an ACP process. Provider mutations
  trigger only the asynchronous missing-model bootstrap. An explicit Agent
  account refresh is the only account-catalog mutation path.
- A real `session/new`, `session/load`, or `session/resume` response publishes
  its safe session configuration under the exact `provider_profile_id`.
  `ConfigOptionUpdate` replaces that session's complete option set, including
  removal of withdrawn options, then refreshes the Profile evidence.
- Live Profile evidence overrides the Agent fallback only for that Profile.
  Persisted model entries remain attached to their exact models. Other
  Profiles continue to render immediately from cached evidence until one of
  their real sessions supplies newer evidence.
- Profile-wide live evidence is process-memory calibration. Model snapshots are
  durable and keyed by both Profile and model; after restart, unchanged models
  reuse them before falling back to Agent evidence.
- Enabled ACP Provider Profiles contribute only enabled configured model ids,
  or their configured default model when the explicit list is empty. Agent
  discovery and the Provider-only Agent probe never populate a Profile's
  selector. Agent account snapshots populate only their matching account
  source.
- Until live evidence exists, every enabled Profile for one Agent receives the
  same fallback modes, reasoning controls, and Features. Once calibrated, each
  Profile may expose its own current Agent-owned controls.
  `SessionRuntimeOptionCatalog.revision` is a deterministic positive revision
  of the ordered redacted projection.
- `reasoningEffort = null` and `modeId = null` mean that the Adapter's
  converged defaults remain authoritative. Runtime fence matching always
  requires the exact model and compares Effort/Mode only when explicitly set.

### 4. Validation & Error Matrix

- Agent missing, not added, or disabled -> return an empty probe result and do
  not launch a process.
- Successful snapshot exists -> return the Agent in `cached_agent_ids`; do not
  probe again.
- Successful model snapshot exists for the same Profile/model pair -> reuse it;
  do not probe again. A different model id never shares that row.
- Successful model evidence is authoritative even when one of its option sets
  is empty; an empty model-specific reasoning/mode/Feature set must not revive
  the Agent fallback for that field.
- Agent command/config changes while a probe is in flight -> discard the stale
  result by comparing the Agent config revision before commit.
- Probe fails before any success -> persist `last_attempt_at_ms` and the stable
  error code; mark the Agent projection `temporarily_unavailable` and permit an
  explicit retry.
- Adapter returns models -> clear them before the Agent snapshot write.
- A live response or update includes models -> clear them before publishing
  Profile-wide evidence; Provider Profile models stay authoritative. Explicit
  model probe evidence is stored under that model entry only.
- `ConfigOptionUpdate` omits the `configOptions` array -> ignore it rather than
  erasing the current evidence.
- `ConfigOptionUpdate` contains an empty `configOptions` array -> replace the
  previous option set with empty; withdrawn controls must not remain selectable.
- Live Profile evidence is absent or was invalidated -> layer the Agent fallback
  for that Profile.
- No Provider Profile or no configured Provider model -> Agent probing may
  still succeed, but no model probe is launched and the joined catalog has no
  model option for that Profile.
- Disabled Agent/Profile/model -> omit it; cached Agent evidence cannot revive
  an explicitly disabled model.
- Enabled non-ACP Profile -> omit it; never reinterpret it as an ACP runtime
  Profile.
- Unknown/needs-configuration Agent -> `requires_configuration`.
- Catalog revision changes -> clients re-fetch and reject stale desired
  selections.
- Agent account context revision/fingerprint changes -> discard old account
  model options and require a fresh catalog read; never carry an old explicit
  model or reasoning value across a relogin.
- An account model-scoped probe fails -> keep the snapshot marked incomplete so
  startup or an explicit refresh retries; never claim missing controls are a
  complete empty set. When a direct catalog already proved model ids and
  reasoning levels, retain that usable evidence and record the supplemental
  option failure instead of failing account verification.
- Catalog has an authenticated Agent account but no model evidence -> expose
  `AgentDefault`, not `Explicit { model_id: "default" }` or another sentinel.

### 5. Good/Base/Bad Cases

- Good: one Agent probe succeeds, two Provider Profiles render immediately from
  the fallback, then a real session for one Profile replaces only that Profile's
  controls and subsequent updates remove withdrawn choices.
- Base: an Agent has no Provider Profile. Its default account can still be
  selected as `AgentDefault`; the selector does not invent a model.
- Base: a Profile has models but the Agent exposes no reasoning control; its
  models remain selectable and the reasoning selector is empty.
- Bad: saving a Provider API key clears the Agent snapshot, blocks on a probe,
  or copies one model's options into another model's snapshot.
- Bad: a model returned by the Agent probe appears in a Profile that did not
  configure that model.
- Bad: a stale Profile-wide snapshot masks the full option set announced by a
  current session, or an incremental update leaves removed options behind.

### 6. Tests Required

- `cargo test -p vibex-db runtime_option_snapshot --locked` asserts Agent-keyed
  fallback and Provider/model-keyed SQLite round trips and deletion.
- `cargo test -p vibex-config-switch agent_acp_runtime_config --locked` asserts
  command/args/Agent-env resolution without a Provider Profile.
- `cargo test -p vibex-agent-acp session_config::tests --locked` asserts the
  Provider fallback evidence is shared without contributing model ids, while
  Agent-account model evidence remains scoped to its source and revision.
- `cargo test -p vibex-agent-acp config_option_update --locked` asserts a full
  replacement, runtime-state calibration, and model stripping.
- `cargo test -p vibex-desktop-runtime catalog --locked` asserts cached reuse,
  live-over-fallback layering, model stripping, model-specific efforts/modes,
  and failure recording by Agent/model.
- Desktop management tests assert Agent add/discovery/install detection invokes
  `probe_agent`, ordinary toggles and Profile saves do not, and a successful
  snapshot disables the probe button.
- Agent account catalog tests assert one source per Agent, revision/fingerprint
  invalidation, explicit model isolation, and the `AgentDefault` fallback.

### 7. Wrong vs Correct

#### Wrong

```rust
for model in profile.configured_models {
    manager
        .probe_session_config_for_model(profile.agent_id, profile.id, &model.id)
        .await?;
}
```

This starts Agent processes from an ordinary read path and discards the durable
per-model cache.

#### Correct

```rust
let fallback = catalog.probe_agent(&agent_id).await?;
let model_options = catalog.probe_profile_models(&profile_id).await?;
let options = catalog.list().await?;
// Model snapshot -> live/Profile fallback -> Agent fallback.
```

The successful Agent snapshot provides fast fallback; real sessions calibrate
only their own Profiles without probing during a catalog read.

## Per-Agent Compatibility Notes

### ZCode ACP auto-mode compatibility note

ZCode may execute an explicitly selected `auto` mode turn using a concrete
internal mode such as `build`, then emit a trailing `config_option_update` whose
current mode is that concrete turn mode. For the pinned ZCode Adapter, Vibex
must keep the attachment's effective durable mode as `auto` while `auto` remains
the preferred mode. Treating the transient concrete value as a user selection
makes the runtime state non-converged and causes the next durable prompt to fail
its execution fence with `turn_execution_identity_mismatch`. Explicit non-auto
mode changes and mode reports from other Agents remain authoritative.

### CodeBuddy Code ACP compatibility note

CodeBuddy Code 2.137.1 advertises reasoning as the `thought_level` select
config option (category `thought_level`), while Vibex persists the
provider-neutral selection as `reasoning_effort`. The ACP attachment planner
must register `thought_level` as an Agent-dialect alias and send the selected
value back with `session/set_config_option { configId: "thought_level" }`.
Without that alias, `session/new` can succeed but `apply_session_config` fails
with `runtime_switch_configuration_unavailable`, leaving the Logical Session
stuck in `initializing`. Keep this alias capability scoped to CodeBuddy rather
than exposing a provider-specific key in Core or UI contracts.

### Claude Code model routing note

Claude Code applies the `env` block of `~/.claude/settings.json` *after* the
subprocess environment, so a Provider Profile's projected environment is
ignored for every key the user's own Claude Code settings also define — the
model catalog included. `claude-agent-acp` forwards
`session/new | session/load | session/resume` `_meta.claudeCode.options` to the
Claude Agent SDK, and that programmatic settings tier is applied last, so the
Profile stays authoritative without editing any user file.

The adapter resolves an ACP model value against the picker rows Claude Code
derives from `ANTHROPIC_DEFAULT_{OPUS,SONNET,HAIKU}_MODEL` and rejects a value
that matches no row (`Invalid value for config option model`). A model probe
therefore records `acp_rpc_error` and shows no runtime options, and the live
path fails `apply_session_config` with
`runtime_switch_configuration_unavailable`. Every configured model must own a
row, so `claude_session` assigns configured models to distinct alias slots
(family slot first, first free slot otherwise) and projects that mapping into
the session settings tier. An alias is only a slot: Claude Code expands it
locally, so a slot may point at any model.

`ANTHROPIC_MODEL` is deliberately not projected when it names an assigned
model. It would add a picker row spelling the raw id, that row wins the
adapter's exact-match tier, and `setModel` would then ask the provider to
confirm a raw spelling instead of the alias Claude Code expands. The channel is
an adapter extension, present since `claude-agent-acp` 0.71.0, so it is only
built for the `claude` Agent; the probe, live session, and runtime identity
probe all read the same per-process value so their model catalogs cannot drift.

### Claude Code terminal-mode settings note

A terminal-mode Claude session has no ACP `_meta` request to carry the
programmatic tier, so `--model` on the argv is the only channel that survives
the reader's `~/.claude/settings.json` untouched. The connection is restated
through `--settings <file>`: the projection writes the same environment it
would have passed to the process into a 0600 `claude-terminal-settings.json`
under its private overlay root, and the launch inserts the flag immediately
after the executable. `--settings` is a command-line argument, so it is
applied after the reader's file; the process environment alone is not.

The file is rewritten on every create, restart, and crash restore, and its path
is part of the recorded argv rather than its contents. A caller-supplied
`--settings` is replaced, because it names a file Vibex cannot merge and a
later occurrence would shadow the Provider the session was created with. Codex
does not need this tier: `CODEX_HOME` already points at the projection's own
`config.toml`.

### Terminal-mode MCP delivery note

A terminal-mode session receives the same resources an ACP session of its
Agent would: `AgentManager::runtime_resources_for_session(.., Acp)` supplies the
reader's enabled MCP servers, the Vibex-use delegation sidecar, the embedded
browser, and computer use, plus pi's computer-use environment. There is no
`session/new` to carry them, so `apply_terminal_session_mcp` hands them to the
CLI through the launch input it reads, owned by
`vibex_config_switch::terminal_mcp`:

| Agent | Channel |
| --- | --- |
| Claude Code, CodeBuddy Code | `--mcp-config=<file>` (the `=` form: the option is variadic and the space form swallows a positional prompt) |
| Copilot CLI | `--additional-mcp-config @<file>` |
| Codex | `-c mcp_servers.<name>.<field>=…`; credentials only through `env_vars`, `bearer_token_env_var`, and `env_http_headers` |
| OpenCode | `mcp` table merged into `OPENCODE_CONFIG_CONTENT` |
| Hermes | `HERMES_MANAGED_DIR` layer, carrying any existing managed `config.yaml` / `.env` |
| Cline | `CLINE_MCP_SETTINGS_PATH`, which replaces the file, so it restates the reader's servers first |
| pi | process environment only |
| Cursor, Gemini, Grok, Kimi Code, Devin | none — their only inputs are home/project files (Gemini's system tier requires root ownership) |

Contracts:

- Every channel is additive; Vibex never writes a file the reader owns. When a
  Provider projection relocates the Agent home (`CODEX_HOME`, `COPILOT_HOME`,
  `HERMES_HOME`, `CLINE_DATA_DIR`), the servers in the reader's real home are
  restated alongside Vibex's so they are not lost.
- Credentials never enter the argv. Files are 0600 under
  `<vibex home>/terminal-mcp/<session id>/` (0700) and removed when the session
  is deleted. A Codex stdio variable that would change a value the Codex
  process already has is skipped rather than overwritten.
- Only the launch argv/env change. Tokens are minted per launch, so create,
  restart, and crash restore each call `apply_terminal_session_mcp`; the
  recorded argv never contains the delivery.
- Delivery is best effort: a failure is logged and the CLI still starts.
- Server names match the ACP wire spelling (sanitized display name), and a
  built-in's HTTP descriptor wins over its stdio sidecar duplicate.
- `CreateTerminalSessionRequest.tools` carries the new-session page's panel
  switches and is stored on the session exactly like an ACP session's, so a
  panel switched off on the page stays off in the terminal launch.
- Product surfaces gate the browser and computer-use panels on the transport:
  the new-session toggles follow the draft's effective transport, and a
  session's capability pill and menus follow `session.transport`. In a native
  terminal a panel is offered only when `TerminalMcpChannel::carries_mcp_servers`
  holds, except pi's computer use, which is a Skill plus the process
  environment. The desktop helper is `terminal_tool_unavailable_reason`, applied
  before the delivery rules both transports share.

### Codex ACP model selection note

`codex-acp` applies a session's model through the Codex app-server, and it
rejects an ACP model switch whose value is neither the session's current model
nor part of the catalogue that app-server advertises (`-32602 Invalid params`).
A configured Codex model outside the built-in catalogue therefore made the
model probe record `acp_rpc_error` and the live path fail `apply_session_config`
with `runtime_switch_configuration_unavailable`, even though the same model runs
fine as the profile's projected default.

A Codex launch that carries exactly one model — a runtime switch selection, a
model-scoped probe target, or a binding's restored selection — is therefore
treated as a startup selection. Its model is merged into the adapter's
`CODEX_CONFIG` override, which `codex-acp` hands to the Codex app-server as a
config layer for that process, so the session starts on the selected model and
the ACP switch becomes a no-op. The selection is also recorded in the process
spawn snapshot, so choosing a different model restarts the process instead of
mutating one whose startup override names another model. A profile-level read
carries every configured model, names no selection, and marks nothing.

### DeepSeek Harness ACP compatibility note

DeepSeek Harness (`deepseek-harness-acp`) is a catalog-only Agent with no
Registry descriptor, so it carries no `config_option_aliases`. It advertises
reasoning as the `effort` select config option, and
`extract_probe_reasoning_efforts` already treats that spelling as reasoning
effort, so the model catalog exposes the effort values and the UI offers them.
The canonical option resolver must therefore map `effort` to `reasoning_effort`
without a Registry alias. Otherwise resolution accepts the selection from the
catalog but the attachment planner reports the field `Unavailable`, and
`apply_session_config` fails with `runtime_switch_configuration_unavailable`
(the switch row fails while `spawn_process` and `create_session` already
succeeded). Only `effort` is safe to treat as a built-in alias;
`thinking_level`/`thought_level` stay alias-gated because some dialects
advertise them as standalone option ids.

Native steering is a 0.4.32 extension: the initialize result advertises
`_meta.steering.supported: true`, and `_session/steering` injects a user message
into the turn that is already running. Vibex records that advertisement as
`AcpOperation::SessionSteering` in the per-activation operation evidence and
sends the extension only when `supported_for` accepts the current compatibility
identity and activation generation. A `{outcome: "promptRequired"}` response
means the turn ended before injection; the caller then falls back to interrupt +
resend, which remains the universal path for every Agent that does not advertise
the capability. The manager never claims a new turn for an injected message: it
appends the user timeline item against the turn already in flight.

### Cursor ACP compatibility note

`cursor-agent acp` keeps its model picker in a legacy "variants" mode by
default: one config option (`model`) whose values are frozen parameter
combinations such as `claude-opus-5[thinking=true,context=300k,fast=false]`.
Only when `initialize.clientCapabilities._meta.parameterizedModelPicker` is
`true` does it publish one config option per model parameter instead — the
reasoning parameters (`effort`, `reasoning`, `thinking`) with category
`thought_level` and the rest (`fast`, `context`, ...) with category
`model_config`. Cursor reads the reserved `_meta` key, not the plain `meta`
extension key the rest of the initialize payload uses, and live sessions and
runtime probes must advertise the same capability or the catalog would list a
model shape the session cannot accept.

Vibex keeps reasoning depth as exactly one canonical dimension, so the
discovered option set is normalized for this dialect: the depth scale
(`effort`/`reasoning`, selected by id preference plus an effort-vocabulary
check on its values) is promoted to the canonical `reasoning_effort` category
so the planner can set it live with the raw parameter id, while every other
thought-level parameter is demoted to a plain Session option. A boolean
`thinking` toggle therefore surfaces under Session options instead of being
swallowed by the structural filter or leaking `true`/`false` into the depth
scale. Because the picker switches model ids from variant strings to bare
model names, a binding persisted under the old shape is collapsed to its model
name during attachment rebuild — but only when live discovery proves the
picker is parameterized, so an older CLI that ignores the capability keeps its
bracketed ids resolvable.

## Scenario: Claude ACP Extension And Transcript Compensation

### 1. Scope / Trigger

Claude ACP may report background Agent/shell/task activity only through `_claude/*` extensions or its JSONL
transcript. These records must join the canonical event pipeline without weakening standard ACP routing.

### 2. Signatures

```text
decode_claude_extension(method, params) -> Option<ClaudeExtensionEvent>
parse_claude_transcript_line(line) -> Result<Option<ClaudeTranscriptEvent>, error>
ClaudeTranscriptTailWatcher::poll() -> Result<ClaudeTranscriptEvent[]>
```

### 3. Contracts

- Only known, versioned `_claude/background_*`, `_claude/task_*` methods decode; unknown extensions stay diagnostics.
- Transcript tail reads complete JSONL lines only and resets offset when a resumed/forked path relocates the file.
- Prompt fingerprints dedupe transcript copies of live ACP prompts; event ids dedupe repeated tail reads.
- Background work is keyed by `binding_id + activation_generation`; active work makes attachment idle sweep unsafe.
- Decoded records become `AgentEventInput` and then `CanonicalAgentEvent`, never a provider-specific timeline variant.

### 4. Validation & Error Matrix

- Malformed JSONL -> bounded diagnostic, continue at next line.
- Unknown extension -> ignore with bounded diagnostic.
- Partial final line -> retain offset and retry next poll.
- Old binding/generation -> route fence rejects before timeline/background state mutation.
- Transcript fixtures are sanitized before commit; live session extension
  values remain bounded and lossless in the authoritative Timeline.

### 5. Good/Base/Bad Cases

- Good: a live prompt and the matching transcript prompt produce one canonical prompt fingerprint.
- Base: a background task keeps its source attachment alive until completed, then idle sweep may reclaim it.
- Bad: an extension event with no routed native session is assigned to the current session by guesswork.

### 6. Tests Required

- Decoder tests cover known/unknown methods, status transitions and bounded fields.
- Tail tests cover complete/partial lines, duplicate polls and resume relocation.
- Fence tests cover binding/generation isolation and idle-sweep protection.
- Leak tests assert Debug/serialized diagnostics contain no prompt, token or native id.

### 7. Wrong vs Correct

```rust
// Wrong: unknown `_claude/*` payload is written directly to Timeline.
timeline.push(raw_params);

// Correct: decode known extension, route the fence, then normalize canonically.
if let Some(event) = decode_claude_extension(method, params) {
    attachment.handle_claude_extension(method, params);
}
```

## Scenario: Codex ACP Runtime Home And Semantic Events

### 1. Scope / Trigger

Codex ACP creates/resumes native threads, projects config/MCP/Skills into `CODEX_HOME`, decodes Codex extensions and
optionally calls unstable fork.

### 2. Signatures

```text
codex_acp_runtime_home_path(runtime_data, session_id, profile_id) -> PathBuf
ensure_private_runtime_directory(path) -> VibexResult<()>
write_private_runtime_file_atomic(path, bytes) -> VibexResult<()>
decode_codex_extension(method, params, compatibility_identity) -> Option<AgentEventInput>
plan_codex_fork(evidence, identity, generation, native_session_id) -> Option<CodexForkPlan>
```

### 3. Contracts

- Runtime home is exactly `<runtime-data>/codex-runtime-homes/<logical-session>/<profile>`; process fingerprints never
  become a home path component.
- Config projection acquires a home-local lock and atomically renames `config.toml`; native thread/history files are
  not deleted or moved by projection changes.
- Every Vibex-created Runtime Home/staging directory is owner-only (`0700` on
  Unix), and every Vibex-created projection, manifest, lock, and temporary file
  is owner-only (`0600` on Unix). Existing overly broad Vibex-owned boundaries
  are tightened before use and remain private after atomic rename.
- Private filesystem helpers inspect final entries without following symlinks,
  reject non-directory/non-file boundaries, create temporary files in the same
  directory, sync, rename, and revalidate the published file. They do not walk
  or chmod Agent-owned thread/history children.
- Non-Unix builds keep the same containment and atomic-write API; platform ACL
  hardening remains owned by the application data directory implementation.
- Diff content maps to `FileOperation` even when `rawInput` is absent. `oldText/newText` are optional lossless fields.
- WebSearch, TodoUpdate, Collaboration and ImageGeneration stay canonical product types.
- Codex `agent_message_chunk._meta.codex.phase` is decoded at the ACP boundary
  into the optional provider-neutral `AgentMessagePhase`. Accept only
  `commentary` and `final_answer`; missing or unknown metadata remains `None`
  for backward compatibility. A phase transition starts a new assistant segment
  so the final authoritative message cannot concatenate commentary into the
  user-facing answer.
- Fork requires exact negotiated `VersionedRaw` evidence for the current identity/generation.

### 4. Validation & Error Matrix

- Home lock timeout -> `codex_runtime_home_busy`.
- Temp write/rename failure -> structured storage error; previous config remains authoritative.
- Final Runtime Home symlink/non-directory ->
  `validation/acp_private_directory_invalid`; do not chmod the target.
- Existing projection symlink/non-file ->
  `validation/acp_private_file_invalid`; do not write the target.
- Create/write/sync/publish/permission failure -> stable `acp_private_*`
  storage error with only the I/O error kind in diagnostics.
- Unknown `_codex/*` -> bounded diagnostic, no timeline mutation.
- Missing or unknown Codex message phase -> preserve the text with phase `None`;
  never guess from wording or mark it as a live final answer.
- Static/old-generation fork evidence -> unavailable; never send the request.
- Unsupported image extension -> `mimeType = null` but keep a bounded image reference.

### 5. Good/Base/Bad Cases

- Good: a fingerprint/config change rewrites config atomically and the existing native thread remains resumable.
- Good: an existing Vibex-owned `0777` Runtime Home is tightened to `0700`,
  a replacement config is `0600`, and an Agent-created history child is not
  recursively modified.
- Base: Diff supplies path plus old/new text only in content; canonical FileOperation keeps all three.
- Bad: `CODEX_HOME` points at `<session>/<profile>/<fingerprint>` and strands earlier thread state.
- Bad: call `fs::write` through a symlink, rely on process umask for secrets,
  or recursively chmod the provider's native session tree.

### 6. Tests Required

- Stable-home tests assert path equality across materializations and preservation of an existing thread-state file.
- Unix permission tests assert `0700` directories, `0600` files after replace,
  broad-mode tightening, temporary cleanup, final symlink rejection, unchanged
  symlink targets, and no recursive ownership of Agent history.
- Workspace check and non-Unix compilation must keep the helper API portable.
- Diff tests assert add/update/delete mapping and old/new text preservation.
- Parity golden tests assert WebSearch/Todo/Collaboration semantic variants.
- ACP runtime tests assert `commentary -> final_answer` preserves both streamed
  phases while the final message contains only the final-answer segment.
- Fork tests assert exact identity/generation/source/encoding gating.

### 7. Wrong vs Correct

```text
Wrong: fs::write(CODEX_HOME/<fingerprint>/config.toml) through ambient umask
Correct: CODEX_HOME/<session>/<profile>/sessions + owner-only atomic .vibex projection
```

## Scenario: OpenCode ACP Model Error Bridge

### 1. Scope / Trigger

- Trigger: OpenCode keeps `session/prompt` pending while retrying a failed model
  API request and does not emit an ACP error response or notification on stdout.
- Trigger: OpenCode returns `end_turn` without any non-empty Agent message,
  thought, or new tool-call update after the model transport failed before the
  first token.
- The stderr bridge and its error codes are OpenCode-specific. Generic ACP
  agents must continue to use standard JSON-RPC responses and process lifecycle
  errors, except for the transport-agnostic empty-completed-turn guard in
  [Empty Completed ACP Turn](./acp-runtime-callbacks.md#scenario-empty-completed-acp-turn), which applies
  to every Adapter.

### 2. Signatures

OpenCode launch arguments:

```text
opencode acp --print-logs --log-level ERROR
```

OpenCode stderr fields consumed by Vibex:

```text
message="stream error"
session.id=<native-session-id>
small=<true|false>
error.error=<model API error>
```

Runtime correlation and failure:

```text
AcpProcess.pending_prompt_requests[native_session_id] = json_rpc_request_id
user-action-required main stream error -> session/cancel { sessionId }
                                       -> provider/opencode_model_api_error
retryable main stream error -> provider/opencode_model_api_retrying
                            -> progress, eight errors, or two-minute deadline
```

### 3. Contracts

- Effective OpenCode args include `--print-logs` and `--log-level ERROR` when
  absent. Existing same-name args are preserved and never duplicated.
- The effective args, including injected logging args, are used for process
  spawn diagnostics, session metadata, and pool command fingerprints.
- Only `message="stream error"` lines associated with a currently pending
  `session/prompt` and active native session may affect a turn.
- `small=true` identifies title/summary generation and must never fail the main
  turn. A main `small=false` error that requires user action, including exhausted
  usage/quota, rate limiting, insufficient balance/credit, billing/subscription,
  or authentication failure, fails immediately. OpenCode 1.18.1 may emit only one
  such error and then honor a multi-hour `Retry-After`; waiting for a second log
  line leaves the product in `running` indefinitely.
- Other main errors remain retryable. The first error in a retry window emits a
  canonical `opencode_model_api_retrying` Timeline error with a stable provider
  correlation id, so clients show the provider failure without treating it as a
  turn boundary. Eight consecutive errors or two minutes of model-stream silence
  fail the turn. A non-empty Agent message, thought, or new tool-call update proves
  progress, resets the consecutive error count, and slides the silence deadline.
  A later error starts a new retry window from zero.
- The pending JSON-RPC sender is the race arbiter. Vibex sends `session/cancel`
  only when the stderr path successfully removes that sender before a normal
  ACP response does.
- Response, send failure, timeout, shutdown, process exit, and pooled-session
  removal must clear prompt correlation state. No lock may be held while
  sending `session/cancel` or completing a pending sender.
- A conversation turn has no wall-clock deadline. `session/prompt` waits until
  the Agent answers, the process exits, or the turn is cancelled: a long model
  call, a long build and a long tool run are ordinary work, and ending the turn
  at a fixed hour threw away the answer the reader was waiting for. Silence is
  reported to the reader instead — the desktop composer shows a stall notice
  after ten quiet minutes and offers stop-and-continue — and only an explicit
  stop ends the wait. Deadline-bound requests keep their own waits: handshake,
  session load, authentication, probes, steering and channel control are still
  fault detectors with a deadline.
- OpenCode writes model failures to stderr independently from the stdout
  JSON-RPC response. A terminal prompt RPC error keeps its prompt correlation
  for a bounded 250 ms stderr-drain window before classifying the response; a
  one-second detached cleanup removes the correlation if the awaiting caller
  was cancelled. Never assume cross-pipe write order equals reader-task order.
  In particular, one delayed stdout progress event may slide the recovery
  deadline but must not permanently disarm it.
- User-visible errors use stable code `opencode_model_api_error`; their session
  message is bounded and preserved, while the raw stderr copy is independently
  redacted before becoming diagnostic context.
- A normal OpenCode `end_turn` requires evidence of model-stream progress. If
  the turn has no non-empty Agent message, thought, or new tool-call update and
  no permission/elicitation remains pending, Vibex returns
  `opencode_model_api_error` and emits no synthetic empty final Agent message.
  This covers OpenCode versions that reduce a malformed HTTP 200 response or
  other pre-token transport failure to a zero-token `finish=unknown` turn
  without writing a parseable `stream error` line.

### 4. Validation & Error Matrix

- Standard ACP JSON-RPC error -> `provider/acp_rpc_error`.
- OpenCode prompt RPC error whose correlated stderr arrives during the bounded
  drain -> preserve the stderr reason as `provider/opencode_model_api_error`.
- OpenCode title stream error (`small=true`) -> ignored for main-turn state.
- OpenCode usage/quota/rate-limit/balance/billing/authentication stream error ->
  immediate `provider/opencode_model_api_error` plus `session/cancel`.
- First retryable OpenCode main stream error -> correlated
  `provider/opencode_model_api_retrying`; keep waiting within the recovery window.
- Agent message/thought/new tool-call progress after an error -> reset the
  consecutive count; later errors start a new recovery window.
- Eighth consecutive correlated OpenCode main stream error ->
  `provider/opencode_model_api_error` plus `session/cancel`.
- One correlated retryable error followed by two minutes of silence ->
  `provider/opencode_model_api_error` plus `session/cancel`.
- OpenCode `end_turn` with no model-stream progress and no pending host input ->
  `provider/opencode_model_api_error`; no empty final Agent message.
- Stream error for an unknown/inactive session -> diagnostic tail only.
- A deadline-bound request that expires before a stderr failure ->
  `process/acp_request_timeout`; a late stderr line must not cancel a newer or
  already completed request. A prompt has no such deadline, so this code never
  ends a turn.

### 5. Good/Base/Bad Cases

- Good: a transient upstream 500 recovers after several retries; subsequent
  model progress resets the budget and the turn continues without cancellation.
- Good: an upstream failure remains unavailable through eight consecutive
  errors; Vibex ends the turn with the bounded original reason and OpenCode receives one
  cancel instead of retrying forever.
- Good: `Free usage exceeded, subscribe to Go` or the underlying `Rate limit
  exceeded` fails on the first correlated main error, enters session `error`, and
  appends a provider-neutral Timeline error that GPUI renders.
- Good: one transient 5xx is visible as a correlated retrying error; recovery
  removes the pending state, while silence reaches the two-minute deadline.
- Base: title generation fails while the main model succeeds; the turn returns
  normally and no cancel is sent.
- Base: another ACP agent writes similar stderr text; Vibex retains it only as
  diagnostics because the profile is not OpenCode.
- Bad: every stderr error fails the first active turn without matching
  `session.id` to its pending prompt.
- Bad: Vibex keeps the turn open after OpenCode has already logged repeated
  unrecoverable API failures; there is no prompt deadline left to end it.

### 6. Tests Required

- Unit tests parse quoted logfmt fields, strip known AI SDK error prefixes, and
  reject unrelated and `small=true` lines.
- Argument tests assert missing logging flags are appended only for OpenCode
  and existing flags are not duplicated.
- Unit tests classify real OpenCode 1.18.1 usage-limit/rate-limit text as
  user-action-required while leaving 5xx/service-unavailable errors retryable.
  Account exhaustion counts as user-action-required in every wording the gateway
  uses for it, including the `Insufficient account funds` a plan that does not
  cover the selected model produces: read as retryable, it spends the turn's
  whole error budget on a request that can never succeed.
- Mock-process tests emit one correlated usage-limit error and assert immediate
  `opencode_model_api_error`, session `error`, a persisted Timeline error, and one
  `session/cancel` notification.
- Mock-process tests emit eight correlated retryable main errors without a prompt
  response and assert fast `opencode_model_api_error` completion plus exactly
  one `session/cancel` notification.
- Mock-process tests emit one retryable error, one nearby progress update, and
  then silence; assert a correlated `opencode_model_api_retrying` event followed
  by deadline failure despite cross-pipe scheduling order.
- Repeated mock-process tests write stderr before a terminal stdout RPC error and
  assert high-load scheduling still preserves `opencode_model_api_error` rather
  than degrading to `acp_rpc_error`.
- Mock-process tests emit seven errors, model-stream progress, then seven more
  errors and a successful response; progress must reset the error budget and no
  cancellation may be sent.
- Mock-process tests emit a title error followed by a successful prompt and
  assert the main turn completes without cancellation.
- Mock-process tests return `end_turn` without message, thought, tool, or pending
  permission activity and assert `opencode_model_api_error` with no final Agent
  message.

### 7. Wrong vs Correct

#### Wrong

```text
session/prompt -> OpenCode retries model API forever
               -> ACP stdout stays silent
               -> Vibex keeps the turn running until the reader stops it
```

#### Correct

```text
session/prompt -> correlate native session with JSON-RPC id
stderr usage/rate/billing/auth error -> fail immediately
stderr retryable error -> show correlated retry state
                       -> progress, x8 threshold, or two-minute deadline
                       -> atomically remove sender and send session/cancel
                       -> return opencode_model_api_error
```

The bridge restores a bounded provider-neutral turn lifecycle while keeping the
non-standard stderr dependency isolated to the OpenCode profile.

## Scenario: ACP Background Work Lifecycle

### 1. Scope / Trigger

An ACP turn may finish while an Agent-owned child or background task is still
running. The attachment must remain alive, and every client must see that work
as active until an explicit terminal event arrives.

### 2. Signatures

```text
decode_background_work(notification, attachment) -> Option<BackgroundWorkUpdate>
BackgroundWorkRegistry::apply(update, compatibility_identity) -> Option<NormalizedAgentEvent>
BackgroundWorkRegistry::stop_all(compatibility_identity) -> Vec<NormalizedAgentEvent>
```

### 3. Contracts

- Keep the active registry on the fenced ACP attachment. Native task identity
  never crosses a binding or activation generation and is never persisted as a
  provider-native id.
- Normalize explicit child-session lifecycle, `subagent_update` state,
  explicit background tool-call state and adapter task events into the existing
  `background_task` collaboration payload. Repeated starts become progress;
  only a recorded active item may emit its terminal state. Coalesce child
  session ids and aliased async-task ids onto one stable correlation id so
  launcher tool calls and child lifecycle streams do not duplicate or strand
  active rows.
- Advertise an Agent-specific lifecycle capability only to that Agent
  (`_meta["opencode/child-session-updates"]` for OpenCode, `subagents` for
  Codex). Ignore unknown methods, malformed states, unrelated root-session
  events and unrecognized lifecycle strings without guessing a task state.
  Codex's standard child-session support and background-task updates remain
  separate normalized lifecycle sources.
- Active background work blocks idle sweep, warm-process eviction and session
  configuration changes, and contributes to the live attachment count.
- A completed parent prompt does not settle or hide active background work.
  Timeline collaboration events reach desktop, mobile and TUI through the
  existing session event path; the TUI derives its task band from that same
  timeline projection.
- Process loss or attachment detach closes remaining active rows as stopped.
  An interrupted foreground turn alone does not stop background work.
- Bound registry entries, native identifiers and display strings; do not put a
  task's command line or child session id in summaries or diagnostics.

### 4. Validation & Error Matrix

- Wrong root session -> no registry or timeline change.
- Unknown state, malformed update or duplicate terminal event -> ignore.
- Duplicate active update -> progress for the existing correlation id.
- Registry capacity reached -> reject only the new item; preserve existing
  holds and rows.
- Attachment stop or process crash -> emit terminal updates for all active
  items before dropping the session event sink.

### 5. Good/Base/Bad Cases

- Good: the main prompt ends, two child sessions remain active, both keep the
  attachment resident and appear in the background-work band until completion.
- Base: an Agent that uses only a synchronous foreground tool call continues
  through the ordinary turn lifecycle without a synthetic background row.
- Bad: infer completion from `end_turn`, an absent child update, process
  inactivity or a guessed child session id.

### 6. Tests Required

- Decoder tests cover OpenCode child updates, generic ACP subagent state,
  background tool-call metadata, DeepSeek lifecycle markers and unknown states.
- Registry tests cover duplicate starts, progress, terminal transitions,
  per-root isolation, bounded capacity and attachment-stop cleanup.
- Runtime tests verify the OpenCode-only initialize capability, runtime hold,
  idle/configuration sweep exclusion, event delivery and attachment teardown.
- Surface tests verify the collaboration count follows the live timeline and
  returns to zero at terminal status.

### 7. Wrong vs Correct

```text
Wrong: session/prompt ends -> mark session idle -> let idle sweep stop ACP
Correct: child lifecycle remains active -> retain fenced attachment -> publish
         normalized collaboration progress -> release only on terminal state
```
