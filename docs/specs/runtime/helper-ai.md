# Utility / Helper AI

The Helper AI is the shared foundation for small, built-in, **use-and-discard**
model calls: rephrasing a composer draft, writing a commit message, and similar
features. It is deliberately not an Agent session. A helper call is one system
prompt, one user message and one text reply — no history, no tools, no process,
no timeline. Tracking issue: vibex-ai/vibex#48 (PR1 is this foundation; the
prompt rephraser and commit-message generation build on it; see
[Consumers](#consumers)).

## Ownership

| Piece | Owner |
| --- | --- |
| Preferences (`DesktopUiStateV1.helper_ai: HelperAiUiState`) | `crates/desktop-model/src/helper_ai.rs` |
| Wire contracts (`HelperTarget`, `HelperCompletionRequest`, `HelperCompletion`, `helper_*` codes) | `crates/core/src/helper_ai.rs` |
| The one-shot client (`helper_ai::complete`) | `crates/desktop-runtime/src/helper_ai.rs` |
| The backend entry point (`ManagementBackend::helper_complete`) | `crates/vibex-backend` (native implementation only) |
| Settings → Helper AI page and its Test button | `crates/vibex-settings-ui/src/sections_workspace.rs` (`render_helper_ai_page`), wired in `apps/desktop/src/app/foundation_settings.rs` |

A client never builds an upstream request itself. It sends a
`HelperCompletionRequest` through the backend and renders the answer or the
error code.

## Preferences

`HelperAiUiState` is additive (`#[serde(default)]`), so a state file written
before it existed decodes with the source **Off**. Nothing is ever sent while the
source is Off.

| Field | Default | Normalized range |
| --- | --- | --- |
| `source` | `Off` | `Off` / `Gateway` / `Provider` |
| `gateway_model` | none | trimmed, ≤ 512 chars, blank → none |
| `provider_profile_id`, `provider_model` | none | same |
| `temperature_tenths` | 2 (0.2) | 0–20 |
| `max_output_tokens` | 1024 | 128–8192 |
| `timeout_secs` | 30 | 5–120 |
| `include_project_context` | false | — (read by helpers that support it) |

## Paths

**Gateway (default).** `POST {ModelGatewayService::base_url()}/v1/chat/completions`
with `{model, messages:[system?, user], temperature?, max_tokens, stream:false}`.
The call:

- sends `x-vibex-agent: vibex-helper`, which the gateway normalizes to the
  `helper` identity, so the request ledger and usage statistics attribute it
  there;
- sends no `Origin` and bypasses any system proxy, because the gateway perimeter
  only serves loopback non-browser callers;
- carries no Key: routing, translation, cooldowns, token ceilings and the ledger
  all apply exactly as for an Agent call;
- names a routable gateway model (`group/<route>/<model>`, the snapshot's
  `display_id`).

A gateway that is not listening answers `helper_gateway_unavailable` before any
network call.

**Provider (fallback).** For users without the gateway, a saved, enabled
Provider is called directly:

1. Endpoint by preference: a typed API endpoint for Chat Completions, then
   Anthropic Messages, then Responses, then Gemini; an untyped API endpoint is
   tried as Chat Completions.
2. A model alias in the Provider's metadata resolves to its upstream id.
3. The body is rendered by the gateway's own `build_upstream_request`, the URL
   by `endpoint_url`, auth by `apply_auth` and the Provider's literal headers by
   `resolved_provider_headers`/`apply_provider_headers` — the same functions the
   gateway uses, made public for this purpose.
4. The Key is resolved with `secrets::resolve_provider_secret_reference`. A
   credential without a Secret reference (a local runtime such as Ollama) is
   called without auth.
5. The whole reply is read with `parse_reply`.

**Agent Account (zero-config local CLI).** `HelperTarget::AgentAccount { agent_id, model }`
executes a non-interactive, zero-session-persistence one-shot command through a
signed-in local Agent CLI (`claude`, `codex`, `gemini`, `opencode`) without
requiring Model Gateway or a saved Provider Profile. See
[Zero-Config Agent Harness](zero-config-agent-harness.md#9-zero-config-helper-ai-helpertargetagentaccount).

## Errors

Every failure is a `VibexError` with one of these codes. Messages never contain
a Secret: the Key is only written into a header, and transport errors replace
their URL with `<endpoint>`.

| Code | Meaning |
| --- | --- |
| `helper_not_configured` | No model / Provider, the Provider is missing or disabled, has no usable endpoint, or its Key cannot be read |
| `helper_gateway_unavailable` | Source is Gateway but the gateway is not listening |
| `helper_timeout` | The call did not finish within `timeout` |
| `helper_upstream` | The gateway or Provider refused or was unreachable. A gateway refusal keeps the gateway's own `code` in the message and in the `gateway_code` diagnostic |
| `helper_empty_reply` | The model answered with no text |
| `helper_unavailable` | The backend cannot run helpers (see below) |

## Runtime scope

Helper calls run only on a **local** runtime: the gateway listens on that
machine's loopback. `ManagementBackend::helper_complete` has a default
implementation that answers `helper_unavailable` ("helper unavailable on remote
runtime"); only `NativeBackend` overrides it. Remote (`WebRemoteBackend`) and
disconnected backends therefore return a capability error. A remote route is a
later protocol addition.

## Reply post-processing

`complete` returns the reply trimmed and otherwise unchanged. `unwrap_reply`
strips one unambiguous wrapping (a single fenced block, or one pair of straight
double quotes with none inside); each feature decides whether to apply it,
because a fence may be content for one helper and wrapping for another.

## Consumers

### Commit-message generation (Git panel)

The Git panel's commit box has a sparkle button (`generate-commit-message`,
`apps/desktop/src/code_workbench.rs`; pure logic in
`apps/desktop/src/code_workbench/commit_message.rs`).

- **Gate.** The target is resolved from `HelperAiUiState` at press time
  (`commit_assist_run`, through `HelperAiUiState::target`, which every helper
  shares), scoped per authority (`helper_ai_by_authority`). Source Off or an
  incomplete source sends nothing and shows a short hint linking to Settings →
  Helper AI. When driving a remote runtime that advertises `helper_ai`, the
  desktop calls `ManagementBackend::complete_helper_ai` over Remote v2 so the
  completion runs against the remote authority's Model Gateway and provider
  credentials without copying secrets to the client; only older runtimes
  without `helper_ai` report `helper_unavailable`. The button is disabled while
  no change is selected or a Git mutation runs.
- **Input.** The changes the commit takes — the panel's selected rows, since a
  commit with paths records their working-tree state — each read through
  `git_diff` (staged and unstaged halves), plus the last 10 commit subjects
  from `git_history`. Nothing else from the workspace is sent. The reads are
  synchronous `git` processes, so they run on Tokio's blocking pool, four diffs
  at a time beside the history read (`read_bounded`), not one after another on
  an async worker.
- **Prompt.** `build_commit_prompt`: recent subjects, a file list with status
  (≤ 200 names), then one `=== path ===` section per diff. The whole prompt is
  capped at 24 KB; every section header is reserved first and the bodies share
  the rest fairly, cut on line boundaries with a `[… diff truncated, N more
  lines]` marker. Diffs are read for at most 64 files; the rest are counted. An
  empty selection is refused (`commit_message_nothing_selected`) before any
  call. The system prompt asks for a subject ≤ 72 characters in the imperative,
  an optional body wrapped at 72, the repository's own conventions, and only
  the message.
- **Reply.** `unwrap_reply` is applied (a fence or quotes around a commit
  message are always wrapping), a leading `Commit message:` / `Commit:` label is
  dropped — alone on the first line or in front of the subject — and trailing
  spaces are trimmed. An empty result is `helper_empty_reply`.
- **Placement.** The box's text is captured when the request leaves. If it is
  unchanged when the reply arrives the message is written with `replace_all`,
  so Ctrl+Z restores the previous text; otherwise the box is left alone and the
  message is offered under it with **Replace message** / dismiss.
- **Progress.** While running the button shows a spinner and a second press
  cancels (dropping the task aborts the request). A workspace switch, a switch
  between local and remote runtimes, a revert, and a commit or amend starting
  or finishing all cancel a running request and clear any notice or
  suggestion, so a message written for changes already committed or reverted
  never reaches the box. An offered suggestion is content-sized up to 120px
  and scrolls beyond that (a tracked `ScrollHandle` with a pinned bar, not
  `overflow_y_scrollbar()`, which collapses inside the auto-height frame).
- **Errors.** Every `helper_*` code maps to its own localized line; codes are
  never shown. Configuration-related ones link to the settings page.

### Composer prompt rephraser

| Feature | Where | Notes |
| --- | --- | --- |
| Composer prompt rephraser (PR2) | `apps/desktop/src/composer_rephrase.rs` | See `docs/specs/surfaces/desktop-composer-sidebar.md` → *The Prompt Rephraser* |

The rephraser resolves its target through `HelperAiUiState::target` (via
`helper_ai_target`), so it sends nothing while the source is Off: the wand
opens a setup hint pointing at this settings page instead. On a remote runtime
that advertises `helper_ai`, it runs through `ManagementBackend::complete_helper_ai`
against the remote authority; on older runtimes without `helper_ai` it shows the
`helper_unavailable` copy without making a call. It:

- masks inline tokens and attachment markers as `⟦n⟧` placeholders before the
  call and refuses a reply that loses, duplicates or invents one
  (`rephrase_lost_attachment`);
- applies `unwrap_reply` to the answer (a rewritten prompt wrapped whole in a
  fence or quotes is wrapping, not content);
- reads `include_project_context`: the *Improve with context* mode always sends
  `CLAUDE.md` / `AGENTS.md` (8 KB each) as helper-only context, and the other
  modes do so when the switch is on. The files go in the system prompt and never
  into the Agent message;
- maps every `helper_*` code to its own localized sentence, with a link back to
  this page for `helper_not_configured` and `helper_gateway_unavailable`.

The localized copy for the Helper AI's own failures (`helper_not_configured`,
`helper_gateway_unavailable`, `helper_timeout`, `helper_upstream`,
`helper_empty_reply`) lives once in `helper_ai_error_copy` next to
`helper_ai_target` in `apps/desktop/src/app/foundation_settings.rs`, for every helper to share;
`helper_unavailable` is phrased by each feature, since it is the feature that
is unavailable on a remote runtime.

## Tests

- `crates/desktop-model/src/helper_ai.rs`, `ui_state.rs`: defaults, clamping,
  legacy state without `helperAi` decodes as Off, round trip, and the shared
  `target()`.
- `crates/desktop-runtime/src/helper_ai/tests.rs`: request bodies and reply
  parsing per protocol, endpoint preference, error mapping, and loopback mock
  servers for the gateway path (identity header, no Origin, timeout) and a
  keyless direct Provider.
- `crates/model-gateway/tests/gateway.rs`
  (`a_helper_call_is_served_and_attributed_to_the_helper_identity`): a real
  gateway serves the helper's non-streaming call and records it as `helper`.
- `apps/desktop/src/app/tests/settings_and_helper_ai.rs`: section order, icon assets, localized page source,
  search routing, and the Test request built from preferences.
- `apps/desktop/src/code_workbench/commit_message.rs`: prompt building (cap
  never overrun at any budget, file headers kept, recent subjects,
  empty-selection refusal), the diff reads per change and their bounded,
  ordered parallel run, reply cleanup, the "edited meanwhile" guard, target
  resolution, which hints link to Settings, and error copy;
  `apps/desktop/src/code_workbench.rs`: button placement (source guard), the
  Off and remote hints, the fill / offer paths, a commit cancelling a
  running request and clearing a suggestion, and the suggestion preview's
  capped, scrolling layout (gpui tests); `crates/vibex-locale/src/locale.rs`
  (`commit_message_copy_rows_cover_all_shipped_languages`): every commit-message
  line has a row for the seven added languages.
- `apps/desktop/src/composer_rephrase.rs`: placeholder masking (lost,
  duplicated, invented), prompts per mode with context capping, reply
  unwrapping, the request built from preferences, the wand's placement, and a
  gpui test for Accept → Undo restoring the exact draft.
