# Local Model Gateway and Model-Level Route Groups

This document defines the durable runtime contracts for Vibex's local loopback
model gateway, protocol translation, key pooling and cooldowns, circuit
breakers, failover policy, and model-level route groups (`RouteKind::{ModelGroup, Direct}`).

For the operator-facing routing overview, see
[model-routing.md](../../architecture/model-routing.md).

Related specifications:
- Provider configuration & shared v2 overrides: [provider-config.md](./provider-config.md)
- Route model runtime options & projection: [provider-projection.md](./provider-projection.md)
- Desktop Provider & Route Group workbench UI: [provider-workbench.md](../surfaces/provider-workbench.md)

## Scenario: Local Model Gateway

### 1. Scope / Trigger

- Trigger: changing how Agents reach a Provider at request time, adding a
  Provider preset, adding a routing strategy, or touching the gateway's tables.
- The gateway is one loopback HTTP endpoint (`crates/model-gateway`) that serves
  the four wire APIs an Agent already speaks and forwards each call to whichever
  shared Provider Profile serves the requested model. `DesktopRuntime` owns its
  lifecycle; the Provider Profile and Agent binding contracts keep owning durable
  configuration.

### 2. Signatures

```rust
// crates/core/src/model_gateway.rs
GatewayPolicy {
    enabled, token_limit: Option<GatewayTokenLimit>, translate: GatewayTranslatePolicy,
    account_limits, preferred_keys,
}
gateway_agent_token(agent_id) -> "vibex-<agent-id>"
gateway_agent_from_token(token) -> Option<AgentId>
ModelGatewaySettings { display_name, port, policy, revision, updated_at_ms }
GatewaySnapshot { settings, runtime, upstreams, models }

// crates/model-gateway
ModelGatewayService::{new, start, shutdown, settings, read_snapshot, prepare}
WireProtocol::{path, parse_request, render_response}
plan_route(RouteRequest) -> RoutePlan
classify_failure(status, body) -> GatewayFailureKind
conversation_key(agent_id, headers, body) -> Option<String>

// crates/config-switch
ProviderConfigService::{
    gateway_agents,
    gateway_agent_options,
    gateway_account_states,
    set_gateway_agent(agent_id, enabled, base_url, model_catalog),
    refresh_gateway_profiles(base_url, model_catalog),
    gateway_model_catalog,
}
```

### 3. Contracts

- **One gateway, one port.** The port persists in `model_gateway_settings`. A
  collision probes `+1..+20`, and the port that actually bound is stored. The
  bind is never ephemeral after the first success, because an Agent's base URL
  points at it.
- **A gateway failure never fails startup.** The status becomes `Unavailable`,
  the Config Center says so, and every Agent keeps its direct Provider
  configuration. Silence is the one forbidden outcome.
- **Routing state is request state.** Cooldowns, pool position, conversation
  pins, and token windows never enter `ProcessSpawnConfigSnapshot`,
  `ProviderProfile::launch_revision`, or any other process fingerprint. Replacing
  a Key must not restart an Agent process; a test asserts this.
- **Agent attribution has a stable precedence.** An explicit
  `x-vibex-agent`/`x-agent-id` wins, then a named local `vibex-<agent-id>` token
  from Authorization, `x-api-key`, `x-goog-api-key`, or Gemini's `?key=`, then a
  recognized User-Agent. The Claude Desktop, Claude Science, Cursor, and
  Codex-under-Claude-Code client shapes are resolved before generic
  User-Agent parsing. Only a bounded Agent id reaches the request ledger; an
  unreadable identity remains absent instead of storing a raw credential.
- **Passthrough before translation.** When the upstream publishes an endpoint for
  the client's own protocol, the body is forwarded unchanged and only sniffed for
  usage. Translation runs only when the protocols differ, and a protocol the user
  disabled in `GatewayTranslatePolicy` is refused with
  `model_gateway_translation_disabled` rather than silently used.
- **Passthrough means the client's bytes, not a re-encoding.** `build_member_body`
  clones the inbound body and rewrites only `model` — plus `stream`, which the
  gateway owns. The encoder runs for a translation, and for a member that
  overrides the route's reasoning effort. Re-encoding a passthrough silently
  dropped every vendor field the IR does not model (`store`,
  `previous_response_id`, `prompt_cache_key`, `metadata`, `text.format`), so the
  vendor's own conversation state and prompt cache were lost while the ledger
  still reported a passthrough.
- **A tool result is an input item, never message content.** Responses models
  `function_call_output` as a sibling of the message that carries it.
  `input_item_parts` therefore excludes `ContentPart::ToolResult`, and
  `build_request` pushes the item before the text of the same turn. Nesting it
  made every vendor that flattens `input` into a Chat-shaped message list reject
  the whole turn (`unknown variant function_call_output, expected one of text,
  image_url, file`), so an Agent failed the moment its first tool result entered
  the history and worked before it. A vendor-file reference is a content part
  like any other; returning it as the whole message dropped the text beside it.
- **A Gemini model is in the path, so it has to be carried into the body.**
  `generateContent` names the model in the URL
  (`/v1beta/models/<model>:streamGenerateContent`) and the Google SDKs never
  repeat it in the JSON. `gemini_call` decodes the path segment and fills
  `model` into the body before routing; a body that already names one keeps it.
  Reading only the body resolved the model as `""` and answered
  `No configured Provider serves the model ""` for every Gemini call, while the
  ACP handshake had already succeeded — so the Agent looked connected and every
  prompt failed.
- **A refusal before routing is still a ledger row.** `prepare` can refuse a call
  before any member is consulted (no such group, no model, a bad body). Those
  rows are written with `outcome = rejected` and the gateway's own `errorCode`,
  because an empty ledger at the moment the Agent shows an error reads as "the
  request never happened" — which is what hid the path-model bug for a whole
  session.
- **A translated non-streaming call is read from the upstream as a stream.**
  The gateway asks the upstream for `stream: true`, gathers the SSE frames, and
  renders one JSON body for the client. An upstream that ignores the flag and
  answers a whole body is accepted too, so "only supports streaming" and "only
  supports whole bodies" both work without a capability flag.
- **Anthropic cache breakpoints survive passthrough, not translation.** The IR
  has no breakpoint field; a same-protocol call keeps `cache_control` because
  the body is forwarded byte for byte, while a cross-protocol call drops it.
  This is a documented limitation, not a silent promise that the prompt cache
  survived.
- **The intermediate representation carries what the protocols cannot share.**
  `CanonicalRequest.system` is its own field (Anthropic and Gemini keep it
  outside the message list). `ContentPart::Opaque` carries vendor-authored
  reasoning back to the protocol that produced it, byte for byte.
  `ImageSource::VendorFileId` is modelled so a same-protocol passthrough can
  carry it, and refused with `unsupported_image_reference` by any translation.
- **Tool calls survive a cross-protocol stream.** `CanonicalEvent::{ToolCallStart,
  ToolCallArgumentsDelta, ToolCallEnd}` are the only shapes the encoders see, so
  Chat's index-keyed fragments, Anthropic's `content_block` state machine,
  Responses' `output_item` events, and Gemini's whole-object `functionCall` all
  normalize into one accumulator and re-split on the way out.
- **Gemini reports `finishReason: STOP` even when it called a tool.** The decoder
  therefore records that a call was seen and reports `StopReason::ToolUse`.
- **A failure before the first byte may fail over; a failure after it may not.**
  An `auth` failure marks that Key `Invalid` with no expiry, because the
  credential is wrong until it is replaced, but the *request* still tries the
  next Key: a rejected Key in a pool must not fail a request another Key can
  serve. Every other kind gets a cooldown duration. A stream that ends without
  its protocol's terminal event is reported as an in-stream error rather than a
  clean `Stop`.
- **Cooling is per Key, not per Provider.** `model_provider_account_state` holds
  one row per `(profile, credential_id)`; a Key's `GatewayKeyState` is what the
  UI renders, and only `Ready` is selectable.
