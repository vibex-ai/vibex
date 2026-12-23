# ACP Runtime Architecture

> **Authority**: this document records the transport-level architecture decision
> behind Vibex's Agent runtime. Operational contracts live in
> [Agent Session Protocol](../specs/runtime/agent-session-protocol.md),
> [Runtime Switch Coordinator](../specs/runtime/runtime-switch.md), and
> [Provider Configuration](../specs/runtime/provider-config.md). Read those for
> signatures, error matrices, and required tests.

## Decision: ACP Is The Only Online Transport

Every online Agent session — Claude, Codex, and every other Agent CLI — reaches
Vibex over the Agent Client Protocol through a managed ACP Adapter.

```text
Agent identity  ⟂  transport

claude   -> managed Claude ACP Adapter   -> ACP host
codex    -> managed Codex ACP Adapter    -> ACP host
opencode -> native ACP                   -> ACP host
others   -> native ACP or an ACP Adapter -> ACP host
```

Vibex keeps Agent identity (`AgentId`: `claude`, `codex`, `opencode`, …) as a
product concept. Identity no longer selects a protocol.

Why this holds:

- One process layer, one session-attachment layer, one permission surface, and
  one terminal host instead of one per vendor SDK.
- One session-config and mode API.
- One process/attachment snapshot, activation generation, and event sequence.
- One Agent install, version-check, and health-probe path.
- One session resume/load/fresh fallback ladder.
- One process spawn fingerprint and stale-detection rule.
- One runtime hot-switch orchestrator.
- Onboarding a new Agent does not require a new full Provider runtime.

Consequences that are non-negotiable:

- `crates/agent-claude` and `crates/agent-codex` stay offline-only. Transcript
  import and sanitized parity replay may live there; online providers, native
  SDK dependencies, and native smoke binaries must not return.
- `ProviderKind` is configuration, import, diagnostics, and provenance metadata.
  It is never a Logical Session identity or an online dispatch key.
- Production runtime rollback may select a previously verified ACP Adapter
  version or compatibility descriptor. It must never restore a native route, a
  native SDK, a legacy binding table, or `ProviderKind`-based online dispatch.

## What ACP Does Not Guarantee

"Unified ACP" is a transport statement, not a capability statement. ACP does not
guarantee that every Agent:

- supports session resume or `session/load`;
- exposes models or reasoning effort;
- emits complete background-task events;
- carries the file, command, and collaboration semantics the product needs in
  its generic tool-call shape;
- allows base URL, API key, or provider change inside a live process;
- expresses Skills on the wire at all;
- gives fork, rollback, and delegation the same meaning.

Therefore the architecture is:

```text
unified ACP transport
  + an Agent compatibility registry
  + runtime capability probing
  + conservative fallback
```

Capability decisions follow this precedence:

```text
runtime initialize capabilities
  > provider profile compatibility override
  > built-in Vibex compatibility table
  > conservative fallback
```

Model discovery is evidence, not a universal allow-list. Each exact Adapter
compatibility descriptor classifies its model catalogue as closed, advisory, or
probe-required and declares whether explicit models are selected through live
ACP configuration or through a pre-session Provider projection. Provider model
ids remain product ids in durable state, are translated only at the Adapter
boundary, and must converge before prompt admission. In particular, an advisory
built-in catalogue must not reject a model explicitly configured for a custom
Provider; an Adapter that requires startup projection must not retry that model
through a catalogue-gated live mutation after session creation.

Adapter-level quirk compatibility stays inside the adapter module
(`crates/agent-acp/src/protocol.rs` documents the current wire quirks). ACP
method names, JSON-RPC ids, and raw update payloads must never leak into the
UI or the business layer:

```text
ACP JSON-RPC -> AcpEvent -> ProviderEvent (crates/agent/src/adapter.rs) -> TimelinePayload -> UI
```

## Host Capability Surface

Vibex is the ACP *host*: it declares to each Agent which host capabilities it
will serve, then implements them. The declaration is built from typed profile
configuration, not hardcoded per Agent
(`AcpProviderConfig` in `crates/core/src/provider.rs`).

