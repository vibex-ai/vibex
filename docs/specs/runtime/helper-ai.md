# Utility / Helper AI

The Helper AI is the shared foundation for small, built-in, **use-and-discard**
model calls: rephrasing a composer draft, writing a commit message, and similar
features. It is deliberately not an Agent session. A helper call is one system
prompt, one user message and one text reply — no history, no tools, no process,
no timeline. Tracking issue: vibex-ai/vibex#48 (PR1 is this foundation; the
prompt rephraser and commit-message generation build on it).

## Ownership

| Piece | Owner |
| --- | --- |
| Preferences (`DesktopUiStateV1.helper_ai: HelperAiUiState`) | `crates/desktop-model/src/helper_ai.rs` |
| Wire contracts (`HelperTarget`, `HelperCompletionRequest`, `HelperCompletion`, `helper_*` codes) | `crates/core/src/helper_ai.rs` |
| The one-shot client (`helper_ai::complete`) | `crates/desktop-runtime/src/helper_ai.rs` |
| The backend entry point (`ManagementBackend::helper_complete`) | `crates/vibex-backend` (native implementation only) |
| Settings → Utility / Helper AI page and its Test button | `apps/desktop/src/app.rs` (`render_helper_ai_page`) |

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

## Tests

- `crates/desktop-model/src/helper_ai.rs`, `ui_state.rs`: defaults, clamping,
  legacy state without `helperAi` decodes as Off, round trip.
- `crates/desktop-runtime/src/helper_ai/tests.rs`: request bodies and reply
  parsing per protocol, endpoint preference, error mapping, and loopback mock
  servers for the gateway path (identity header, no Origin, timeout) and a
  keyless direct Provider.
- `crates/model-gateway/tests/gateway.rs`
  (`a_helper_call_is_served_and_attributed_to_the_helper_identity`): a real
  gateway serves the helper's non-streaming call and records it as `helper`.
- `apps/desktop/src/app.rs`: section order, icon assets, localized page source,
  search routing, and the Test request built from preferences.