- **Conversation pinning preserves the vendor's prompt cache.** The key comes from
  `prompt_cache_key`, then an explicit session header, then a hash of the system
  prompt, tool set, and first user message, scoped by Agent. Pins expire after
  `GatewayConversationPin::TTL_MS` and are pruned.
- **The gateway's Providers are the groups' members.** It stores no list of its
  own; `read_snapshot` collects them from the enabled route groups. Pointing an
  Agent at the gateway creates one hidden Profile
  (`vibex.internal.profileRole = model_gateway`) per bound Agent, whose address
  follows the listener and whose model list is exactly that Agent's bound
  groups. That hidden Profile never appears in an Agent's provider list, and its
  protocol is taken from the Agent's own descriptor so the existing interface
  validation still passes.
- **Every published model id is a group id.** `/v1/models` and the Config Center
  list `group/<id>/<model>`. A bare `alias/model` id is not a gateway model:
  there is no upstream list left to derive an alias from, and resolving one
  would reintroduce it.
- **Usage is tokens only.** No `cost`, `price`, `currency`, `amount`, or `budget`
  field exists on any gateway contract, and `ModelGatewayRequestLog` carries no
  prompt, reply, image bytes, or Key material. It is pruned to a rolling seven
  days.
- **The global Providers page reads and writes the shared list.**
  `ManagementSnapshotPayload` carries `model_provider_profiles` and
  `agent_model_provider_bindings` beside the legacy `profiles`. The global page
  groups by Profile identity, so one Provider appears once however many Agents
  bind it, and the "used by" line is the bindings aggregated by
  `model_provider_profile_id`. Its detail pane edits the v2 record directly:
  the display name and status go through `update_model_provider_profile`, and a
  Key is added, replaced, or removed through the v2 credential endpoints. The
  Agent-scoped list stays during the compatibility window; it is what the
  Agent-scoped editor and its drag ordering still read.
- **Deleting a shared Provider retires every launch row reached through its
  bindings.** A shared Provider may have no legacy id of its own, so each
  binding's `legacy_provider_profile_id` is the durable link to the Agent launch
  row that must be soft-deleted in the same transaction. Compatibility backfill
  treats a deleted binding's legacy id as a tombstone: if the launch row is still
  live, backfill retires it instead of inserting a replacement binding and
  colliding with the unique legacy identity. This keeps old databases recoverable
  and prevents a deleted Provider from being recreated on the next open.
- **Neither list is derived from the other.** Route-group members reference the
  shared v2 Provider identity (`ModelProviderProfileId`), and a client never
  computes one id from the other; the authority resolves the pair once.
- **The cross-Agent binding read is its own entry point.** The "used by" line
  needs the inverse of both indexed lookups, so
  `list_all_agent_model_provider_bindings()` exists beside
  `list_agent_model_provider_bindings()`. The filtered one still refuses a
  request that names neither an Agent nor a Provider: a caller that forgets a
  filter gets `agent_model_provider_binding_filter_missing` rather than a
  silent table scan. The bundle reads the whole table once and groups it in
  memory, so per-Agent details cost no extra query and cannot drift from the
  aggregate the page draws. An unfiltered call to the filtered method used to
  fail the entire `ManagementSnapshotPayload`, which surfaced as a gateway
  stuck on `Starting` and an empty Providers list.
- **An unreported gateway is not a starting one.** A bundle assembled without a
  gateway (an older authority, or a read that did not run) is reported as
  `Unavailable` with a notice, never left at `GatewaySnapshot::default()`. The
  default's `Starting` claims a boot is under way, so defaulting to it hides a
  failed read behind a state that looks like it will resolve itself.
- **The gateway is the pinned row of the Providers page.** It is not a
  top-level section: `ManagementSection::ALL` omits it, the navigation has no
  Gateway item, and a stored `gateway` cursor resolves to `Providers`. The
  Providers list draws the gateway first, with a `●` marker (direct Providers
  use `○`), its automatic-routing state, the aggregate Key summary, and the
  Agents bound to its route groups. An empty route-group set is shown in warning
  colour rather than as `0 keys`, because it is the reason the row cannot route.
  Selecting that row renders the gateway's detail in the same right pane as any
  other Provider; the old separate sidebar is gone.
- **The token ceiling is set where its window is.** The gateway detail edits the
  count and the window (day/week/month) as one pair, because a count without a
  window is not a ceiling. An empty field is refused, not read as zero; removing
  the ceiling has its own control. The copy states that the count is local
  tokens the gateway observed, not the vendor's own quota or balance.
- **A Key is switched off where it is listed.** `enabled` is durable account
  state, not policy: turning a Key off takes it out of rotation without touching
  its Provider or its secret, and works even before the Key ever failed. Turning
  it back on clears any failure cooldown, because an authentication failure never
  expires on its own and the user has just asked for the Key to be tried again.
- **A preferred Key leads every strategy.** The preference lives in
  `GatewayPolicy.preferred_keys`, one credential per Provider. Marking a Key
  edits policy, so it is carried by the settings write and appears in the
  snapshot; the router puts it first, then applies rotation or usage to the rest
  of the pool. Clearing it returns the Provider to its configured Key order.
- **An Agent's mode is stated before its Providers.** The provider card opens
  with one line: gateway (named), gateway unavailable and falling back to
  direct, direct (named Provider), or direct because the Agent manages its own
  provider. A configurable Agent the snapshot has not reported yet shows no
  line rather than guessing. Changing the mode rewrites process configuration,
  so the switch asks first and names the restart and the interrupted
  conversation; the row says `Switching…` until the authority answers. Turning
  the gateway on needs no confirmation, because it restores service.
- **The gateway's display name is edited in its own header.** The pencil opens
  the current name in place; the write trims it, rejects an empty or over-long
  name (counted in characters, so a CJK name is measured like the authority
  measures it), and goes through the same settings command as routing. The
  detail pane keeps the name as its heading, so a rename is visible where it was
  made.
- **Translation directions are user policy.** The gateway detail lists the four
  protocol directions with switches. The settings write replaces the policy, so
  every unrelated edit carries it forward; turning a direction off makes a
  request that needs it a `400 model_gateway_translation_disabled` rather than
  a mangled request.
- **Cooling is visible in the Providers list, and expires without a reload.**
  The global list borrows the gateway Key summary for upstreams (total, cooling,
  invalid, soonest recovery). A wake-up is armed for the soonest future cooldown
  (at most a minute apart, so the countdown ticks) and re-reads only the gateway
  snapshot, so the countdown disappears when the Key comes back instead of
  waiting for a page change.
- **Replacing a secret keeps the Key.** The inline replacement writes the same
  credential id, name, limits, and position. The write clears the failure
  cooldown because an authentication failure never expires on its own; removing
  and re-adding is not equivalent, and clearing the value does not revive it.
- **Destructive gateway actions are confirmed.** Removing the last Key, clearing
  the token ceiling, and turning automatic routing off ask first. Removing a
  non-last Key, switching one Key off, and turning automatic routing on do not:
  they are reversible or restore service.
- **The TUI's Provider columns are the gateway's vocabulary.** Groups, Keys,
  State, and Models: a direct Provider shows one group, its single secret as 0 or
  1 Keys, ready/off, and its model count; the gateway shows the enabled route
  groups it serves, the aggregate Key summary, and the models those groups
  publish. No column names an Agent, because the gateway has no Agent list. The
  old Agent/Kind/Model/Credential facts remain in the row detail.
- **A Key row wraps rather than truncating its own name.** The switch, state,
  preference, replacement, and removal controls are one wrapping cluster, so a
  narrow window pushes them to a second line instead of cutting the Key label.
- **The TUI preset picker names a plan's price.** When a plan preset publishes
  vendor copy such as `$9.99/mo`, that is the picker's second column; the
  address and the no-key hint fill it only for presets without one.