| Host capability | Wire surface | Default | Owner |
| --- | --- | --- | --- |
| Text file read/write | `fs.readTextFile` / `fs.writeTextFile` | on (dialect-gated) | Workspace file service with path canonicalization |
| Terminal tools | `terminal` | **off** (`terminal_tools`) | Terminal host behind the permission system |
| Terminal auth | `auth.terminal` | **off** (`terminal_auth`) | Login terminal action, never a timeline token |
| Session config options | `session.configOptions.boolean` + `session/new` / config updates | on | Provider-neutral session config state |
| Session notices & compaction | `session.notices`, `session.compaction` (`notice`, `compaction_update`, `compaction_summary_chunk`) | on (policy-gated) | Runtime system notices & turn-liveness tracking |
| Token usage telemetry | `session.tokenUsage` (`token_usage`, `usage_update.cumulativeUsage`) | on (policy-gated) | Provider-neutral usage telemetry pipeline |
| Structured & URL elicitation | `elicitation.form`, `elicitation.url`, `elicitation/create`, `elicitation/complete` | on (strict `http`/`https` validation) | Elicitation card & host callback bridge |
| Account quota telemetry | `quota/status`, `quota/status_update` (`agentCapabilities.quota`) | capability-gated (anti-wake) | `AgentSubscriptionQuotaService` cache & limit notices |
| Claude SDK stream (Claude only) | `_meta.claudeCode.emitRawSDKMessages` on `session/new`, `session/load`, `session/resume` (filtered to the `system` subtypes in `CLAUDE_RAW_SDK_SYSTEM_SUBTYPES`) + `options.includeHookEvents`; received as `_claude/sdkMessage` | on | Retry status, hook-failure and Claude Code notices, background-work holds (`claude_sdk.rs`) |
| Streamed command output (Claude only) | `_meta.terminal_output` + `_meta.terminal_output_delta`, without `terminal` | on | Live command output and exit code on the tool card; Claude Code runs the command itself |
| Session list / import | `session/list`, `session/load` | capability-gated | Local history scan and import picker |
| MCP forwarding | `session/new.mcpServers` | per profile matrix | Enabled MCP descriptors only |
| Redacted debug log | n/a (local) | redacted | Bounded ring buffer of incoming/outgoing/stderr |

The pinned schema crate is `agent-client-protocol-schema = "=1.26.0"` on **ACP v1** (`ProtocolVersion::V1`). ACP v2 (`unstable_protocol_v2`) is intentionally deferred until after `0.2.0`.

Claude Code also stamps updates with a nested `_meta.claudeCode` object (real
tool name, the subagent's `parentToolUseId`, the tool's structured result).
`claude_meta.rs` reads a bounded projection of it into the flat event metadata
under `claude_*` keys; `ClaudeCodeMeta::from_event_meta` reads it back.
`claude_parent_tool_use_id` survives summary depth so collapsed and remote rows
can still be placed under the subagent that made them. Claude sessions also set
`CLAUDE_CODE_THINKING_DISPLAY=summarized` unless the user chose a mode, so
thinking text is sent at all.

Rules:

- **Default conservative.** A new host capability ships off. Turning it on is an
  explicit profile decision with a visible injection preview.
- **Terminal work is permissioned.** Creating a terminal or running a command on
  an Agent's behalf raises a permission request that shows command, args, cwd,
  risk, and a redacted env summary. Denial must reach the Agent as a refusal,
  not a silent failure.
- **Configured secrets resolve late and print never.** MCP env and auth material
  resolve before process start and debug logs show only redacted references.
  Authoritative session content is not keyword-redacted after an Agent emits
  it; users must be able to inspect commands, warnings, errors, and tool output
  without false-positive placeholders.
- **MCP forwarding is opt-in per profile.** Disabled servers are omitted, and an
  invalid descriptor fails session start with a typed validation error instead of
  starting a half-configured session.
- **Tool text is bounded in the timeline, and kept whole beside it.** A row
  cuts a tool's input and output to `AgentEventRawExtension::ROW_TEXT_LIMIT`
  (4 KB) so pages, live events and remote snapshots stay small. When a settled
  tool said more, the event carries an `AgentEventFullDetail` (each text up to
  `FULL_DETAIL_TEXT_LIMIT`, 1 MB, plus the Agent's diffs, 8 MB in all, with
  `truncated` set when anything was cut); storage moves it to
  `agent_timeline_item_details`, marks the row `hasFullDetail`, and deletes it
  with the row or session. Such a row leaves storage, live or paged, at
  `Summary` depth; a reader that opens the activity sends
  `FetchTimelineItemRequest.includeFullDetail` and gets it back at `Detail`
  depth. Older readers and servers keep the bounded row. A local fork copies
  the details with its rows; a session cloned from another instance drops the
  marker.
- **Readers see the Agent's display rendering.** For Claude Code, whose ACP
  `content` is a cleaned rendering of the result, the row carries it as
  `displayOutput` and readers prefer it to the model-facing `rawOutput`
  (`tool_detail.rs`).

## Process Strategy

`AcpProcessStrategy` (`crates/core/src/provider.rs`) selects how ACP processes
map to Vibex sessions:

| Strategy | Meaning |
| --- | --- |
| `PerSession` (**default**) | One Vibex session owns one ACP process |
| `PerProfilePool` | Compatible sessions under the same profile and workspace share one process |
| `Auto` | Start isolated; pool only after a capability probe proves it safe |

`PerSession` is the default because it is compatible with every ACP CLI, keeps
one crash to one session, and cannot cross session context.

Pooling requires all of the following, and falls back to `PerSession` with a
recorded diagnostic when any is missing:

- the Agent returns distinct `sessionId`s from `session/new`;
- the Agent carries `sessionId` reliably on `session/prompt` and
  `session/update`;
- Vibex can route every update to the right Vibex session by native session id;
- resume, listing, and close behave per session rather than per process.

Pool identity must never be just the Agent id. It is keyed by provider profile,
workspace root, and fingerprints of the resolved command and env, so a config or
credential change starts a new pool instead of reusing a stale one. Env
fingerprints are hashes; secrets never enter a pool key that can be logged.

A pooled process runs one prompt at a time unless a specific Agent is proven to
handle concurrent prompts. When a pooled process exits, every attached session
must receive a recoverable error — pending requests failed, pending permissions
cancelled, pool entry removed.

### Detached Agent daemons

Every managed ACP process leads its own process group, and stopping it kills
the group. Some Agent CLIs still start a background service of their own and
detach it with `setsid` — observed with OpenCode's `serve --service` and Cline's
hub daemon — which takes it out of the group and, once its parent exits, out of
the runtime's process tree. The idle sweep never sees such a process, and it
survives runtime restarts.

`crates/desktop-runtime/src/agent_daemons.rs` reclaims them:

- a process is a candidate when it was adopted by init or by the user's
  `systemd --user` manager and its command line names a file under the managed
  install root, `<home>/acp-agents/agents/<agent>/`; the directory under that
  root is its Agent. Nothing outside the root is ever touched, so a dev server
  an Agent started stays. A child of the runtime itself is never a candidate,
  which also makes a runtime running as pid 1 — a container's init, adopting
  every orphan itself — find nothing rather than end its own Agents;
- it is ended only when no attached process of the same Agent remains anywhere
  — one the runtime runs, ACP or terminal mode, or one run from a shell — and
  only after that has held for two minutes. The sweep runs every minute, and
  its first pass at startup is what clears daemons a previous run left behind;
- at shutdown, after the Agent runtime has stopped, one more pass skips the
  grace period;
- every due daemon and the processes below it get `SIGTERM` together, then
  `SIGKILL` after one second; every signal is preceded by a check of the pid's
  start time, so a reused pid is never hit;
- the command line is never logged, because an Agent's arguments can carry
  credentials.

The scan reads `/proc`, so it runs on Linux only.

## Agent Import And Replay Compatibility

Online sessions use ACP. Provider-specific Claude and Codex crates retain only
read-only transcript import and deterministic replay behavior, documented in
[Agent Replay Parity](../parity/agent-replay.md); they are not alternate online
runtimes.

**Golden event compatibility.** Each replayed Agent event kind provides:

```text
sanitized provider transcript fixture
expected canonical timeline fixture
```

Replay must be deterministic: every fixture is replayed twice per run and must
match itself. Live ACP output may be richer than imported transcripts, but
supported information must not be lost or misclassified when normalized.

**Inputs that fixtures must keep covering.** Claude: streaming text, thinking
deltas, tool calls, tool-input JSON deltas, MCP injection, Skills projection,
model selection, reasoning-effort probing, slash commands, permission requests,
image and file attachments, session resume, external transcript import. Codex:
real model list, per-model reasoning efforts and defaults, base URL / API key /
model provider / wire API, per-session-and-profile runtime home, MCP and Skills
runtime-home injection, thread resume, agent message, reasoning, plan, command
execution, file changes, MCP tool, dynamic tool, collaboration tool, web search,
todo list, fork/rollback capability, terminal activity hooks, external transcript
import.

Fixtures are sanitized, read-only, and scanned for real home paths and
API-key-shaped tokens. Recording new fixtures is env-gated, may capture only
through a managed ACP Adapter, and must pass every line through sanitization
before commit.

## Anti-Patterns

- Letting the frontend see `session/update`, `session/prompt`, JSON-RPC ids, or
  any ACP method name. The frontend consumes provider profiles, session config
  state, permission requests, tool calls, terminal actions, and import
  candidates.
- Assuming a catalog entry's declared capability instead of probing the runtime.
- Enabling `PerProfilePool` from configuration alone, without the routing
  guarantees above.
- Routing an update with no `sessionId` by guessing the current session while
  pooled. Record a diagnostic instead.
- Writing an unknown ACP extension payload straight into the timeline.
- Keeping a provider-specific ACP client alive alongside the generic runtime
  once the generic runtime covers it. Special cases belong in the compatibility
  layer, not in a parallel production client.

## Evidence Map

| Area | Source |
| --- | --- |
| Generic ACP runtime | `crates/agent-acp/src/runtime.rs` |
| ACP client, provider, event mapping | `crates/agent-acp/src/lib.rs`, `crates/agent-acp/src/events.rs` |
| ACP wire quirks and typed params | `crates/agent-acp/src/protocol.rs` |
| Bridge contract | `crates/agent-acp/src/bridge_contract.rs` |
| Provider-neutral `ProviderEvent` & adapter traits | `crates/agent/src/adapter.rs` |
| Provider-neutral `AgentManager` | `crates/agent/src/manager.rs` |
| Provider profile and capabilities | `crates/core/src/provider.rs` |
| Agent catalog | `crates/core/src/agent_config.rs` |
| ACP typed config, presets, validation | `crates/config-switch/src/lib.rs` |
| Terminal domain types | `crates/core/src/terminal.rs` |
| Agent import and replay fixtures | [Agent Replay Parity](../parity/agent-replay.md), `crates/agent-claude/tests`, `crates/agent-codex/tests` |