- **Concurrency and rate limits are per Key.** A lane bounds in-flight requests
  and a rolling minute bounds request starts. A request that cannot start within
  its own queue deadline is refused with `429` instead of waiting forever, and a
  permit is released on drop so a cancelled request cannot leak capacity. These
  guards bound what Vibex sends; they claim nothing about what the vendor
  counted.
- **A catalogue value is data, not inference.** `crates/model-catalog` reads a
  maintained table of model metadata. The Provider rule against inferring a
  capability from a model id, endpoint, or vendor is untouched: the catalogue is
  a second *source of data*, the same kind of statement a user makes by typing a
  value. Three constraints follow:
  - A value is only ever a **suggestion**. Nothing is applied until the user
    adopts that field, and the adoption is recorded per field in
    `ProviderModelCapabilities::sources`; an absent entry means `Declared`, so
    older records stay authoritative without a migration.
  - A hand-typed value always wins and loses its catalogue mark.
  - Every failure is silent. A catalogue that cannot be fetched, parsed, stored,
    or read yields no suggestion and changes nothing else; a stale document still
    suggests, but its matches are marked approximate.
  - `reasoning_efforts` is never adopted automatically. The catalogue publishes
    `reasoning_options` effort values, and the editor may show the values the
    Agent vocabulary names as an explicit Apply row under Thinking levels; the
    declaration still comes from the user's click, never from `adopt_all` or
    auto-fill. Values outside the vocabulary are dropped.
  - No money field exists anywhere in the catalogue, its cache, or its DTOs.
- **A route group steps aside, not the gateway.** Three consecutive requests
  that produce no upstream answer put *that group* into a stepped-aside state:
  the listener stays bound, everything the group would have served but one
  request at a time is refused with a `503` that says the group stepped aside,
  and one success clears both the count and the group. The service-wide
  `Degraded` status is derived from those per-group breakers (`degraded_routes`)
  and never latched independently; `Running` means none is set. The scope is the
  group because that is what a failure belongs to — three Agents bound to the
  same group share its breakers, and a group whose upstream is healthy keeps
  serving while its neighbour steps aside.
  `Degraded` is deliberately distinct from `Unavailable`: the port is alive
  either way, `base_url()` and `is_routable()` stay true while degraded (the
  remaining groups still serve), and only `Unavailable` means "restart or wait".
  A failure older than the memory window starts the count over, and the
  stepped-aside refusal itself never counts, or the state could never clear.
- **An undeclared protocol is a guess, and a guess is corrected once.** An
  endpoint that carries no `wireProtocolId` is an address whose API is unknown,
  not an endpoint that speaks all four. `GatewayUpstream::endpoint_for` matches
  only an endpoint that *names* the protocol; `untyped_endpoint` is the single
  fallback, and `choose_target` uses it by sending a passthrough first — the
  cheapest try, and the one that keeps the vendor's prompt cache — with every
  other protocol the translation policy allows queued behind it.
  `model_gateway_endpoint_protocol` remembers the protocol that answered, keyed
  by `(profile, endpoint_id)`, so the walk happens at most once per endpoint.
  Treating "no declaration" as "speaks every protocol" is what sent a Responses
  body to a Chat Completions endpoint unmodified.
- **A wrong protocol blames nothing.** A `404`/`415`/`422`, or a `400` whose body
  names a shape problem, is classified as `GatewayError::ProtocolMismatch` and
  answered as `502 model_gateway_protocol_mismatch`. It does *not* cool the Key
  (`mark_failure` is skipped), does not count toward a group's breaker
  (`GatewayError::blames_upstream()` is false for it), and does not latch a
  degraded state. The Key worked; only the body was addressed to the wrong API.
  Cooling the Key on that reply is how three wrong guesses closed the whole
  gateway: every retry then hit `429 model_gateway_keys_cooling`, which counted
  as another failure.
- **Only a guess may be called a wrong protocol.** The same shape refusal on a
  *settled* protocol — declared by the endpoint, remembered, or simply the one
  the client spoke through a passthrough — is `GatewayError::TranslationFailed`
  (`502 model_gateway_translation_failed`). The protocol was never in question and
  no Provider setting can fix the body, so telling the reader to change it is a
  false lead; and because nothing is rewritten in
  `model_gateway_endpoint_protocol` on that path, one encoder bug cannot be
  remembered as a wrong verdict for every later request. Both failures are
  `blames_upstream() == false` and neither cools a Key.
- **A failed request is still a ledger row.** `open_attempt` records the failure
  before returning it, with the gateway's own error code in the route trace
  (`GatewayRouteTrace::error_code`) and in the client's `GatewayRouteSummary`.
  Previously only requests that reached `forward`/`gather` were recorded, so a
  gateway-side refusal left the ledger reading "all ok" while every turn failed —
  the one state an investigation cannot start from.
- **The gateway's own switch reaches the listener and the bindings.** Turning it
  off stops the listener and removes every hidden gateway Profile, so each bound
  Agent really falls back to its direct Provider instead of pointing at a dead
  port. The *bindings* survive, which is what a later start re-reads to recreate
  the Profiles without asking again. A start failure publishes `Unavailable`
  rather than leaving the surface at `Starting`, and a failed start removes the
  Profiles for the same reason. `gateway_active_agents()` is the projection;
  the bindings are the only durable choice.
- **It starts with nothing.** A fresh installation has the gateway on and no
  route group; the listener binds, `/v1/models` is empty, and the surface says
  "no route groups" rather than "not running". A missing route is not a failure,
  and reporting it as one is what made the gateway look like a feature of an
  upstream list it no longer has.
- **A Key is added and removed on the shared Provider.** The reference is
  written first with a placeholder and the value goes through the same secret
  store as every other credential, so plaintext never enters the profile row.
  Removing a Key deletes its stored Secret. Either operation advances the profile
  revision, which is what restales the bindings that project it.
- **The gateway accepts loopback callers only, and no browser.** The `Host`
  header must name `127.0.0.1`, `localhost`, or `::1`, and any `Origin` header is
  refused; the second check is what defeats a hostile page reaching the loopback
  port (including DNS rebinding).
- **Presets ship with the binary.** A preset supplies addresses per wire
  protocol, a starting model list, and the caveats its data cannot express.
  Creating from a preset writes the protocol into `providerOptions["wireApi"]`
  explicitly: the editor's last-resort fallback is "the first protocol that has a
  URL", which otherwise relabels an Anthropic Provider as Chat Completions on
  reopen. The v2 record a preset creates carries the same declaration on its
  API endpoint (`wireProtocolId`) and on each Model's `wireApi` metadata, so a
  saved record is never protocol-less. When the form is scoped to an Agent, the
  starting protocol is the preset's first one that Agent's projection declares —
  an OpenCode Go preset opened for Claude starts on Messages, not the Chat
  address it lists first. A shared record that publishes several protocols binds
  through the one the target Agent speaks, and a record with none of them is
  refused at bind time rather than stored as a binding the projection rejects.
- **A plan preset states what its vendor's list cannot.** A plan that resells
  models carries its own `models`, an `only` prefix that keeps a metered model
  from being mistaken for a covered one, and a caveat. A fetch that returns none
  of the plan's ids falls back to that list instead of reporting an empty
  account, and a fetch that cannot be read at all keeps the plan's models in the
  picker. `caveats` is editor copy; no runtime branch keys off it. A plan whose
  free models its vendor refuses to other clients is not listed at all — an
  editor that offered them would send the user into a `403`.
- **A preset is a starting point, never a mode.** A region choice rewrites only
  the address fields, and it resolves against the preset as shipped, so a second
  choice replaces the first one's addresses. The editor marks a field that still
  holds its preset value by re-reading the draft: nothing records "came from a
  preset", so an edit removes the mark by itself and restoring the value brings
  it back.
- **The routing order is the group's member order.** Moving a member swaps it
  with its neighbour and changes nothing else; an edge row offers no move past
  the end rather than wrapping. The order lives on `ModelRoute.members`, which
  is the order the group's strategy tries them in; the gateway has no list of
  its own to order.
- **Clearing the ledger is confirmed and bounded by its copy.** The request is
  confirmed before it runs, and the wording names both the seven-day window and
  what the records never contained (prompt, reply, key, image content), so it
  cannot be read as clearing usage history.
- **The ledger explains the route, not only the outcome.** A row carries a
  versioned trace (`gatewayRouteTrace` payload v1) naming the Keys the router set
  aside because they were cooling or over their ceiling, and the Keys it tried
  before one answered, each with its failure kind. It holds ids and kinds only, so
  it still carries no prompt, reply, or Key material. A payload the reader cannot
  interpret — an older or newer version, or a corrupt blob — reads as *no trace*
  rather than failing the list: the ledger is a diagnostic, and one unreadable
  annotation must not hide every other request.
- **A failover is an attempt that failed, not a pool that had more than one Key.**
  The outcome follows the recorded attempts. A request served on the first try
  from a Provider holding five Keys is `ok`; labelling it `failover` made the
  column useless exactly where it mattered.
- **The route map and the request records are one tab.** The gateway page's
  Routing tab (`provider_workspace/routes.rs`) draws the route map
  (`route_stage.rs`: Agents → gateway → the route group's members, each member
  with its Key chips), the story of one request under it, and the request
  records below. Picking a record pins the map to that request and replays its
  walk; picking it again replays it; Back to live unpins. Traffic keeps only the
  aggregates. Splitting the map and the records across two tabs left a record
  with no way to show its route.
- **The map plays what the gateway announced, never a guess.** Every
  `GatewayEvent` is folded into a per-request trail (`note_gateway_trail`): one
  step per member the gateway announced, timed by when the window heard it, plus
  the first token and the end. A request already running when the page opens is
  drawn from the live table. Member failover is therefore visible while it
  happens; which Key refused and why arrives with the ledger row, and
  `ledger_walk` rebuilds the order from it: a member's refusing Keys precede the
  member in `failedAttempts`, a member none of whose Keys refused was passed
  over, and the Keys left over belong to the member that answered. A `rejected`
  row walked nowhere — the map shows the gateway turning it back.
- **Every wire on the map is green.** An Agent's dot and the wires it lights
  take one of the theme's green chart steps (`agent_hue`, hash of the agent id
  so an Agent keeps its shade); the palette is the three middle steps, which
  read on both appearances. The map is traffic, not a category chart: a
  purple, blue or magenta wire read as a different kind of event, and the one
  chromatic accent the page spends there should say "a request moved". The
  danger colour stays free to mean a refusal, and the status dot keeps the
  ladder's own `success`.
- **The records fill the card and their boundaries drag.** The Routing tab's
  table (`routes_delegate.rs`) lays its four lanes out against the width the
  card measured: a fixed clock column and three text lanes sharing the rest,
  floored so a narrow window scrolls sideways rather than cutting the headings.
  Without the share-out every lane sat at 100px and the records hugged the left
  edge of a table twice their width. Column resize is on, and a width the
  reader drags replaces the share-out until the table itself changes width —
  the `ColumnWidthsChanged` subscription records the layout and the next render
  hands it to the delegate, since the table emits from inside its own update.
- **The map owns its wheel.** The route map is wider than the page it sits on,
  so it has its own horizontal scroller (`RouteStage::map_scroll`) and stops
  the wheel with `on_scroll_wheel(... stop_propagation())`. A plain mouse wheel
  has only a vertical axis; the horizontal scroller turns those lines into
  sideways travel, and once the map is at its edge the same unclamped event
  would otherwise reach the page's vertical scroller and move the whole Routing
  tab. The listener is what keeps the wheel inside the map at the edge too, so
  only the map ever moves. The scrollbar is a sibling of the scroller rather
  than a child: attached to the moving content it would slide with it.
- **The map asks for frames only while something travels.** A dot in flight,
  a shaking member or a fresh refusal tag asks for animation frames; a request
  that is only waiting redraws on a ~15 fps timer for its pulse and flowing
  wire; with reduced motion, or the pause-when-inactive setting on an inactive
  window, nothing moves and the map shows where each request stands. Every
  animation frame re-renders the views above the map as well, so the map owns
  no work beyond its own frame.
- **A picked request's replay carries its own clock.** The map paces a walk
  itself, so nothing else invalidates it while the replay plays out: a frame
  that starts a replay and asks for no next one leaves the dot frozen at its
  Agent until the reader clicks something. `RouteStage::pulse_soon` therefore
  schedules the slow tick whenever the drawn frame still has work left —
  `StageLooks::ambient`: a dot waiting out its hold, a flowing wire, a replay
  whose first leg has not begun, or a request still in flight. A travelling
  dot still takes `request_animation_frame`; once the dot is home (`landed`)
  the ticking stops rather than spinning.
- **A created Provider is verified by one real minimal request, and the check
  cannot undo it.** The save writes the row first and probes it afterwards, so a
  blocked probe — a proxy, a rate limit, a vendor that refuses this client — is
  reported as a failed check rather than rolled back into a Provider that does not
  exist. Updates are not re-verified; that Provider already has an answer.
- **Creating a Provider starts by choosing a preset.** The picker groups vendors,
  local services, and third-party plans, and its filter matches the id, the
  display name, and the address, because those are the three things a user
  remembers about a vendor. Plan rows carry the vendor's own price copy; plan
  limits are marked in the list and stated in full only once the preset is
  chosen. "Custom provider" sits at the foot of the list and resets the draft the
  way a fresh dialog does, so a preset that was looked at and left behind cannot
  leave its addresses in a form the user asked to start empty.
- **A saved Provider is also a library template, and the template is a
  projection, not a record.** A fourth heading ("User-defined", below Local,
  with its own mark) lists one template per saved Provider that has an API
  address. It is rebuilt from the shared records on every read — `id` prefixed
  `user:` so it can never shadow a shipped preset, `sourceProviderId` naming the
  record it came from — so an edited or deleted Provider changes the library
  with no migration. The template carries the record's addresses per wire
  protocol, its enabled model ids, its literal and dynamic headers, and its
  advisory name, icon, website and catalogue id. It never carries a credential:
  a Secret-valued header is dropped, and creating from the template still shows
  the Key field because the new Provider is a new account. The name, not the
  template id, remains the vendor hint of a record created from a shipped
  preset; a record created from a template writes no vendor hint, because a
  prefixed id names no vendor. Removing a template is a dismissal remembered
  beside the favorites in the app data directory, keyed by the saved record's
  id: the Provider and its Key survive, which is what the confirmation says,
  and a shipped preset offers no delete control at all.
- **A Provider created from a template is not itself a template.** Both
  creation paths (the global create page and the Agent dialog) write
  `metadata.presetSourceProviderId` from the applied template's
  `sourceProviderId`, and `user_provider_presets` skips any record carrying it.
  Without the marker every copy would seed the next one: duplicate a Provider
  once, and the library grows a chain of near-identical rows nobody authored by
  hand. The record stays a first-class Provider everywhere else — Agents bind
  it, the sidebar lists it, its Key works; only the library that produced it
  ignores it. Clearing the field is what adopts a record as a template again, so
  the exclusion is a property of the record rather than a hidden list, and it
  survives edits because the provider editor copies the marker through
  untouched fields rather than rebuilding the metadata wholesale.
- **The TUI's Providers table mirrors the gateway's hierarchy.** The gateway
  row is followed by one row per group member Provider (`├`) and one per Key
  (`│ ├`), so the reader can see which account is cooling without opening the
  desktop. A Key row offers `Toggle` and `Prefer`; the gateway row offers
  `Token limit` and `Recent requests` only, because the member strategy and the
  conversation pin belong to each route group. The token
  ceiling is a prompt because a character grid has no room for a combined
  number-and-window control; an empty answer removes the ceiling. The request
  ledger is a read-only text view with the model, group, tokens, and skipped
  Keys. Key creation, replacement, and removal stay on the desktop, which owns
  the masked input and the confirmation dialogs.
- **A conversation's pin and the group's failover setting are two halves of
  one decision.** The pin names the member a conversation is already on, and it
  is hoisted to the front of the attempt order before any strategy runs: the
  strategy still orders the rest, so a conversation that has to leave its pinned
  member inherits the group's preferred fallback order instead of an arbitrary
  one. Pinning only inside the chosen member's Keys made the pin record
  meaningless under round-robin, because the strategy re-picked the member every
  turn and the pin re-ordered Keys inside whichever member it happened to
  choose. The other half is `failover`, a per-route column beside `pin`:
  `auto` leaves the failed member silently and reports the switch afterwards,
  while `ask` puts the question to the session first. Asking is bounded by
  `GatewayFailoverPrompt::ANSWER_WINDOW_MS` — five seconds — because the
  gateway is a synchronous HTTP proxy and the Agent turn is blocked on the
  response: an unbounded question would hang the turn. Silence accepts the
  switch, so the prompt is a countdown rather than a blocking dialog, and the
  client draws it the way the auto-continue box is drawn. A failure that does
  not blame the upstream — a protocol-shape refusal, an unusable Key — moves the
  conversation without asking, because leaving a member over the gateway's own
  mistake would punish the wrong party. The prompt's one-click "always switch"
  writes `failover = auto` to the route itself, so a choice made under pressure
  survives the next restart. When no session can be found to ask, the gateway
  behaves as `auto` and the switch is recorded rather than the request failing.
- **The composer's model menu leads with the model the user already chose.** The
  remembered selections — most-recent-last, already capped — break ties inside a
  group after stars; a search term outranks both, so recency never displaces a
  better match. An empty search echoes the term back and names the two things
  that produce a match, because from inside a filtered panel a missing Provider
  and a typo look identical.

### 4. Validation & Error Matrix

- No upstream serves the model -> `404 model_not_found` with up to three closest
  configured ids.
- Every Key for a served model is cooling or over its ceiling -> `429
  model_gateway_keys_cooling`, and no upstream call is made.
- A local token ceiling is crossed -> `429 model_gateway_token_ceiling_reached`;
  requests resume when the window rolls over.
- A translation the policy disabled is required -> `400
  model_gateway_translation_disabled`.
- A request carries a `file_id` image and the target is not Responses ->
  `400 unsupported_image_reference`; the image is never silently dropped.
- The gateway is enabled for an Agent that manages its own provider ->
  `model_gateway_agent_unsupported`.
- The gateway is enabled with no running listener -> `model_gateway_unavailable`.
- Gateway settings skip or repeat a revision -> `model_gateway_settings_revision_invalid`
  / `model_gateway_settings_revision_conflict`.
- A non-loopback `Host` or any `Origin` -> refused before routing.
- A Key's queue is full, or the wait would exceed its deadline -> `429` before an
  upstream call.
- A Key's `max_concurrency` or `max_rpm` is zero -> `model_gateway_concurrency_invalid`
  / `model_gateway_rpm_invalid` when the settings are validated.
- An account update changes neither `enabled` nor `preferred` ->
  `model_gateway_account_update_empty`.
- An account update names a Provider that is not an upstream ->
  `model_gateway_account_upstream_unknown`; names a Provider that does not exist
  -> `model_gateway_account_provider_unknown`; names a Key the Provider does not
  have -> `model_gateway_account_key_unknown`. None of them writes anything.

### 5. Good / Base / Bad Cases

- Good: one route group with two member Providers serves `group/<id>/<model>`;
  the first Key of the answering Provider returns 429 and the request lands on
  its second Key, which is recorded as `failover`.
- Good: an Anthropic-speaking upstream answers a Chat-speaking Agent; frames are
  re-encoded as `chat.completion.chunk` and the ledger records both protocols.
- Good: a conversation pinned to one Key stays there across turns even under
  round-robin routing; when that Provider fails under `ask`, the session is
  asked for five seconds and either answer settles the switch.
- Good: a route set to `auto` switches a failing Provider silently, and the
  conversation shows one line naming the model and both Providers.
- Base: a Key's authentication is rejected; it becomes `Invalid`, never
  `Cooling`, and the next Key answers.
- Bad: resolve the model id, pick a Key, or emit a marker that changes an Agent
  process fingerprint.
- Bad: write a translation or preset behaviour that branches on a vendor's model
  id to guess its capabilities.

### 6. Tests Required

- `cargo test -p vibex-model-gateway` covers the IR, all four decoders and
  encoders, SSE frame boundaries, tool-call accumulation, failure classification,
  route planning, the pin's hoist ahead of the strategy order, an answer
  reaching the waiting request, and the loopback perimeter.
- `cargo test -p vibex-db route_policy_round_trips` covers `failover` surviving
  storage beside `pin` and the token ceiling.
- `cargo test -p vibex-db model_gateway` covers a Key switched off before it
  ever failed and re-enabling clearing an authentication failure.
- `cargo test -p vibex-model-gateway` covers a preferred Key leading the
  ordered, round-robin, and least-used strategies.
- `cargo test -p vibex-desktop gateway` covers the token-ceiling editor's parsing
  and the Key row's switch/preference wiring.
- The same desktop suite covers the Agent mode line and its restart
  confirmation, the four translation switches, the cooldown wake-up target, the
  Provider-list Key summary, the in-place Key replacement, and the destructive
  confirmations.
- `cargo test -p vibex-tui --test config_center` covers the Groups/Keys/
  State/Models Provider headings and the gateway row's ready/off wording.
- `cargo test -p vibex-model-gateway --test gateway` drives a real listener
  against a mock upstream: passthrough, translation, gathering, cooling, auth
  invalidation, the token ceiling, pinning, an unknown model, `file_id` refusal,
  and the Origin check.
- `cargo test -p vibex-config-switch gateway` asserts one hidden Profile per
  Agent, that it stays out of the visible list, that the address follows the
  listener, and that a no-op refresh does not churn the binding.
- `cargo test -p vibex-db model_gateway` asserts migration 64 and 65
  idempotency, revision compare-and-swap, window bucketing, pin expiry, ledger
  retention, that the route trace round-trips, that an unreadable trace reads as
  absent instead of failing the list, and that no prompt or Key text reaches the
  ledger.
- `cargo test -p vibex-model-gateway --test gateway` asserts the route trace
  against a real upstream: a cooling Key is counted, a refused Key is named with
  its failure kind on the row that records the Key that answered instead, and a
  first-try success on a multi-Key Provider is not labelled a failover.
- `cargo test -p vibex-core model_gateway` asserts a request summary names the
  Provider and each Key in its route, drops a trace that says nothing, and keeps
  the id of a Key that has since been removed.
- `cargo test -p vibex-model-gateway --test gateway` asserts that three
  unreachable requests step a group aside, that a stepped-aside group refuses
  with `503` instead of retrying, and that the state is reported with a reason.
- `cargo test -p vibex-model-gateway --test gateway` also asserts the protocol
  contracts end to end: an undeclared endpoint is tried once and the winning
  protocol is remembered (the second request skips the guess), and a mismatch
  with no allowed fallback answers `502 model_gateway_protocol_mismatch` while
  leaving the Key un-cooled and `degraded_routes` at zero.
- `cargo test -p vibex-model-gateway --lib` asserts the breaker's transitions
  directly: three failures degrade one group while its neighbour keeps serving,
  one success recovers, and an old failure does not accumulate. It also asserts
  `choose_target`'s precedence — a declared endpoint outranks passthrough, an
  untyped one is guessed once with an ordered fallback list, and a remembered
  verdict replaces the guess.
- `cargo test -p vibex-config-switch credential_tests` asserts that a Key can be
  added and removed, that the profile row never carries the value, that an empty
  Key is refused, and that each add advances the revision.
- `cargo test -p vibex-model-catalog` asserts exact and approximate matching, that
  adoption records provenance per field, that a hand-typed value is not
  overwritten, that `reasoning_options` produce only an explicit level
  suggestion and are never adopted by `adopt_all`, that a corrupt or
  older-schema cache reads as missing, and that no cached field carries money.
- `cargo test -p vibex-desktop gateway_surface_tests` asserts every gateway state
  is named in words, that a gateway without a ready Key is not routable, that a
  shared Provider appears once with every binding Agent named, that a deleted
  binding drops out of that list, that a cooldown names its remaining time, that
  reordering route members swaps only one neighbour, that every caveat the preset
  table declares has copy, that every failure kind has human copy in every
  locale, that the ledger row opens its route and that the route line names the
  Key that answered and the one it stepped over, that the preset picker groups
  and filters its library, and that the preset, verification, and ledger paths
  stay wired to their surfaces.
- `cargo test -p vibex-desktop --lib a_remembered_model_floats_to_the_top_of_its_group`
  asserts the composer's model menu leads with a remembered model and that a
  search term still outranks recency.
- `cargo test -p vibex-core provider_presets` asserts every preset is addressable
  by its own id and that a plan preset's model list survives a vendor answer that
  omits it.
- `cargo test -p vibex-model-gateway limit` asserts the lane serializes, queues
  within its bound, refuses when full or waited out, and that a minute allows
  exactly its limit.
- `cargo test -p vibex-model-gateway --test gateway` measures upstream overlap
  directly: a limit of one yields a peak of one, and a companion case without a
  limit shows the same load overlapping.
- `cargo test -p vibex-config-switch` asserts that rotating an upstream Key
  leaves the gateway-bound Agent's launch revision unchanged, while moving the
  gateway's address moves it.
- `cargo test -p vibex-tui --test config_center` asserts a preset-created
  Provider keeps the preset's protocol and per-protocol addresses, that the
  gateway's switch answers the press and files the write, that a gateway nobody
  has read cannot be switched, and that the effect reaches
  `set_model_gateway_enabled` and draws the snapshot it returns.
- `cargo test -p vibex-tui --test config_center` asserts the gateway leads the
  Providers table with its Key and Agent summary, and that a missing gateway
  leaves the direct Providers readable.

### 7. Wrong vs Correct

#### Wrong

```rust
// Pick a credential once and cache it on the Profile, so every request reuses it.
profile.selected_credential = Some(pick_first_ready_key(&pool));
save_profile(&profile)?;
```

This moves a request-time decision into durable configuration, invalidates the
Agent's launch revision, and restarts the process on every Key change.

#### Correct

```rust
let plan = plan_route(RouteRequest { candidates, strategy, rotation, pinned })?;
let (attempt, key) = service.open_attempt(&prepared).await?;
// The Key lives for this attempt only; the ledger records its id, never its value.
service.record(&prepared, &RequestOutcome { credential: Some(key.id), .. });
```

## Scenario: The Gateway Has No Configuration Of Its Own

### 1. Scope / Trigger

- Trigger: the Config Center switches the local model gateway on or off.
- Trigger: a running listener's address moves.
- Trigger: an Agent is bound to, or unbound from, a route group.

### 2. Signatures

```text
ProviderConfigService::gateway_agents()            -> Set<AgentId>   (intent)
ProviderConfigService::gateway_active_agents()     -> Set<AgentId>   (projection)
ProviderConfigService::attach_gateway_to_agents(&url, &catalog) -> Vec<AgentId>
ProviderConfigService::detach_gateway_from_agents() -> Vec<AgentId>
ProviderConfigService::refresh_gateway_profiles(&url, &catalog) -> Vec<AgentId>
ProviderConfigService::gateway_route_members()     -> Vec<ModelProviderProfileId>
ModelGatewayService::start()                       -> ModelGatewayRuntimeState
```

### 3. Contracts

- **The gateway is a transport and a scheduler, not a Provider collection.** It
  holds no upstream list (`ModelGatewaySettings` has no `upstreams`), and it has
  no per-Agent switch (`model_gateway_agents` is dropped). Its only inputs are
  the enabled route groups: the Providers they name are the Providers it may
  call, read fresh on every snapshot.
- **It runs whether or not a route exists.** `start` binds whenever the policy is
  enabled and the port is available. An empty group set is a valid state, not a
  configuration error: `/v1/models` answers an empty list and a request for a
  model the listener does not serve is a `404 model_not_found`. The runtime
  state's count is `route_count`, because "how many upstreams" no longer means
  anything.
- **`GatewayPolicy` carries no routing strategy and no pin.** Both belong to the
  composition, so they live on `ModelRoute` and the group decides them. What
  remains gateway-wide is what describes the listener and the accounts: the
  switch, the token ceiling, the Key limits, preferred Keys, and the translation
  switches.
- **A binding is the only way onto the gateway.** `attach_gateway_to_agents`
  walks the live bindings, and each Agent's hidden Profile receives only the
  model ids of the groups it is bound to. An Agent that loses its last enabled
  binding loses its Profile, so it falls back to its own direct Provider.
- **One Agent may bind several groups.** The hidden Profile's catalogue is the
  union of those groups' model ids; exactly one binding is the Agent's default,
  which is what a new session starts on.
- **Switching the gateway off makes the groups unusable, and nothing else.** It
  stops the listener and removes every hidden Profile. Direct Providers are
  untouched because they never reached the gateway. The bindings survive, so a
  later start re-creates the Profiles for the same Agents and groups without
  asking again.
- **A failure is reported, never silent.** A failed bind publishes
  `Unavailable` and removes the Profiles; repeated upstream failures raise
  `degraded_routes` and publish `Degraded` (the listener stays bound, and each
  stepped-aside group lets one request at a time through). Neither state is
  `Disabled`, because neither means the user turned it off.
- **There is no plain gateway or provider-group route.** `RouteKind` has only
  two shapes: `ModelGroup` (served by the gateway) and `Direct` (never is). The
  retired `Gateway` (`route/<id>`) and `ProviderGroup` shapes are gone from the
  active enum (`RouteKind::from_id` maps pre-retirement `"provider_group"` DB
  rows to `ModelGroup` during migration); every gateway model id is
  `group/<id>/<agent_model_id>`.
- `set_model_gateway_agent` is refused with `model_gateway_agent_scope_removed`,
  and the request type survives only so an older client gets a readable refusal.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Attach with an empty address | `model_gateway_unavailable` |
| Attach while the policy is disabled | Detach instead; no Profile points at the gateway |
| Attach with no bindings at all | No Profile is created; the listener is still `Running` |
| Attach for an Agent lacking ACP configuration | Skipped; that Agent keeps its direct Provider |
| Any per-Agent gateway write | `model_gateway_agent_scope_removed` |
| Policy disabled | `gateway_agents()` is empty and every hidden Profile is removed |
| A model id without `group/` | `404 model_not_found`; it is not a gateway model |
| Settings write naming a Provider no group uses | `model_gateway_account_upstream_unknown` |

### 5. Good / Base / Bad Cases

- Good: a fresh installation ships with the gateway on and no groups; the
  listener is `Running` with an empty model list, and creating a group is the
  first thing that makes it useful.
- Base: an Agent is bound to two groups. Its Profile lists both groups' models,
  one binding is its default, and unbinding one leaves the other usable.
- Bad: a per-Agent toggle, or a gateway-owned upstream list, puts a second
  authority beside the bindings; one of them then claims a model the other does
  not serve.

### 6. Tests Required

- `vibex-model-gateway`: a listener with no groups is `Running`, publishes an
  empty model list, and answers `404` for a group it does not have.
- `vibex-config-switch`: an Agent with no binding is not attached; a binding
  attaches only its own Agent with only its own groups' models; a second group
  joins the same Profile; unbinding the last group removes it; a disabled group
  leaves the Profile; detaching removes all of them; a stopped listener removes
  the Profiles but keeps the bindings; an empty address is refused.
- `vibex-desktop`: the gateway page renders no Agent card and no upstream
  editor; no `snapshot.agents` or `snapshot.upstream_candidates` reference
  remains.
- `vibex-tui`: the gateway row counts groups and models, not Agents, and offers
  no routing or pinning verb.

### 7. Wrong vs Correct

#### Wrong

```rust
// Give the gateway its own Provider list, and switch it per Agent.
settings.upstreams = vec![provider];
ModelGatewayAgentRepository::set(&conn, agent_id, true)?;
```

Both create a second authority beside the route groups: the listener can be off
while an Agent says it is routed, or serve a Provider no group names.

#### Correct

```rust
if !settings.policy.enabled {
    return self.deactivate_gateway_profiles();
}
// The bindings decide who is on the gateway, and each Profile gets only the
// groups its own Agent references.
for (agent_id, catalog) in catalogs_by_agent(&conn)? {
    let _ = self.ensure_gateway_profile(&agent_id, base_url, &catalog);
}
```

The groups decide; the hidden Profiles are their projection, and a failure for
one Agent is local to that Agent.

## Scenario: Model-Level Route Groups

### 1. Scope / Trigger

- Trigger: the Providers page creates or edits a model-level route group, or an
  Agent picks the virtual model one publishes.
- Trigger: the gateway resolves `group/<route>/<model>`, orders a model group's
  members, applies a rule, waits for a first token, or retries under patience.
- Trigger: the Gateway page reads its dashboard, live routing card, or ledger
  decision trace.

### 2. Signatures

```rust
RouteKind::{ModelGroup, Direct}
ModelRoute {
  kind, agent_model_id: Option<String>, rules: Vec<ModelRouteRule>,
  classifier: Option<String>, effort: Option<String>, patience_ms: Option<u64>,
  sink: bool, unlists: bool, levels: Vec<String>,
  pick_member_id: Option<ModelRouteMemberId>,
}
ModelRouteMember { weight: u32, context_tokens: Option<u32>, first_token_timeout_ms: Option<u64> }
RouteStrategy::{Ordered, RoundRobin, LeastUsed, Smart, LowestLatency, Weighted, Manual}
RouteTimeWindow { days, start_minute, end_minute, zone }
RouteRuleContext { agent_id, context_tokens, has_images, requested_effort, compact, intent, workspace_root, local_weekday, local_minute }
GatewayRouteDecisionTrace {
    rule_index, rule_id, reason, classifier, classifier_error,
    intent, effort, strategy, patience_ms, retries,
}
```

### 3. Contracts

- **`ModelGroup` is the sole gateway-served route kind.** `RouteKind` contains
  only `ModelGroup` (served by the gateway, member limit `MAX_ROUTE_MEMBERS = 16`)
  and `Direct` (one Provider called directly, bypassing the gateway). A model
  group names `(Provider, upstream model)` pairs and exposes exactly one
  Agent-facing id, `agent_model_id`. Any pre-retirement `"provider_group"` row
  in an older database decodes to `ModelGroup` via `RouteKind::from_id` and is
  migrated with a model and Agent-facing id.
- **The virtual id is the only address.** A model group is called as
  `group/<route>/<agent_model_id>`. The member's upstream model id is never
  addressable through the group: accepting it would let a caller bypass the
  composition. The id may not contain `/`, because the gateway splits the model
  path on the first slash.
- **"Same model" is a catalogue identity, not a spelling.** When the builder
  opens it asks for the canonical id of every enabled model in one batched
  lookup; the template groups by that id and keeps each Provider's own upstream
  id as the member. A model the catalogue does not know falls back to its model
  id, and a catalogue-less install therefore keeps the old same-id suggestion.
  One member per Provider, because the same Provider twice is not a failover.
- **A local model alias is a member handle, not a second catalogue row.** The
  Provider metadata `modelAliases` maps an agent-facing alias to one upstream
  entry id. A model-group member may name either id; the gateway resolves the
  alias to the upstream id only when it builds the outbound body, so the group
  and the Agent can use the handle while the vendor still receives its own
  model name. A classifier `provider/model` pair accepts the alias the same way.
- **A model group needs one enabled member, and each member needs a model.**
  Every `ModelGroup` member must carry a non-empty `model_id`. A duplicate
  `(Provider, model)` pair, a zero weight, a zero member timeout, or a manual
  strategy with no picked member is refused at write time as well as at
  `validate`.
- **Weights are 1–100 and survive a strategy switch.** Under `Weighted` the
  cycle interleaves each unit round by round (3:1 reads A, B, A, A) and rotates
  its start by the request counter, so the first attempt is proportional
  instead of always the same member. Other strategies keep the value for the
  next switch.
- **Seven strategies are computed from local observations only.**
  - `Ordered` uses the configured order.
  - `RoundRobin` advances one member per request.
  - `LeastUsed` prefers the fewest locally observed tokens.
  - `Smart` orders by cooling, observed p50, inflight, then usage.
  - `LowestLatency` orders by p50, then p95.
  - `Weighted` uses the weighted cycle.
  - `Manual` uses only `pick_member_id`; it deliberately has no fallback.
  No strategy reads a price, balance, quota, or vendor allowance.
- **Rules are ordered and the first match wins.** A rule must name at least one
  condition and, unless it is a pause rule, the member to try first. `more`
  members follow in order; members the rule did not name keep the strategy's
  order, so a rule changes preference without removing a fallback. A pause rule
  is limited to time, Agent, folder, and except-folder conditions and refuses
  every request for the turn before any Provider is called.
- **A classifier is one small, real request, and only when it can decide
  something.** It runs once per prepared request when the route names a
  classifier and either a rule can match an intent or `effort = "auto"`. The
  request is a non-streaming Chat call with an eight-second timeout; it is not a
  gateway model call, so it never enters the request ledger or the inflight
  table. Its intent feeds rule matching; its effort replaces the Agent's
  requested effort unless a member pins its own. A timeout, a missing model, a
  missing ready Key, an unusable reply, or a non-success status leaves the
  default order in place and records `classifier_error` on the decision trace.
- **A rule time window is local unless the zone is `local`.** Weekdays are ISO
  `1..=7`, minutes are `0..=1439`, and `start > end` crosses midnight. The rule
  belongs to the weekday it names, so a Friday 22:00–02:00 window does not match
  Saturday's tail. A non-local IANA zone is stored but not evaluated yet; the
  rule does not match rather than silently using the wrong clock.
- **Rules match an estimated context, not a tokenizer count.** The gateway
  bounds the turn's text/tool size at roughly four characters per token and
  labels the result an estimate. Images, Agent id, requested effort, intent,
  compaction, folder fragments, and except-folder vetoes are exact matches.
- **Patience retries only recoverable failures.** 408/429/5xx, all-keys-cooling,
  and first-token timeouts qualify; auth, missing models, malformed bodies,
  wrong protocols, and translation failures do not. The schedule is
  2/4/8/16/30 seconds, bounded by `patience_ms` (None is off, maximum four
  minutes). Each retry re-prepares the call, which is what refreshes Key
  cooldowns and member rotation. A recoverable failure during that re-read
  continues the wait rather than turning it into an immediate refusal.
- **A cooldown override replaces the built-in rest for that failure kind.** The
  keys are the failure-kind ids that can cool a Key (`rate`, `upstream`,
  `proxy`, `credit`, `quota`, `other`); `auth` is rejected because a rejected
  credential does not heal with time. Values are one millisecond to one day.
  The override is read when a failure is recorded, so it applies from the next
  rest onward and does not change a Key already cooling.
- **Provider reliability P2 is the two confirmed behaviours.** AutoInclude is
  the shared Provider's `autoRefreshModels` flag, and it now only seeds the
  fetch picker: with the flag a fetched Model arrives checked, without it every
  row starts unchecked. The picker is the write gate either way — confirming it
  adds the chosen Models and never rewrites a row the user authored
  (capabilities, display name, enabled state). A fetch must not write the
  endpoint's whole answer on its own. Cooldown overrides are the policy above.
  There is no Provider budget, quota, or compatibility flag in this wave.
- **The first-token deadline can fail over, and the last member never times
  out.** When a member is not the last, the gateway reads its first body byte
  before committing; a timeout or an empty body is recorded as a skipped member
  and the next member is tried. The last member waits indefinitely because
  there is nowhere to go. The deadline is the member override or the route
  default, and only applies to streaming calls.
- **Unlists and Sink hide a model from lists, not from its id.** `unlists`
  removes the group's model from the gateway catalogue, Agent pickers, and the
  config-center catalogue; `sink` does the same for a composition that exists to
  be called explicitly. `group_for_model` still resolves the id, which is what
  makes an explicitly-addressed hidden route usable.
- **The gateway catalogue has one entry per virtual model.** A model group
  contributes one `group/<id>/<agent_model_id>` entry; its capabilities are the
  intersection of the capabilities of its reachable members. A model group whose
  members cannot be resolved contributes nothing rather than a broken entry.
- **The decision trace explains the order.** A rule match writes its zero-based
  index, stable id, reason, chosen effort, and strategy; a non-ordered strategy
  writes its id; patience writes its budget and retry count. The trace is
  additive to `GatewayRouteTrace`, ignores an unreadable payload like every
  other trace, and never contains a prompt or reply.
- **The live routing card consumes real events only.** It derives from
  `GatewayInflight` plus `Began`/`FirstToken`/`Ended`; the newest 24 attempts are
  drawn and the rest are aggregated. It never draws direct Providers, because
  they produce no gateway events. Its rows are a static, reduced-motion-readable
  equivalent of the graph, not random or simulated traffic.
- **The dashboard is local observation.** It reports uptime from the listener's
  start time, request count/QPS for the chosen window, success rate, p50/p95,
  input/output/cache tokens, failovers, inflight, and top Providers/models/errors.
  It has no cost, price, quota, or balance field.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Model group has no `agent_model_id` | `route_agent_model_missing` |
| `agent_model_id` contains `/` | `route_agent_model_invalid` |
| Model group has no enabled member | `route_group_no_enabled_member` |
| Two members name the same Provider and model | `route_member_duplicate_model` |
| Member weight is 0 or above 100 | `route_member_weight_invalid` |
| Manual strategy has no picked member | `route_manual_member_missing` |
| A rule names a member outside the route | `route_rule_member_unknown` |
| A pause rule also selects a member | `route_rule_pause_action_invalid` |
| Patience is zero or above four minutes | `route_patience_invalid` |
| A second live group publishes the same virtual id | `model_route_agent_model_conflict` / unique index |
| A request names a member's upstream id through the group | `404 model_not_found` |
| A matching pause rule applies | `503 model_gateway_route_paused`, no upstream call |
| First-token timeout with another member left | That member is skipped; the next is called |
| First-token timeout on the last member | The member keeps waiting |
| Non-recoverable upstream failure under patience | Refused immediately; no retry |

### 5. Good / Base / Bad Cases

- Good: two Providers serve different upstream models; a model group exposes
  `vibex-fast`, sends `deepseek-chat` to the first, and falls back to
  `kimi-k2` on the second without the Agent ever seeing either name.
- Good: a 3:1 weighted pair starts on the heavy member three requests out of
  four and still keeps the light member as the fallback.
- Base: a pre-retirement `provider_group` DB value decodes to `ModelGroup` via
  `RouteKind::from_id` so older databases upgrade cleanly.
- Base: a rule matches "context > 100k" and names member B; A remains second in
  the order for failover, and the ledger names rule 2 in its decision trace.
- Bad: publishing the member's upstream model id as a second gateway entry;
  that bypasses `agent_model_id` and makes the group two incompatible sources.
- Bad: treating a first-token timeout on the last member as an error; there is
  no fallback, and the correct behaviour is to wait.

### 6. Tests Required

- `vibex-core` unit: a model group validates across different Providers and
  upstream models; it rejects a missing virtual id, a slash, no enabled member,
  a duplicate pair, an out-of-range weight, a manual pick that is absent, a rule
  with no condition, a pause rule with an action, and a cross-midnight window.
- `vibex-db` unit: a model group round-trips its virtual id, rules, levels,
  patience, sink/unlists, member weight/timeouts, and picked member; clearing
  those fields stores NULL/empty; the partial unique index refuses a second live
  group with the same virtual id.
- `vibex-config-switch` unit: a model group is created and edited through the
  service; a duplicate virtual id is refused with a readable validation error
  before the database constraint; a member whose Provider no longer serves the
  model is refused.
- `vibex-model-gateway` integration: a model group falls back across different
  upstream models; a matching rule changes the first member and the ledger trace
  names the rule; a first-token timeout fails over to the next member; patience
  retries a 503 and succeeds once the upstream recovers; a classifier supplies
  intent and automatic effort; a per-kind cooldown override replaces the
  built-in rest.
- `vibex-model-gateway` unit: the seven strategy ids round-trip; weighted
  rotation starts in proportion; manual uses only the picked member; smart and
  lowest-latency prefer health and p50; a paused rule returns
  `model_gateway_route_paused` without an upstream call.
- `vibex-desktop` unit: a new group opens as a model group; the editor and
  palette expose the virtual id, model/alias palette, pipeline, policy,
  templates, suggestions, patience, and Unlists/Sink; the save
  path writes the model-group fields; the dashboard and live card read real
  gateway state and expose no money metric; a model fetch fills a picker whose
  confirm adds the chosen Models without rewriting an authored row, and
  AutoInclude only pre-checks the vendor's new rows; cooldown inputs write the
  policy map.
- Manual: 10k request rows, 20–30 concurrent inflight attempts, reduced motion,
  and keyboard-only editing.

### 7. Wrong vs Correct

#### Wrong

```rust
// Offer the member's upstream model id as a second entry, so old callers work.
catalog.push(group.model_id(&member.model_id));
```

The Agent then names `deepseek-chat` directly and bypasses the group's virtual
id, its rules, and its attempted order.

#### Correct

```rust
let virtual_id = route.gateway_model_id()?; // group/<route>/<agent_model_id>
let members = route.enabled_members().collect::<Vec<_>>();
let plan = plan_members(&members, route.strategy, rotation, &observations, route.pick_member_id.as_ref());
```

## Gateway Policy and Runtime Metadata Extensions

### Gateway alert thresholds and default timeouts

- `GatewayPolicy` stores an optional error-rate warning percentage, latency
  warning milliseconds, and default connect/request/stream-idle timeouts.
- The error threshold is an integer percentage in `0..=100`; a timeout or
  latency threshold of zero is rejected.
- These are observability/fallback settings, not a vendor quota. They do not
  pause the gateway, compute cost, or show a balance.
- The desktop editor keeps unrelated policy edits carrying the stored values
  forward, like account limits and translation.

### Advanced metadata consumption and request virtualization

- The model gateway consumes per-Provider auth header mode, extra body JSON,
  User-Agent override, TLS acceptance, connect/request timeouts, and model
  aliases.
- `GatewayPolicy::user_agent_mode` (`GatewayUserAgentMode::{PassThrough,
  GatewayDefault}`) defaults to `PassThrough`, so Model Gateway forwards each
  Agent CLI's native inbound `User-Agent` header upstream unless the user
  switches the gateway default to `GatewayDefault` (`vibex-model-gateway/1`),
  sets a per-Provider override (`pass_through` or `default`), or configures an
  explicit `User-Agent` literal header on the Provider.
- `autoRefreshModels` remains UI metadata; model refresh is still an explicit
  action.
- Auth modes override the protocol default; Anthropic keeps its version header.
- Extra body is a shallow top-level object merge applied after translation; a
  field the gateway owns is skipped, and the routed model id is written last.
- Filtering happens before the ledger's table, and the clear action still clears
  the whole ledger rather than the visible page.
