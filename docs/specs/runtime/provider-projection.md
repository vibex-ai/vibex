# Provider Runtime Projection

This document defines how Vibex projects Provider Profiles, shared v2 Providers,
Model Routes, and Agent accounts into Agent-specific launch environments,
configuration overlays, and model-scoped ACP runtime options.

Related specifications:
- ACP runtime architecture: [acp-runtime.md](../../architecture/acp-runtime.md)
- Provider Profile SSOT & secret contracts: [provider-config.md](./provider-config.md)
- ACP Agent registry & process lifecycle: [acp-agent-registry.md](./acp-agent-registry.md)
- Runtime option catalog & per-Agent quirks: [acp-options-and-quirks.md](./acp-options-and-quirks.md)
- Local model gateway & route groups: [model-gateway.md](./model-gateway.md)

## Scenario: Model-Scoped ACP Runtime Options

### 1. Scope / Trigger

- Trigger: the Runtime Option Catalog combines a configured Provider Profile
  model with Agent-, Profile-, or model-scoped ACP session configuration
  evidence.
- This contract prevents one model's reasoning effort, mode, or dynamic option
  from making another model selectable with an unsupported value.

### 2. Signatures

```text
build_runtime_option_catalog(
  agents: AgentSnapshotEntry[],
  profiles: ProviderProfileSummary[],
  evidence_by_profile: Map<ProviderProfileId, RuntimeOptionCatalogProfileEvidence>
) -> SessionRuntimeOptionCatalog

SessionModelCatalogEntry {
  model_id,
  reasoning_efforts,
  modes,
  options,
  runtime_options_complete,
  source: session | probe
}
```

### 3. Contracts

- A Profile with `configured_models` or `default_model` emits only those
  explicitly configured model ids.
- Reasoning effort is model-scoped for an explicit model. It is emitted only
  when the matching `SessionModelCatalogEntry` is complete or carries an
  explicit non-empty effort list. Profile/Agent-global effort evidence is not a
  capability grant for that model.
- A complete matching model entry is authoritative even when its effort, mode,
  or option lists are empty.
- Profile-global modes/options may supplement an incomplete live Session entry
  for the same model because ACP commonly splits current-model identity and
  session-wide configuration across fields. They must not supplement a missing
  model entry or a model-only probe entry for an explicit Provider model.
- When the Profile has no explicit model configuration and its models are
  discovered wholly from the same probe evidence, profile-global runtime
  options may be used as conservative fallback metadata.
- Provider overlays carry only runtime-supported keys. Grok TOML uses
  `model.<id>.{base_url,name,env_key,api_backend}` and
  `models.default`; do not add the obsolete `auth_scheme` key.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Explicit model has matching effort metadata | Emit exactly that model's efforts. |
| Explicit model has no matching model evidence | Emit no reasoning effort, mode, or feature inherited from Agent/Profile fallback. |
| Matching model evidence is complete with empty option lists | Emit empty lists; do not fall back. |
| Incomplete live Session entry identifies the same model | Keep its model evidence and allow session-wide mode/feature fields to supplement it. |
| User submits an unadvertised effort | Resolver returns `runtime_configuration_unavailable` with cause `reasoning_effort_unavailable`. |
| Grok overlay contains an unsupported field | Remove the field from the projector rather than ignoring the runtime warning. |

### 5. Good / Base / Bad Cases

- Good: Grok `grok-4.6` advertises `low/medium/high/xhigh`; its catalog row
  exposes those values.
- Base: a configured OpenAI-compatible model appears in Grok's model list but
  advertises no effort metadata; the row remains usable with no effort selected.
- Bad: copy Grok 4.x session-global `low` onto that configured model, then let
  the stricter runtime resolver reject new-session creation before ACP starts.

### 6. Tests Required

- Catalog unit: explicit configured model plus profile-global effort/mode/options
  produces empty runtime-option lists.
- Catalog unit: matching model entry with explicit effort preserves the effort.
- Catalog unit: an incomplete live Session model entry still receives its
  session-wide mode/features.
- Projection unit: Grok TOML contains `env_key` and `api_backend = "responses"`
  and does not contain `auth_scheme`.
- Runtime resolver: an effort absent from model evidence remains a structured
  `reasoning_effort_unavailable` failure.

### 7. Wrong vs Correct

#### Wrong

```text
configured model has no effort evidence
  -> inherit Agent/Profile effort [low, high]
  -> UI persists low
  -> resolver rejects session creation
```

#### Correct

```text
configured model has no effort evidence
  -> expose the model with an empty effort selector
  -> create the session using provider/base URL/credential/model projection
```

If a provider stores native conversation state under its profile/config home
such as Codex `CODEX_HOME`, the controlled profile directory must be stable for
the Vibex session and Provider Profile. A per-turn temporary directory is only
valid for stateless probes such as model listing; it must not be used for turns
that later resume a native thread/session id.

Codex ACP initialization must continue to identify Vibex truthfully on the ACP
wire. Its managed custom-provider overlay must separately set the HTTP
`originator` header to `codex_cli_rs`, because Codex app-server otherwise derives
that provider-facing header from the embedding ACP client name. This preserves
compatibility with Responses gateways that authorize the Codex HTTP engine while
keeping ACP client attribution accurate.

## Scenario: Route Model Runtime Options

### 1. Scope / Trigger

- Trigger: the runtime option catalog renders a model that names a route
  (`group/<id>/<model>`) or a direct route appended outside the gateway Profile.
- A route model is a composition, not a Provider model. Its option must not be
  left empty just because the Agent cannot answer for the synthetic id, and it
  must not borrow another model's controls.

### 2. Signatures

```text
RuntimeRouteFacts {
  direct_member_by_agent: Map<AgentId, RuntimeRouteMemberFacts>,
  ..
}
RuntimeRouteMemberFacts {
  provider_profile_id,
  model_id,
  reasoning_efforts,
}
build_runtime_option_catalog(agents, profiles, evidence_by_profile, routes)
append_direct_route_runtime_options(catalog, agents, routes, evidence_by_profile)
```

### 3. Contracts

- A gateway route model (`group/<route>/<model>`) is an explicitly configured
  model of the hidden gateway Profile. Its reasoning selector uses, in order:
  non-empty model probe evidence, then the route model's declared
  `ProviderModelCapabilities.reasoning_efforts`. A complete but empty probe does
  not suppress the declaration, because the synthetic id has no native
  vocabulary for the Agent to answer.
- Modes and Features on a gateway route are Agent session controls, not upstream
  model parameters. The gateway Profile's current evidence supplies them when the
  route model's own answer is empty; a non-empty model answer still wins.
- A direct route's option reads the exact `(launch Profile, member model)` entry
  the ordinary configured-model path reads. The launch Profile is resolved per
  bound Agent through `legacy_profile_for_route`; the option never hard-codes an
  empty reasoning/mode/feature set.
- Before a direct route model has probe evidence, its member's declared
  `reasoning_efforts` is the fallback. Modes and Features have no authored source
  and remain empty rather than borrowing the Agent fallback.
- A direct route still contributes exactly one option per bound Agent. This
  evidence path changes the option's controls, not its identity or failover
  subtitle.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Gateway route model, complete but empty model probe | Keep the declared efforts and the Profile's modes/features. |
| Gateway route model, non-empty model probe | Use the model's own efforts/modes/features; fill only an empty dimension from the Profile. |
| Gateway route model with no declared efforts and no model evidence | Emit an empty effort list; do not invent a level. |
| Direct route, matching model evidence | Use that model's efforts/modes/features and Feature defaults. |
| Direct route, no matching evidence but a declared table | Emit the declared efforts; leave modes/features empty. |
| Direct route with no resolvable launch Profile | Keep the option selectable with empty controls rather than dropping it. |

### 5. Tests Required

- Catalog unit: a gateway route with a complete empty model probe and declared
  efforts still exposes those levels.
- Catalog unit: gateway Profile modes/Features survive an empty model answer,
  and a non-empty model answer overrides them.
- Catalog unit: a direct route reads its member model's probe evidence, including
  Feature defaults.
- Catalog unit: a direct route with no probe uses its declared efforts and does
  not inherit Agent modes/Features.

## Scenario: DeepSeek Harness Multi-Protocol Provider Projection

### 1. Scope / Trigger

- Trigger: starting DeepSeek Harness through `deepseek-harness-acp` with a Vibex Model Provider Profile.
- The Harness's `llm-pi-ai` route supports OpenAI Chat Completions, OpenAI Responses, Anthropic Messages, and — from adapter `0.4.36` — Mistral Conversations; its default DeepSeek environment route must not be mistaken for the complete Agent capability.

### 2. Contracts

- Declare Chat Completions, Responses, Anthropic Messages, and Mistral Conversations as user-selectable model interfaces for DeepSeek Harness, and drop an interface again when the installed release cannot serve it. `model_interface_available_for_adapter` gates `mistral_conversations` on `DEEPSEEK_HARNESS_MISTRAL_WIRE_SINCE` (`0.4.36`, the release whose bundled runtime added the protocol to its pi-ai compat gate). The registry filters the resolved descriptor, so an older install neither offers the choice in the Provider editor nor accepts a binding that already holds it (`agent_model_interface_unsupported`); projecting it anyway would make the runtime refuse the whole route rather than ignore the field. The installed release is `adapter_version`, else `agent_version` — a managed DeepSeek Harness install records the bridge release as the Agent version.
- Materialize the selected Profile as two private files under `$DSH_HOME`: `settings.yaml` with one `llm-pi-ai.providers` route and the matching `agent-default-model` selection, and `cordis.patch.yml` with the same route as the `llm-pi-ai` home patch. Do not reduce the projection to `DEEPSEEK_BASE_URL` / `DEEPSEEK_API_KEY` alone.
- Register the route in both files because the bundled runtime moved from `0.1.5` to `0.1.7` between adapter `0.4.33` and `0.4.35` (and to `0.2.0` in `0.4.36`). `0.1.5` read this Agent's `settings.yaml` through its bundled `dsh-settings-file` plugin, which `0.1.7` removed; `0.1.7` derives llm routes from the cordis entry list, which the adapter composes on every launch from its bundle patches plus the optional `$DSH_HOME/cordis.patch.yml` home patch. A route that lives only in `settings.yaml` is then never registered, the adapter's model discovery skips it, and the `effort` ACP control disappears because the route cannot be resolved — the new session then fails as `runtime_switch_configuration_unavailable` with cause `reasoning_effort_unavailable`. The home patch is composed by every runtime version since `0.1.5`, so writing it beside `settings.yaml` keeps `0.4.32`/`0.4.33` (`0.1.5`) and `0.4.35`+ (`0.1.7`, `0.2.0`) projecting one route.
- Keep `settings.yaml` even though `0.1.7` no longer reads its routes: the adapter reads it for its standalone `agent-default-model` fallback and for `permission.defaultPreset`, and it refuses to start when the file does not parse.
- Map Vibex wire protocols to Harness API ids exactly: `openai_chat_completions` -> `openai-completions`, `openai_responses` -> `openai-responses`, and `anthropic_messages` -> `anthropic-messages`.
- Keep the selected credential in a Profile-scoped environment reference named by `apiKeyEnv`; never write its value into `settings.yaml`.
- Name that environment reference `DEEPSEEK_API_KEY`, and project the route-derived name beside it. The Harness gates `session/new`, `session/load`, and `session/resume` on its launch-level credential lookup, which resolves the default DeepSeek route by exactly that name; a Vibex-scoped alias such as `VIBEX_DEEPSEEK_HARNESS_API_KEY` satisfies `apiKeyEnv` but fails the gate with `Authentication required`. A second, prompt-time gate derives its name from the projected route instead — `<ROUTE_ID>_API_KEY`, upper-cased with every run of non-alphanumeric characters collapsed to a single `_` — and never consults the route's `apiKeyEnv`: `deepseek-harness-acp` 0.4.33 began recording the resolved route id on the session record when a Model switch happens, so the first prompt after a switch asks for `ACP_API_KEY` while the launch gate still asks for `DEEPSEEK_API_KEY`. Project both names, each carrying the selected credential's Secret; either name alone leaves one of the two gates failing with `provider_authentication_required`. Derive the route-derived name from the same route id both overlays write, so the two cannot drift.
- Project the selected model's declared display name, context/output limits, and image modality. Use the Harness defaults of 262,144 context tokens and 32,768 output tokens when those limits are undeclared.
- A Vibex route id is never a pi-ai catalog provider, so the projected `contextWindow` / `maxTokens` are the only limits the Harness knows for that Model: they are what it carries as the run's model metadata and reports back as the session's context window. The same model on an Agent account resolves the Harness's own catalog entry instead (a 1,000,000-token DeepSeek model reports 1.0m there and 262.1k on a Vibex route that declares nothing). Declaring the real limits is what makes a BYOK route report the same window as the account route. See "Declared Model Context And Output Limits".
- Write the model `input` modality only when the Model declares it: `image_input: true` -> `[text, image]`, `image_input: false` -> `[text]`. An undeclared modality omits `input` entirely, because the Harness resolves an absent entry from its own pi-ai catalog first. Projecting an explicit `[text]` for an undeclared Model makes the Harness replace every prompt image with `[image omitted because this model accepts text only; ...]` before the request leaves the process, so the Agent never receives the image and no error surfaces.
- Declare the route-level `defaultInput: [text, image]`. A Vibex-generated route id never matches a pi-ai catalog provider, so this route default is the only modality answer available to a Model the catalog does not describe. A declared `image_input: false` still wins for its own Model, and an image sent to a genuinely text-only endpoint fails loudly at the provider instead of being silently dropped.
- Project the Model's `reasoningEfforts` for every Model that does not declare `reasoning: false`. The Harness advertises its `effort` select only when the Model's reasoning metadata carries at least two levels, and it resolves that metadata from the installed pi-ai entry of the same id under the same route. A Vibex route id is never a pi-ai provider, so an omitted `reasoningEfforts` means "does not reason": the run options lose the thinking-depth selector while the same Agent on an Agent account keeps it. Project the levels the Harness's own DeepSeek route exposes — `off: null`, `high: high`, `max: max` — so selecting a depth reaches the request: `session/set_config_option { configId: "effort" }` feeds pi-ai's `thinkingLevelMap`, which is the spelling that goes on the wire.
- A per-Model declaration replaces that fallback: `ProviderModelCapabilities.reasoning_efforts` (level -> wire spelling; a valueless `off` is `null`) is projected verbatim, and only the declared levels are offered. There is no automatic source for a route Model's real vocabulary — `catalogModels(provider)` answers only for a built-in pi-ai provider id, `GET /models` disclosures carry ids and capacities but no reasoning protocol, and the ACP `effort` probe reflects the projection back. The declaration is therefore authored data, not inference: never derive levels or wire spellings from a Model id, endpoint, or vendor. Two Models of one route may declare different tables, and each selector shows its own.
- Accept only the Agent's thinking-level vocabulary — `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max` — with a non-empty wire spelling for every level except `off`, and at least one level beyond `off`. The Harness rejects the whole settings file for anything else (unknown key, valueless level other than `off`, an offer of nothing to think with), so the Provider editor and the projection both refuse it while the Model is still nameable instead of leaving a session that cannot start.
- Saving a Model whose declared capabilities or wire protocol changed drops that Model's cached `provider_model_runtime_option_snapshots` row. A successful per-Model probe is reused by model id, and the cache key carries no part of the declaration, so without the drop the run options keep advertising the previous vocabulary and an edited declaration looks ignored. An edit that cannot change a probe answer (display name, notes, unrelated fields) keeps the evidence.
- Pin the route-level `compat: { supportsDeveloperRole: false }` on every route whose `api` is `openai-completions` or `openai-responses`. pi-ai sends a reasoning Model's system prompt in the `developer` role unless the endpoint's compatibility report says the endpoint takes it, and it resolves that report by detecting the provider id and the endpoint — neither of which recognizes a Vibex route, so the OpenAI default `true` stays in force. A gateway that only speaks OpenAI's older vocabulary then rejects the whole turn (`400`, unknown variant `developer`) while the same Model on an Agent account keeps working, and the rejection reaches the run options as a bare JSON-RPC failure. The pin and `reasoningEfforts` travel together: the role only changes once the Model reasons. Never write the pin for an `anthropic-messages` route — Anthropic Messages offers no such switch, and the Harness refuses a route-level switch no Model on the route can apply rather than ignoring it, which fails the entire settings file.
- Keep the projected ACP model id bare, and accept the Harness's `route::model` spelling only as a read-back alias. `deepseek-harness-acp` 0.4.33 qualifies every model option id once more than one provider route is registered, and the Harness always mounts its own `deepseek-official` route beside the projected `llm-pi-ai` one, so the qualifier is always present on a Vibex session; 0.4.32 answers that same spelling with `-32602 unknown model`. The bare id is therefore the only form both Adapter versions accept on the wire, while the qualified spelling exists so a model id the Harness reports resolves back to its product Model. Without the alias the reported id no longer equals the requested one and the switch fails as `acp_session_config_response_mismatch` before the session converges. Derive the route id exactly as both overlays write it — `vendor_hint`, else the Profile id — never by re-spelling the Profile display name, which is not the route. The bare id is the only form both Adapter versions accept, so the catalog pin moved to `0.4.33`, then `0.4.35`, and now `0.4.43`, while the compatibility floor stays `0.4.32`: raising the floor with the pin would make an installed `0.4.32` runtime conservative and hide the provider editor for a release the projection still supports. The `0.4.36` through `0.4.43` pins need no new read-back shim — the qualification is byte-identical — so the floor does not move with them either.
- Roll back installs the Adapter version Vibex pins in its own catalog for that
  Agent, and is the only install target allowed to move an installation
  backwards. The pin is Vibex's compatibility statement, so a user asking for
  it is not the stale-candidate case the channel target rejects; scoping
  `reject_semver_downgrade` to the channel target is what keeps both rules
  true at once.
- Offer the rollback only where it can actually complete: a usable managed
  installation, a recorded npm or uvx distribution, and a catalog pin that
  differs from the installed version. A binary distribution carries one
  release archive URL with no version to swap, and an Agent whose catalog entry
  is `manual` has no pin at all, so neither may show the action. Derive this
  from the installation state and the catalog rather than storing it, so a
  snapshot can never offer a version the catalog has since moved past.
- Move the distribution's exact spec and the entry version together when
  pinning, because the parser, the install fingerprint, and the version the
  record reports all read both. A rewrite that changes only one leaves an entry
  the installer rejects as `agent_npm_spec_invalid`.
- A rollback is not a hold. The Agent keeps tracking its own release channel
  afterwards, so the next update check may report a newer version again; that
  is the user's decision to make, not a state Vibex pins them into.
- Read a Model the Agent reports back as authoritative on a release that substitutes, and as a mismatch on one that does not. `0.4.36` (runtime `0.2.0`) resolves a Model the projected route no longer lists to the removed-id successor (`deepseek-v4-flash` -> `deepseek-flash`) or the route's first Model, and answers `session/set_config_option` with the substitute. `runtime_config_substituted_model` recognises that answer only for a Model field on a Live/Extension plan from a release at or after `DEEPSEEK_HARNESS_MODEL_SUBSTITUTION_SINCE` (`0.4.36`); the confirmation then records the substitute as both `effective_model` and `preferred_model` — a preference the route cannot serve would never converge — and the attachment's current Model follows it. Every other case keeps `acp_session_config_response_mismatch`, which is what `0.4.35` and older need: they send the requested id verbatim, so a different answer is unexplained. The completed-message marker (`_meta.dsh.event == "assistant_message"`, read before the empty-text bail-out) corroborates the same replacement once, and `model_substitution_notice` keeps it to one `SystemNotice` per distinct pair.
- Stream token deltas from the live channel, not from the durable log. `0.4.36` publishes them as `agent/assistant-stream` frames and stops writing `assistant/chunk`; the adapter projects them onto the same `agent_message_chunk` / `agent_thought_chunk` updates Vibex already consumes, so an upgraded install streams without a runtime change. Do not expect disk-truth for deltas: `assistant/message` carries the compact stream, not one event per token.
- Treat `ask_user_question` as ordinary form elicitation. `0.4.36` routes the Harness question tool to `elicitation/create` (`mode: "form"`, `requestedSchema` carrying `oneOf`/`anyOf` choices, `_meta["dsh.userQuestions"]` beside it), gated on the client advertising `elicitation.form` — which Vibex always does. The field ids are `question_<n>` and `question_<n>_custom`, and the answer echoes the schema's `const` values, so no Harness-specific response encoding is needed.
- Fork a session natively only where the Agent advertises it, and cut only where the Agent can. `sessionCapabilities.fork` enables `session/fork`; `agentCapabilities._meta.jetbrains.air.fork` version `1` (`0.4.37`) additionally allows an inclusive cut that keeps one assistant message and drops every later one. Carry the provider's own message id — DeepSeek Harness publishes `<turn>:<step>` on every projected chunk, retained as the timeline correlation id — and anchor a mid-timeline fork to the last identified assistant segment at or before the requested sequence. Request the cut only when that extension was negotiated: an Agent without it copies the whole committed log, which would leave the new provider session holding messages the app-level timeline does not have, so the runtime refuses and the existing fresh-session replay runs instead. Provider correlation ids are not copied into a fork's timeline (see the fork projection contract).
- Advertise `clientCapabilities._meta["subagent-transcript"]`. The bridge then relays a child session's updates onto the root session, tagging each with `_meta.dsh.subagent` and announcing `_meta.dsh.event == "subagent/lifecycle"`. Scope every id derived from such an update to its child (`subagent:<childSessionId>:<native id>`) — message ids for the fork cut and tool-call ids for the card store — so a child cannot fold into its parent's row; emit the lifecycle marker as a bounded system notice. An attributed update may not rename the session either: the child's own generated title is the prompt the parent delegated to it, so applying it here replaces the root session's title — and its sidebar row — with that prompt.
- Provider, protocol, endpoint, credential, or model changes remain process-scoped and require restart and resume.

### 3. Tests Required

- Core descriptor tests assert all three protocols are advertised in stable order.
- Projection tests parse `settings.yaml` for every protocol and assert route/default-model identity, model capabilities, and absence of Secret material.
- Projection tests parse the `cordis.patch.yml` home patch and assert it is a one-row `llm-pi-ai` list whose `config.providers` route matches the `settings.yaml` route — same route id, `api`, `apiKeyEnv`, `baseURL`, and per-Model `reasoningEfforts` — across every protocol, and that the plan carries both files with `settings.yaml` first.
- Projection tests assert an undeclared modality writes no model `input`, a declared `false` writes `[text]`, a declared `true` writes `[text, image]`, and every route carries `defaultInput: [text, image]`.
- Projection tests assert an undeclared or `true` reasoning capability writes the `off`/`high`/`max` map with identity wire spellings and no undeclared level, while `reasoning: false` writes `reasoningEfforts: false`.
- Projection tests assert a declared table is written verbatim — including a wire spelling that differs from its level — replaces the fallback instead of extending it, differs between two Models of one route, and that an undeclarable table (unknown level, valueless non-`off` level, nothing beyond `off`) fails with the Model named rather than reaching `settings.yaml`. A declared table beside `reasoning: false` still projects `false`.
- Provider editor tests assert a declaration survives profile save normalization, catalogue merge, and an authoritative catalogue refresh for a Model the catalogue still advertises.
- Projection tests assert the developer-role pin is present with value `false` exactly on the Chat Completions and Responses routes and absent — with no `compat` key at all — on the Anthropic Messages route, and that a reasoning route Model keeps its projected `reasoningEfforts` alongside the pin.
- Projection tests assert the DeepSeek Harness read-back alias is `{projected route id}::{model id}` — the same route id the settings overlay writes — and that no other Agent projection declares one. Runtime tests assert the alias resolves to its product Model while the projected wire form stays bare, and that an alias another Model already owns is rejected as `acp_model_id_projection_ambiguous`.
- Runtime tests assert the DeepSeek Harness descriptor pins `0.4.43` while accepting `>=0.4.32`: a `0.4.32` identity resolves to the typed projection with its credential and model controls, a `0.4.33` identity resolves the same way as a semver-range match, and `0.4.31` is conservative with `agent_projection_version_mismatch`. A `0.4.35` identity keeps the three chat protocols, `0.4.36` through `0.4.43` also offer Mistral Conversations, and a binding holding that protocol fails `agent_model_interface_unsupported` against the `0.4.35` descriptor.
- Core tests assert each DeepSeek Harness release gate against its own release: `0.4.35` substitutes nothing, accepts no Mistral route, and advertises no inclusive fork; `0.4.36` substitutes and accepts Mistral; `0.4.37` satisfies the fork gate; `None`, blank, and malformed versions satisfy none of them; an explicit Adapter version wins over the Agent version.
- ACP tests assert the frozen `initialize` shape carries `_meta["subagent-transcript"] = true`, the inclusive `session/fork` params carry `_meta.jetbrains.air.fork` version `1` with the message id while the plain fork shape stays `{ sessionId, cwd, mcpServers }`, an unknown extension version is not read as supported, child-session ids are scoped, a `title` on a subagent-attributed `session_info_update` is ignored while the root session's own still lands, and the completed-message marker reports its Model. A switch test drives a mid-timeline cut against a mock that advertises the extension and asserts the request; the same cut against a mock without it asserts no `session/fork` at all plus the `session/new` fallback. A process test asserts a differing Model answer is a substitution on `0.4.37`+ and `None` (a conflict) on `0.4.35` and on an unmanaged `unknown` install.
- Manager tests assert the fork cut anchors to the last identified assistant segment at or before the requested sequence, that an anonymous segment yields no cut, and that the fork projection still drops provider correlation ids.
- The typed projector matrix asserts the private `settings.yaml` and `cordis.patch.yml`, `DSH_HOME`, and Vibex-scoped credential environment boundary.

## Scenario: Agent Session Options The Agent Cannot Express

### 1. Scope / Trigger

Three failures with one shape: Vibex sends a session option the Agent has no
field for, or sends the right field in the wrong wire shape. Each one failed a
runtime switch or a turn on an Agent that was otherwise healthy.

### 2. Contracts

- **A boolean option carries the ACP `type` tag.** ACP 1.6 flattens
  `SessionConfigOptionValue` into `session/set_config_option`, so a boolean is
  `{ sessionId, configId, type: "boolean", value: true }` — the tag is a sibling
  of `value`, not a wrapper around it. A bare `value: true` is read as a select's
  value id and refused with `expected string, received boolean`, which failed the
  whole configuration step. Current Cline and Copilot both validate this.
- **An option the Agent does not advertise is dropped, not fatal.** A selection
  carries one reasoning effort per Agent, but a route group is shared, so a
  switch to an Agent with no depth dimension (Kimi Code publishes `thinking` as
  an on/off toggle and no effort scale) routinely carries a level it never
  offered. The field is removed from the patch, its preference is cleared, and
  the remaining fields still apply. The check lives inside the per-field loop
  because a Model switch can publish the dimension — an Agent that only
  advertises an effort option for an effort-capable Model must still receive it.
- **An option update reports what the Agent publishes, not a full state.** An
  Agent that never reports a Model — Copilot binds it to the `--model` launch
  argument and omits it from both `session/new` and every `config_option_update`
  — must not have its effective Model cleared by an update that says nothing
  about it. The launch model stays effective until a model option replaces it;
  clearing it made the turn fence reject every prompt with
  `turn_execution_identity_mismatch` against a binding that still named it.
- **A projector writes every file its Agent needs to authenticate.** Antigravity
  reads its credential mode from `settings.json` in its state home and does not
  infer it from `GEMINI_API_KEY` being present; the projection writes
  `antigravity-acp/settings.json` with `auth.type = "gemini-api-key"`. Without it
  `session/new` is refused with `Authentication required` and the session never
  reaches a prompt.

### 3. Contracts — Gemini streaming and Cline's endpoint

- **A Gemini action suffix is the stream flag.** `:generateContent` answers one
  object, `:streamGenerateContent` answers SSE; the body carries neither. The
  path model and the suffix are both copied into the body by `gemini_call`, so
  the shared streaming pipeline sees the same shape it sees for the other three
  protocols. Without it a streaming call was answered with a whole JSON object,
  which the CLI cannot read as SSE — the request looked healthy in the ledger
  and the turn still failed.
- **A route group needs the same ACP authentication as a Profile.** A route
  resolves to a Provider Profile, so it launches through the same credential
  contract. `provider_backed_auth_method` keyed on `ProviderProfile` alone and
  skipped the `authenticate` handshake for every route-group launch; Antigravity
  then refused `session/new` with "No authentication method selected" even
  though both `GEMINI_API_KEY` and `auth.type` were present.
- **Gemini 3 publishes its tool schema as `parametersJsonSchema`.** Reading only
  the older `parameters` key gave every declaration an empty object, so a
  translated tool call reached the upstream with no field names and the model
  guessed them (`path` where the Agent requires `file_path`).
- **A reasoning dimension the Agent does not have is normalized before
  journaling.** Dropping it only while applying the configuration left the
  durable selection still naming it, so the binding converged on `thinking: on`
  while the submission asked for `off` and every dispatch was refused with
  `message_submission_runtime_binding_mismatch`.
- **Antigravity gateway mode is strictly for Vibex's internal model-gateway bindings; direct Provider Profiles stay on `gemini-api-key`.**
  In `gateway` mode, `agy_acp_server` constructs its Gemini client with a
  hardcoded `dummy_api_key` and sends `X-Goog-Api-Key: dummy_api_key` on the
  wire, which third-party Gemini-compatible gateways reject with 401. Therefore:
  - Internal `model-gateway` bindings (`vibex.internal.profileRole = model_gateway`)
    write `auth.type = "gateway"` and inject `AGY_LLM_GATEWAY_URL` (origin
    only), `AGY_LLM_GATEWAY_MODELS` (the enabled projected runtime model ids),
    and `AGY_ACP_ENABLE_GATEWAY_AUTH = "true"`.
  - Direct Provider Profiles write `auth.type = "gemini-api-key"` and inject
    `AGY_ACP_DEFAULT_MODEL` (overridden per launch when a single model is
    selected and included in process identity) so Antigravity sends the real
    `GEMINI_API_KEY` in `X-Goog-Api-Key` while admitting custom or namespaced
    model ids into its API-key session catalogue.
  - Thinking-level suffixes (`-low`, `-medium`, `-high`, `-extra_high`) are
    synthesized and bridged only for Antigravity's built-in thinking families;
    custom, namespaced, and route-group ids stay verbatim because
    `agy_acp_server` forwards unmapped ids literally on the wire.
- **A JSON Schema type name is lowercase outside Gemini.** Gemini's wire says
  `"OBJECT"`/`"STRING"`; OpenAI, Anthropic, and the JSON Schema spec say
  `object`/`string`. Forwarding the upper-case form made the upstream reject the
  whole request (`Invalid schema for function 'read_file': "STRING" is not valid
  under any of the schemas listed in the 'anyOf' key`). The Gemini codec
  lowercases on the way in and uppercases on the way out; only `type`-keyword
  values that name a schema type convert, so property names, enum literals, and
  `format` strings keep their case.
- **A schema refusal names the field it objected to.** Agents answer a refused
  request with `Invalid params` plus a structured `data` body
  (`{"<field>": {"_errors": [...]}}`). Reading only `data.details` (a string)
  left the journal at "Invalid params", which is unactionable.
- **A route group names no Profile, so capabilities cannot be read by Profile.**
  `SessionRuntimeSelection::provider_profile_id()` is `None` for
  `RuntimeAuthSource::ModelRoute`, which sent every route-group session to the
  conservative static set. That set had `permission_requests` cleared, so
  approving any prompt on any route-group session was refused with
  `acp_permission_resolution_unsupported` — one Agent looked singled out only
  because it was the one being tested. Two changes fix it: the ACP provider
  resolves a route to its launching Profile
  (`legacy_profile_for_route`) through `capabilities_for_auth_source`, and the
  static floor describes the protocol (streaming, persistence, tool calls,
  interrupt, permissions, elicitation) rather than the emptiest possible set.
  Clearing a callback flag there disables something the Agent has already been
  observed to send.
- **A route model is shown by the Provider's name, not its gateway address.**
  The effective model of a route session is `group/<id>/<model>` — an address
  the gateway resolves. Attribution wrote that id straight into `model_label`,
  so the turn header and the answer footer printed the address while the
  composer showed the model name the Provider's catalogue carries. The same
  selection then read as two different models on one screen. `model_label`
  resolves through the route's members to the first `display_name` their
  catalogues give that model, and the client's own fallback strips the group
  prefix instead of printing `model_route_<hex>`/`group/<id>/<model>`.
- **A tool result is a tool turn, whatever role wraps it.** Gemini pairs a
  `functionResponse` back to its `functionCall` by name, and Antigravity sends
  both under `model`. Reading that role literally put the result inside an
  assistant message, so the Chat/Responses encoders emitted a `function_call`
  with no `function_call_output` beside it and the upstream refused the whole
  turn with `An assistant message with 'tool_calls' must be followed by tool
  messages responding to each 'tool_call_id'`. A content whose parts are
  entirely tool results is re-homed to the user role during parsing — the
  canonical form has always been a user-role tool result, so the codecs stay
  unchanged. Tools had already run by then, so the turn died after doing its
  work.
- **A reasoning depth in a model id is not a second model.** Antigravity's
  picker publishes one model per depth, so it asks the gateway for
  `group/<id>/<model>-high` while the group holds the base model. Treating the
  suffix as part of the model answered `404 No configured Provider serves the
  model 'group/.../deepseek-v4.1-flash-high'` on every turn. The gateway strips
  `-high`/`-medium`/`-low` when the group does not declare the suffixed id, and
  the level still reaches the upstream through the request's reasoning.
- **A protocol that issues no call ids still needs unique ones.** Gemini names
  a function call but gives it no id, and it pairs a `functionResponse` back by
  name. Synthesizing `call_<name>` for both made two calls to one tool share an
  id, and Chat/Responses refused the translated turn with `Duplicate value for
  'tool_call_id' of call_read_file in message[2]`. Repeated names now gain a
  position suffix on both the call and its result, and the codec strips both
  the prefix and the suffix when it renders back into Gemini, because Gemini
  knows the call by name alone.
- **A Boolean `thinking` toggle is not a reasoning dimension.** It cannot carry
  `off`/`low`/`high`, so it must not make an Agent look depth-capable;
  counting it kept Kimi Code's selection carrying a level the Agent has no
  field for, and every dispatch was refused with
  `message_submission_runtime_binding_mismatch`.
- **A depth *category* is the reasoning dimension, whatever the option id is.**
  Kimi Code publishes `thinking` (`off`/`on`) in the `thought_level` category
  and ships no Registry alias. `extract_probe_reasoning_efforts` already read
  that category as reasoning effort and offered both levels to the composer,
  while `SessionConfigPlanner::option_key_for_option` resolved the option to
  its own id — so the level the catalogue offered could never be applied. The
  apply loop dropped the field, the durable selection kept it, and every
  dispatch was refused with `message_submission_runtime_binding_mismatch`.
  `thought_level` / `thinking_level` / `reasoning` categories now resolve to
  `reasoning_effort`, and a Boolean option stays generic because it cannot
  carry a level.
- **The committed selection describes what the binding converged on, not what
  was requested.** Dropping a field while applying the configuration is only
  half of the contract: the durable selection has to settle with it. A switch
  to a Profile whose Model publishes a narrower effort scale carried `max`
  from the previous Profile, the apply loop dropped it, the binding converged
  with `effectiveReasoningEffort = null`, and `RuntimeSwitchRepository::commit`
  still recorded the requested `max` as the effective selection. `is_converged()`
  treats `null == null` as converged, so the switch committed while the two
  halves disagreed, and every later turn was refused with
  `message_submission_runtime_binding_mismatch` — on an idle session with a
  current binding. The commit transaction therefore reconciles the selection
  against the target binding's config before writing it, and settles the
  desired side with it, because turn admission also requires desired ==
  effective. Settling is not a new user selection, so `selection_revision` does
  not move.
- **A durable row in the broken shape is repaired where it is read.**
  `AgentSessionRuntimeRepository::settle_selections_with_effective_config`
  runs during startup reconciliation and settles any committed session whose
  selection names a field its current binding does not carry. Fixing only the
  write path would leave every conversation already committed that way unable
  to send a message forever. The Model is deliberately not reconciled this way:
  a substituted Model is the Agent's answer and is recorded on both sides of
  the configuration instead.
- **A wire name must be an identifier, not a label.** Antigravity validates
  `mcpServers[].name` against `^[a-zA-Z0-9_-]+$` and refuses the whole
  `session/new` with `-32602 Invalid params` when a display name such as
  "Agent delegation" arrives; Gemini CLI turns the same value into its
  `mcp_<server>_<tool>` function names, which its OpenAI-backed upstream then
  rejects for the same reason. The descriptor therefore keeps the label and
  puts a sanitized form on the wire, falling back to the stable id when the
  label has nothing usable in it.
- **A gateway projection has no ACP authentication method to select.**
  Antigravity advertises only `oauth-*`, `gemini-api-key` and
  `agent-platform`; calling `authenticate` on a gateway projection rewrites
  `settings.json` back from `{"auth":{"type":"gateway"}}`, and its `model`
  config option then answers `Model '<route id>' is not available for the
  current authentication method` because the API-key catalogue holds only
  Gemini ids. The launch skips the handshake when
  `AGY_ACP_ENABLE_GATEWAY_AUTH=true` is projected.
- **A protocol's tool-name charset is not shared.** Gemini allows `.` and `:`
  in a function name (its MCP bridge rewrites only `[^a-zA-Z0-9_\-.:]`),
  while OpenAI and Anthropic accept only `[a-zA-Z0-9_-]` and at most 64
  characters. A Gemini client therefore sends
  `mcp_com.browser-use_browser-use_browser_click`, and the upstream rejects the
  whole request (`Invalid 'tools[36].function.name': string does not match
  pattern`). The gateway rewrites the name into the target vocabulary and
  remembers the mapping, because the reply has to name the tool the client can
  actually call. The rewrite is deterministic (sorted, digest-suffixed on
  truncation) so a resumed conversation replays the same names and a retry does
  not miss the prompt cache; a passthrough is left alone because its reply is
  never re-encoded.
- **A backend registry is not the ACP picker's provider list.** ZCode's bridge
  lists user-added Providers from the legacy `config.json` provider map, but
  the backend registry a Model id is resolved against is built from the
  personal table (`<home>/.zcode/v2/provider_config.json`); since 3.12 the
  desktop writes it there and the legacy map stopped syncing. Projecting only
  `config.json` made the picker advertise the route model while the first
  prompt failed with `CONFIGURATION_ERROR Select a model before continuing` at
  `turnPhase: model_creation` — with the ACP journal still recording a
  successful `session/new`, because the session is created lazily. Both files
  are projected from one binding.
- **A vendor tool type the upstream cannot serve is dropped, not fatal.** A
  Responses client may offer built-ins (`web_search`, `web_search_preview`,
  `custom`, ...) that only OpenAI serves; forwarding one verbatim makes the
  upstream reject the whole turn (`[code=unsupported_tool]`), losing every tool
  call the Agent could actually make. A passthrough now keeps `function`-typed
  tools and drops the rest, removing `tools` entirely when none survive (an
  empty array is not the same as an absent key), and logs what it dropped.
- **Cline reaches a caller-supplied endpoint only through its provider store.**
  `openai-native` is Cline's own OpenAI client: it offers no base-URL config
  option and always posts to api.openai.com, so projecting it sent Vibex's
  placeholder key to OpenAI and failed with "Incorrect API key provided".
  Both OpenAI protocols therefore project `openai-compatible` and the
  `ClineProvidersJson` overlay writes `<CLINE_DATA_DIR>/settings/providers.json`
  with `provider`/`apiKey`/`model`/`baseUrl` plus `tokenSource: "manual"` and an
  `updatedAt` derived from the binding. Without those two fields Cline treats
  the entry as an untouched default: it still reads the base URL but sends the
  provider's built-in model (`gpt-4o`), so the gateway answers `model_not_found`.
  `CLINE_API_BASE_URL` is not read by the ACP bridge.

### 4. Contracts — failure detail

- **A refusal keeps the Agent's own words.** Every live configuration failure is
  reported as `runtime_switch_configuration_unavailable`, and the inner
  `causeCode` names a category (`acp_session_config_value_unavailable`), not a
  cause. The Agent's `rpcMessage` is redacted and bounded into the field
  outcome's `errorDetail`, carried on the switch error as `agentRefusal` +
  `configKey`, and appended to the operation journal's
  `error_detail_redacted`. Without it a rejected boolean read as an unexplained
  switch failure and the only way to learn why was to re-run the Agent by hand.

### 5. Tests Required

`a_gemini_model_is_read_from_the_path` (which also asserts the SSE framing),
`reads_and_writes_the_gemini_3_tool_schema`,
`cline_projection_pins_the_agent_endpoint_and_selects_the_provider_id`,
`a_cline_store_entry_carries_the_fields_that_make_it_authoritative`,
`schema_type_names_are_normalized_between_protocols`,
`a_validation_refusal_names_its_fields`,
`a_vendor_tool_type_the_upstream_cannot_serve_is_dropped`,
`dropping_every_tool_removes_the_key`,
`a_probe_without_a_reasoning_dimension_reports_none`,
`a_depth_category_is_the_reasoning_dimension`,
`acp_capabilities_state_the_protocol_floor`,
`a_route_group_resolves_its_launching_profile_for_capabilities`,
`a_reasoning_depth_suffix_resolves_to_the_base_model`,
`repeated_tool_names_get_distinct_call_ids`,
`a_function_response_under_the_model_role_is_a_tool_turn`,
`antigravity_style_history_pairs_every_call_with_its_result`,
`a_route_model_is_named_by_its_provider_catalogue`,
`a_gemini_tool_result_under_the_model_role_answers_its_call`,
`kimi_depth_category_is_read_as_reasoning_by_probe_and_planner`,
`mcp_server_wire_names_are_identifiers`,
`zcode_personal_provider_table_matches_the_registry_schema`,
`zcode_plan_projects_the_legacy_map_and_the_personal_table`,
`a_dotted_name_is_rewritten_and_restored`,
`a_tool_name_the_target_protocol_refuses_is_rewritten_and_restored`,
`a_rewritten_tool_name_comes_back_as_the_clients_own`,
`only_antigravity_gets_an_extra_overlay`,
`a_refused_option_keeps_the_agents_own_words` and
`a_field_refusal_reaches_the_operation_journal` for the detail path;
`a_boolean_option_is_sent_with_the_acp_type_tag`,
`a_reasoning_effort_the_agent_cannot_express_is_dropped`,
`an_option_update_that_reports_no_model_keeps_the_launch_model`, and
`antigravity_projects_its_auth_mode_into_the_state_home` — one per contract.
`session_runtime_config_applies_the_effort_its_model_switch_publishes` guards the
ordering: a deferred effort option must still be applied after the Model switch
that publishes it.

## Scenario: Kimi Code CLI Provider Projection

### 1. Scope / Trigger

- Trigger: starting or resuming Kimi Code CLI through ACP with a Vibex Model Provider Profile.
- Kimi 1.49 uses `KIMI_SHARE_DIR`, reads `<share>/config.toml`, and checks its persisted Kimi login token before `session/new`, even when an external API key is supplied.

### 2. Contracts

- Materialize an owner-private Kimi runtime root and set `KIMI_SHARE_DIR` to it. `KIMI_CODE_HOME` and the former `KIMI_MODEL_BASE_URL` / `KIMI_MODEL_API_KEY` variables are not Kimi 1.49 configuration boundaries.
- Write `config.toml` with one `vibex` provider and the selected model. Map OpenAI Chat Completions to `openai_legacy` and Anthropic Messages to `anthropic`.
- Materialize the selected Profile secret only inside the private config and a private `credentials/kimi-code.json` compatibility token. The compatibility token satisfies Kimi's pre-session auth gate; it does not become a global Agent login or escape the Profile runtime root.
- Enable ACP terminal tools and terminal authentication for Kimi presets so Shell calls and the advertised login method have a host implementation.
- Forward enabled MCP descriptors through `session/new.mcpServers`; Kimi 1.49 consumes ACP MCP descriptors directly.
- Kimi runtime switching is process-scoped: Profile, endpoint, credential, model, or wire-protocol changes require restart and resume.

### 3. Capability Notes

- Verified Kimi 1.49 ACP declarations: session `new/load/list/resume/prompt/cancel`, one `default` mode, model switching, image and embedded-resource prompts, HTTP MCP, streaming message/thought/tool/diff/plan updates, permission requests, ACP filesystem, and ACP terminal operations.
- `session/fork` is present in the server surface but returns not implemented. Form elicitation and `usage_update` are not emitted by Kimi 1.49. Reasoning effort is represented by Kimi's thinking model variants rather than a separate ACP effort option.

### 4. Tests Required

- Projection tests assert private `config.toml`, private compatibility credentials, selected endpoint/model/protocol, late Secret materialization, and `KIMI_SHARE_DIR`.
- ACP dialect tests assert Kimi forwards MCP descriptors and scrubs inherited Kimi/OpenAI credential overrides on Agent-account launches.
- Run the runtime rollout evidence gate after changing the catalog version or projection descriptor.

## Scenario: ZCode Managed Bridge And Private Provider Runtime

### 1. Scope / Trigger

- Trigger: starting ZCode through the managed `zcode-acp-server` Adapter with
  either ZCode's own account or a Vibex Model Provider Profile.

### 2. Contracts

- ZCode provider projection writes the selected provider, endpoint, credential,
  and model into a workspace-stable private `$HOME/.zcode/v2/config.json`; it
  never rewrites the user's native ZCode configuration.
- The projected ACP model id is `providerId\\modelId`. Mode and thought level
  remain dynamic ACP session options and use the exact values advertised by the
  Adapter.
- ZCode Desktop does not add its bundled CLI to `PATH`. If neither Agent nor
  Profile supplies `ZCODE_BIN`, runtime launch may discover only the documented
  platform bundle path when that file actually exists. Linux uses
  `/opt/ZCode/resources/glm/zcode.cjs`, macOS uses the ZCode application bundle,
  and Windows uses the per-user ZCode installation under `LOCALAPPDATA`.
- An explicit `ZCODE_BIN` environment value always wins. Missing bundle
  discovery must not overwrite the bridge's normal PATH-based fallback.
- `authenticate` may remain unsupported even though `initialize.authMethods`
  describes ZCode's Agent-managed credential source; Vibex Provider Profiles
  authenticate through the private projection instead.
- ZCode may wrap an upstream model failure as JSON-RPC `-32603` with the generic
  message `Internal error` while placing the actionable provider text in
  `error.data.details`. Preserve that bounded nested detail before redaction and
  classify balance, quota, or resource-package exhaustion as an actionable
  provider-access failure rather than a generic ACP protocol error.

### 3. Capability Notes

- Verified `zcode-acp-server@0.17.2` declarations: `session/new/load/list/resume/fork`,
  prompt/cancel, model/mode/thought configuration, streaming Agent text and
  reasoning, tools, plans, usage updates, permissions, form elicitation, MCP,
  Skills/slash commands, file/image context, and a ZCode filesystem extension.
- Vibex's generic ACP host supports standard filesystem and terminal callbacks,
  permission and elicitation loops, canonical timeline events, and usage
  updates. A declaration does not claim every callback occurred in one smoke.

### 4. Tests Required

- Projection tests assert private config shape, secret materialization, selected
  endpoint/model, and the `providerId\\modelId` runtime id.
- ACP runtime tests assert bundle discovery returns only an existing file and
  explicit environment configuration remains authoritative.
- ACP error tests assert nested `error.data.details` survives bounded
  normalization and that ZCode balance/resource-package failures return an
  actionable provider-access error with a recharge-or-switch recovery hint.
- Real verification must force first-prompt materialization; an initialize-only
  handshake cannot detect a missing ZCode CLI bundle or upstream account quota.

## Scenario: Versioned Agent Provider Projection Platform

### 1. Scope / Trigger

- Trigger: adding an Agent/provider integration, changing Provider credentials,
  projecting configuration into an ACP process, or exposing Provider controls to
  Desktop/Web/Mobile.
- The platform separates reusable Provider facts, Agent process identity, and
  their versioned binding. `DesktopRuntime` remains the only mutation and Secret
  authority.

### 2. Signatures

```rust
ModelProviderProfile                    // endpoints, credentials, model catalog
AgentRuntimeProfile                     // Agent/Adapter command and runtime policy
AgentModelProviderBinding               // descriptor plus per-model interfaces
AgentConfiguredModelBinding {
    provider_model_id,
    agent_model_id,
    wire_protocol_id,
    sdk_adapter_id,
    deployment,
    process_scoped,
}

AgentProviderProjectionRegistry::resolve(&AgentRuntimeVersionIdentity)
    -> VibexResult<AgentProviderProjectionResolution>

AgentProviderProjectionEngine::plan(
    &ModelProviderProfile,
    &AgentRuntimeProfile,
    &AgentModelProviderBinding,
    &AgentProviderProjectionDescriptor,
    &str, // workspace key
) -> VibexResult<AgentProviderProjectionPlan>
AgentProviderProjectionEngine::resolve_and_materialize(
    &AgentProviderProjectionPlan,
    &Path,
    &str, // workspace key
) -> VibexResult<ResolvedAgentProviderProjection>

ProviderConfigService::{
    list_model_provider_profiles,
    create_model_provider_profile,
    update_model_provider_profile,
    list_agent_runtime_profiles,
    create_agent_runtime_profile,
    update_agent_runtime_profile,
    list_agent_model_provider_bindings,
    create_agent_model_provider_binding,
    update_agent_model_provider_binding,
    agent_provider_projection_capability,
    preview_agent_provider_projection,
    mutate_provider_credential_secret,
}
```

### 3. Contracts

- `ModelProviderProfile` never owns an Agent command or a global Wire API.
  Wire protocol and SDK adapter identity are binding-model fields.
- Descriptor lookup uses the exact `AgentRuntimeRouteKey`, detected Agent/CLI
  version, Adapter version, and managed dependency identity. Unknown, manual, or
  mismatched identity returns a conservative capability that emits no automatic
  Secret or managed overlay.
- Config Center snapshot refreshes use the explicit version-detection path for
  installed Agents whose descriptors declare semantic-version compatibility
  ranges before loading runtime capabilities. Ordinary Agent catalog reads stay
  process-free.
- Codex `0.152.1` accepts only `openai_responses`. Claude exposes no selectable
  Wire API. PATH-launched OpenCode uses its detected CLI version and may expose
  only the adapter/protocol pairs registered for the matching semantic-version
  descriptor. The OpenCode inline-provider contract currently supports
  `>=1.17.9, <2.0.0`; it was exercised against local OpenCode `1.18.11`.
- A descriptor's `model_interfaces` must list exactly the wire protocols the
  installed Agent was observed to speak, because that list is the only thing
  that makes a protocol selectable and it also gates binding validation. The
  observed API-key-expressible surface is:
  `claude` = Anthropic Messages only (its Bedrock and Vertex routes authenticate
  through AWS SigV4 / Google ADC, which `ModelProviderProfile` secrets cannot
  carry, so they must stay unlisted rather than selectable-but-unusable);
  `codex` = Responses only; `opencode` = Responses, Chat Completions, Anthropic
  Messages, Google Generative AI, Google Vertex, Bedrock Converse;
  `gemini` and `antigravity` = Google Generative AI plus Google Vertex;
  `kimi` = Chat Completions, Responses, Anthropic Messages, Google Generative AI;
  `pi` = those four plus Google Vertex and Bedrock Converse; `copilot` = Chat
  Completions, Responses, Anthropic Messages; `grok` = Chat Completions,
  Responses, Anthropic Messages; `hermes` = Chat Completions, Responses,
  Anthropic Messages, Bedrock Converse; `deepseek-harness` = Chat Completions,
  Responses, Anthropic Messages; `zcode` = Chat Completions, Anthropic Messages;
  `codebuddy-code` = Chat Completions; `cline` = Chat Completions, Responses.
- Cline CLI selects its provider, wire protocol, and Model catalogue through one
  provider id, and it rejects a caller-supplied base URL for every id except its
  OpenAI-shaped pair (`openai-compatible` = Chat Completions,
  `openai-native` = Responses). Vibex therefore derives the id from the Model's
  wire protocol instead of offering the id list, and projects
  `CLINE_PROVIDER` / `CLINE_API_KEY` / `CLINE_MODEL` alongside
  `<CLINE_DATA_DIR>/settings/providers.json`.
- Cline owns that catalogue: the selectable ids are whatever the installed
  bridge advertises for the chosen provider id, and an id outside it is silently
  replaced rather than rejected. Discovery therefore launches the Agent with
  `agent_owns_model_catalog` + `discover_runtime_model_catalog` instead of
  calling a Provider model-list endpoint, and the provider form renders the
  result as a closed choice list. The probe passes a placeholder key because the
  bridge only requires that some key is present; no Provider is contacted and no
  real Secret is read.
- Google Vertex is a distinct wire protocol rather than a `google_generative_ai`
  endpoint, because the Agents that speak both read a different origin variable
  per protocol (`GOOGLE_GEMINI_BASE_URL` vs `GOOGLE_VERTEX_BASE_URL`) and the
  SDK appends a different route (`/v1beta/models/...` vs
  `/v1beta1/publishers/google/models/...`). Writing the first-party variable for
  a Vertex Model leaves the Agent silently on the wrong route.
- An Agent that selects its protocol through an environment switch rather than
  the endpoint must have that switch projected from the selected Model:
  Copilot CLI's `COPILOT_PROVIDER_TYPE` / `COPILOT_PROVIDER_WIRE_API`, grok's
  per-model `api_backend`, Kimi Code CLI's `providers.<id>.type`, and pi's
  `models.json` `providers.<id>.api`. Projecting only the base URL and key
  leaves each of them on its own default protocol.
- `AgentCredential` is a discriminated union covering API key, OAuth, AWS, GCP,
  Azure, Snowflake, local, and managed-subscription credentials. Ordinary
  records contain references and status only; plaintext values are resolved
  immediately before process preparation or an explicit auth operation.
- Planning is deterministic and contains no plaintext Secret. Resolution may
  produce child-process Secret env and code-owned JSON/TOML/YAML overlays, but
  the resolved wrapper's `Debug` output, preview, errors, Remote DTOs, and
  fingerprints remain redacted.
- OpenCode overlay fields that are optional in its native schema must be
  omitted when unavailable, not serialized as JSON `null`. In particular, a
  configured model without a display name is emitted as an empty model object;
  OpenCode accepts `name: string | undefined` and rejects `name: null` before
  the ACP handshake.
- The OpenCode inline-provider overlay also injects one Vibex-managed primary
  agent, `vibex-auto`, because `opencode acp` advertises every primary agent as
  an ACP session mode. That is the only config-only route to an auto-accept
  choice in Vibex's mode selector, since `opencode acp` rejects the TUI's
  `--auto` flag. The agent allows `edit`, `bash`, `webfetch`, `websearch`, and
  `external_directory`. `external_directory` must be listed explicitly because
  it defaults to `ask`, and omitting it makes every workspace-external read — a
  user config file, a sibling checkout — still prompt inside an "auto" mode.
  `read` and `doom_loop` are deliberately left unset so the built-in `.env`
  rules and the repeated-tool-call guard keep asking. OpenCode merges config
  sources, so the agent is added alongside — never in place of — the user's own
  agents. Agent rules outrank global rules, so selecting the mode overrides the
  user's `ask`/`deny` rules for the listed permissions, which is a deliberate
  divergence from `--auto`'s respect for explicit denies.
- Product state uses `provider_model_id` as the canonical model identity. The
  projection engine is the only owner of configured product-model to
  Agent-runtime-model translation. For OpenCode it qualifies the model with
  the generated provider id selected by that model's Wire API; Responses,
  Chat Completions, Anthropic Messages, Google Generative AI, and AWS Bedrock
  Converse therefore use their exact `provider/model` runtime namespaces.
- The legacy `ProviderProfile` compatibility mirror maps a Claude product model
  with a standalone `default`, `opus`, `sonnet`, or `haiku` family token to that
  Claude ACP model alias while preserving the full `provider_model_id` as the
  product identity. Other Claude model ids pass through unchanged. The
  idempotent startup backfill repairs older mirrored rows that incorrectly used
  the full Provider model id as the Claude Agent model id.
- An OpenCode model with no explicit Wire API inherits the legacy `wireApi`
  option when present (covering all six direct protocols: Responses, Chat
  Completions, Anthropic Messages, Google Generative AI, Google Vertex, and AWS
  Bedrock Converse). Otherwise, exactly one non-empty protocol-specific URL
  override defines the inherited protocol; zero or multiple overrides retain
  the backwards-compatible Responses default. Startup backfill repairs the
  mirrored Wire protocol and SDK adapter, so a non-Responses profile cannot
  launch as `@ai-sdk/openai` or select the wrong OpenCode provider namespace.
- OpenCode projects explicitly declared `capabilities.reasoning_efforts` into
  `provider.<id>.models.<model>.variants` using the target AI SDK adapter's
  option shape: `@ai-sdk/openai` (`reasoningEffort`, plus `reasoningSummary` and
  `include` on enabled levels), `@ai-sdk/openai-compatible` (`reasoningEffort`),
  `@ai-sdk/anthropic` (`thinking.type = "disabled"` when off, `thinking.type =
  "enabled"` + `budgetTokens` for numeric wire budgets, or `thinking.type =
  "adaptive"` + `display = "summarized"` + `effort` for symbolic levels),
  `@ai-sdk/google` / `@ai-sdk/google-vertex` (`thinkingConfig.thinkingBudget`
  for numeric wire budgets, `thinkingConfig: { includeThoughts: false }` for
  non-numeric disabled spellings so Gemini 4+ models that reject `thinkingBudget`
  do not return HTTP 400, and `thinkingConfig.thinkingLevel` for symbolic
  levels), and `@ai-sdk/amazon-bedrock` (`reasoningConfig`). A valueless `off`
  maps to `{}`. When `capabilities.reasoning == Some(false)`, OpenCode emits
  `reasoning: false` alongside `variants: {}` so OpenCode 2.x does not derive
  default effort variants; when `reasoning_efforts` is unset and `reasoning` is
  not `false`, `variants` stays omitted.
- OpenCode protocol projection must translate Vibex endpoint semantics into the
  selected AI SDK adapter's base-URL semantics. `@ai-sdk/anthropic` expects the
  versioned API root and appends `/messages`; a provider root therefore projects
  with `/v1`, an existing `/v1` remains unchanged, and a full `/v1/messages`
  endpoint is reduced to `/v1`. Other Wire APIs retain their own endpoint form.
  Passing a bare Anthropic provider root through unchanged can return an HTML
  website from `/messages`, which OpenCode may report as a zero-token empty turn.
- OpenCode model qualification is idempotent. A historical or imported
  `agent_model_id` that already starts with the generated provider id is used
  once, never expanded to `provider/provider/model` in either the overlay or
  ACP requests.
- Each ACP process snapshots the exact configured product/runtime model-id
  pairs from the same projection used to launch it. Outbound ACP model fields
  use the runtime id; inbound session creation, discovery, config updates, and
  mutation responses are normalized back to the product id before comparison,
  event publication, or SQLite persistence. Unknown ids pass through unchanged
  instead of being heuristically stripped.
- A runtime id that maps to multiple configured product ids is ambiguous and
  fails process preparation with `acp_model_id_projection_ambiguous`; the
  runtime must not guess which durable identity to store.
- Managed overlays live only under the Vibex private runtime root, use atomic
  owner-only writes, and reject absolute/parent traversal, symlink escape, and
  arbitrary catalog templates.
- Updating shared Provider or Runtime data recomputes each affected plan. Only a
  binding whose effective process fingerprint changed becomes
  `stale_restart_required`; saving never stops an active process or advances a
  runtime generation.
- A shared Provider is one recorded catalogue with one launch row per bound
  Agent, and `model_provider_profiles.legacy_provider_profile_id` is `UNIQUE`, so
  it names at most one of those rows. Any mutation on the Providers page
  therefore fans out through `agent_model_provider_bindings_v2`, not through
  that pointer: every binding's `configured_models`, every launch row's
  `configured_models` + ACP `models` (inside `acp.config.v1`), and each runtime
  Profile's `models` are rebuilt from the record. Missing the binding loop is
  what made a Model added on the Providers page appear for the Agent the record
  was derived from and for nobody else.
- Each Agent's copy of the catalogue is that record filtered by the protocols
  the Agent declares (`model_interfaces`), so it is a *view*, not a second
  authority. When a shared Model declares `metadata["wireApi"]` and the target
  Agent speaks that protocol, that declaration takes precedence on both initial
  binding (`bind_provider_to_agent`) and fan-out sync
  (`sync_shared_provider_to_bindings`) so shared protocol edits reach bound
  multi-protocol Agents immediately. When a Model's declared `wireApi` is not
  spoken by the target Agent (for example, multi-protocol presets such as
  OpenCode Go stamp Chat Completions onto shared models that Claude calls over
  Anthropic Messages), initial binding falls back to the Agent's chosen endpoint
  protocol, and fan-out sync preserves an existing valid `previous_wire` on that
  row while the Provider still publishes it; a newly added Model with no
  `previous_wire` and an unsupported declaration is omitted by the interface
  filter, and undeclared Models fall back to the row's current `wireApi` pin
  after `sync_protocol_pins`. A v1 edit that reaches `merge_into_shared`
  therefore merges — new Models and per-Model label/capability/visibility — and
  never prunes. Writing the narrower view back wholesale is what deleted Models
  the other Agents could still reach. Deleting a Model is the Providers page's
  job, where the full catalogue is the input.
- The projection keeps the Agent-owned half of a launch row: `wireApi` pin
  (unless the shared Provider no longer publishes it), `protocolBaseUrl.<id>`
  entries (synced from shared endpoints), the ACP command/args/env, import
  markers, `account_alias`, `reasoning_effort`, `sandbox/network/permission`
  defaults and `projection_overrides`. `provider_secret_references.secret_ref_id`
  is a global primary key, so every bound Agent gets its own id per Key —
  sharing one would let the second Agent's insert take the first Agent's Secret
  away. The link across rows is `lookup_key`, and ids are reused by it so
  `launch_revision` stays put when nothing changed.
- The hidden `vibex.internal.profileRole = model_gateway` row is *not* projected
  from the upstream record: its Model ids are the listener's
  `group/<route>/<model>` names, written by `attach_gateway_to_agents` /
  `refresh_gateway_profiles`. A shared Provider edit still changes which route
  groups resolve, so every native `NativeBackend` write path that touches shared
  Provider Models or Keys calls `refresh_gateway_catalog` after the facade call.
  A paired client's write reaches the same `ProviderConfigService` through the
  remote dispatcher and publishes the same `ProviderConfigChanged` events, but
  it does not run that republication: it has the database, not the listener's
  address. The desktop runtime republishes on the next route or gateway write.
- `ProviderConfigChanged` is published per launch row, so a paired client's
  write must go through the runtime-owned `ProviderConfigService` — the one
  carrying the profile-change listeners — rather than a fresh instance opened on
  the same path. Without `.with_provider_config_service(...)` the write landed in
  SQLite and published nothing, leaving this machine's pages on the old list.
- `NativeBackend` may expose the typed entity CRUD, preview, capability, and
  explicit Secret mutation methods. `WebRemoteBackend` exposes only bounded
  capability and redacted preview; raw entities and Secret mutation fail with a
  stable private-boundary error.
- The legacy `ProviderProfile` facade mirrors successful create/update/delete
  operations into the three new records during the compatibility window.
  Native import remains read-only unless the separate confirmed export flow is
  used.

### 4. Validation & Error Matrix

- Codex Chat at create, update, legacy TOML, binding validation, or projection ->
  `agent_model_interface_unsupported`.
- Unknown/manual/out-of-range identity -> conservative resolution with
  `agent_projection_version_mismatch` or
  `agent_projection_version_untrusted`; no Secret projection.
- Binding references another Agent/runtime/provider or an unavailable model ->
  `agent_projection_input_mismatch`,
  `agent_model_provider_binding_agent_mismatch`, or
  `agent_projection_default_model_binding_invalid`.
- Descriptor requests a credential kind not present in its capability ->
  `agent_projection_credential_kind_unsupported`.
- Required Secret reference/value is unavailable ->
  `agent_projection_secret_reference_missing` or
  `agent_projection_secret_missing`; do not mutate current runtime state.
- Unsafe overlay root/path/symlink -> `agent_projection_runtime_directory_invalid`,
  `agent_projection_overlay_path_unsafe`, or
  `agent_projection_overlay_symlink_rejected`.
- Stale revision on any of the three entities -> the matching
  `*_revision_conflict`; never overwrite a newer record.
- Remote raw entity query or Secret mutation -> the matching
  `remote_*_private` / `remote_provider_secret_mutation_unavailable` error.

### 5. Good/Base/Bad Cases

- Good: one Provider profile binds to Claude and Codex; changing an endpoint
  stales only bindings whose effective projection uses that endpoint.
- Good: an API key is stored in approved Secret storage, resolved at ACP spawn,
  and absent from SQLite, preview JSON, `Debug`, Remote, timeline, and switch
  records.
- Good: user-installed OpenCode `1.18.11` is detected from PATH, matches the
  supported `1.x` descriptor, and exposes Endpoint, API Key, Model, and Wire API
  controls without pinning the user's CLI patch/minor version.
- Good: an OpenCode model with no display name projects as `"model-id": {}` and
  the resulting inline configuration reaches the ACP initialize handshake.
- Good: an Anthropic-compatible Provider root such as `https://gateway.example`
  projects to OpenCode as `baseURL = https://gateway.example/v1`, so the AI SDK
  sends the model request to `/v1/messages`.
- Base: an unknown catalog Agent receives an explicit unverified capability and
  no fake API-key form or managed overlay.
- Base: a future OpenCode `2.x` remains conservative until that breaking major
  version is explicitly verified and assigned a compatible descriptor.
- Bad: infer provider projection support from installability or ACP readiness.
- Bad: serialize a missing optional OpenCode model name as `"name": null`; the
  CLI rejects the entire inline configuration before provider or model access
  can be tested.
- Bad: place one global `wire_api` on the Provider or inject the same env keys
  into every Agent.
- Bad: write `~/.codex`, `~/.claude`, or another user Agent home as the normal
  projection path.

### 6. Tests Required

- Core tests assert exact-over-range resolution, detected OpenCode range
  matching, descriptor uniqueness,
  conservative unknown/manual behavior, all eight credential variants, and
  Codex Responses-only model binding.
- Database tests assert v37 idempotent migration/backfill, three-entity CRUD and
  revision CAS, legacy id preservation, Claude legacy model alias repair,
  OpenCode inherited-protocol repair, and one Provider bound to two runtimes.
- Config-switch tests assert deterministic env/JSON/TOML/YAML projection,
  private permissions, path/symlink rejection, late Secret resolution,
  redacted `Debug`/preview, selective stale propagation, and omission of an
  absent OpenCode model display name without losing a configured name. They
  also assert exact OpenCode runtime ids for all five Wire APIs and idempotent
  handling of already-qualified model ids. Anthropic cases assert root, existing
  `/v1`, nested root, and full `/v1/messages` inputs all produce the exact AI SDK
  API root.
- ACP tests assert Claude/Codex/OpenCode parity, prepare-failure fencing, and
  Profile-save stale marking without process termination. The OpenCode
  regression must exercise a qualified runtime catalog, send the qualified id
  through `session/set_model`, normalize responses back to the product id, and
  prove the durable runtime config remains converged.
- Backend/Remote/UI tests assert version-matched capability pass-through,
  OpenCode API-key surface selection, redacted preview, private entity/Secret
  rejection, draft preservation, eight credential surfaces, and Codex Chat
  rejection.
- Run `cargo fmt --all --check`, affected crate tests,
  `cargo check --workspace --all-targets --locked`, workspace Clippy with
  `-D warnings`, and `git diff --check`.

### 7. Wrong vs Correct

#### Wrong

```rust
let key = resolve_secret(&profile)?;
let config = format!("api_key = {key}");
write_user_agent_home(config)?;
```

This resolves too early, builds an untyped Secret-bearing string, and writes a
user-owned Agent home.

#### Correct

```rust
let plan = AgentProviderProjectionEngine::plan(
    provider,
    runtime,
    binding,
    descriptor,
    workspace_key,
)?; // references and safe metadata only
let resolved = AgentProviderProjectionEngine::resolve_and_materialize(
    &plan,
    vibex_private_runtime_root,
    workspace_key,
)?;
spawn_acp_child(resolved.child_environment())?;
```

Only the authoritative runtime resolves the Secret, and every file target is a
validated code-owned overlay under the private runtime root.

## Scenario: Minimum-Version Catalog Agent Runtime Projection

### 1. Scope / Trigger

- Trigger: Config Center creates or updates an ACP Provider Profile for one of
  these 17 catalog Agents: `copilot`, `codewhale`, `crow-cli`,
  `deepseek-harness`, `dirac`, `factory-droid`, `goose`, `grok`, `hermes`,
  `kilo`, `kimi`, `mistral-vibe`, `poolside`, `pi`, `qwen-code`, `stakpak`, or
  `vtcode`.
- Trigger: an explicit Config Center refresh changes the detected Agent
  version, or a session/probe must start with the selected Profile's endpoint,
  API key, model, and Wire API.
- This path crosses catalog identity, legacy Profile compatibility records,
  typed projection, late Secret resolution, private overlay materialization,
  ACP process fingerprints, and restart-and-resume switching.

### 2. Signatures

```text
ProviderConfigService::refresh_detected_agent_versions() -> VibexResult<usize>
ProviderConfigService::refresh_agent_snapshot(AgentRefreshSnapshotRequest)
  -> VibexResult<AgentRefreshSnapshotResponse>
ProviderConfigService::sync_legacy_projection(connection, profile)
  -> VibexResult<()>

AgentProviderProjectionEngine::plan(provider, runtime, binding, descriptor, workspace_key)
  -> VibexResult<AgentProviderProjectionPlan>
AgentProviderProjectionEngine::non_secret_environment_for_plan(plan, runtime_root, workspace_key)
  -> VibexResult<BTreeMap<String, String>>
AgentProviderProjectionEngine::process_args_for_plan(plan, runtime_root, workspace_key)
  -> VibexResult<Vec<String>>
AgentProviderProjectionEngine::resolve_and_materialize(plan, runtime_root, workspace_key)
  -> VibexResult<ResolvedAgentProviderProjection>

AgentProviderProjectionPlan {
  non_secret_env,
  secret_env: ProjectionSecretEnvReference[],
  overlay_files: ManagedProjectionOverlay[],
  runtime_home_env_key?,
  process_args, // `{projectionRoot}` templates
  effective_model,
  switch_behavior,
  fingerprint
}
ResolvedAgentProviderProjection {
  non_secret_env,
  secret_env,
  overlay_root,
  overlay_files,
  process_args, // materialized absolute private paths
  effective_model,
  fingerprint
}
```

### 3. Contracts

- The 17 descriptors accept their researched compatibility floors and later
  semantic versions: Copilot `>=1.0.78`, CodeWhale `>=0.8.55`, crow-cli
  `>=0.1.23`, DeepSeek Harness ACP `>=0.4.32`, Dirac `>=0.4.1`, Factory Droid
  `>=0.153.1`, Goose `>=1.33.1`,
  Grok `>=1.0.8`, Hermes `>=0.19.0`, Kilo
  `>=7.2.40`, Kimi `>=1.49.0`, Mistral Vibe `>=2.9.3`, Poolside `>=1.0.0`,
  Pi `>=0.0.33`, Qwen Code `>=0.18.4`, Stakpak `>=0.3.80`, and VT Code
  `>=0.96.14`. Older, missing, manual, or non-semantic versions never inherit
  these schemas.
- The catalog version is the pin — the release Vibex verifies, installs, and
  rolls back to — and the compatibility floor is a separate statement. They
  are the same value unless the entry declares `compatible_version`, or, for a
  builtin, unless the projection gates on its own version-requirement constant.
  Bumping the pin alone must not raise the floor: an already-installed runtime
  below the pin but at or above the floor keeps the typed projection instead of
  collapsing to the conservative surface with
  `agent_projection_version_mismatch`. Two kinds of Agent sit above their floor:
  - Agents whose newer release changed a wire detail, where Vibex answers the
    older spelling with a read-back shim, or whose newer release added a
    capability that only the newer runtime can serve. DeepSeek Harness is the
    reference: the pin is `0.4.43` while the floor stays `0.4.32`. `0.4.33`
    introduced the `route::model` qualification, which Vibex answers with a
    read-back alias; `0.4.35` moved the bundled Harness runtime to `0.1.7`,
    whose route registration Vibex answers by projecting the cordis home patch
    beside `settings.yaml`; and `0.4.36`/`0.4.37` moved it to `0.2.0`, whose
    new protocols and negotiated fork surface are gated per release
    (`DEEPSEEK_HARNESS_MISTRAL_WIRE_SINCE`,
    `DEEPSEEK_HARNESS_MODEL_SUBSTITUTION_SINCE`,
    `DEEPSEEK_HARNESS_SESSION_FORK_SINCE`) rather than by raising the floor.
    An installed `0.4.32` keeps the typed projection: the newer capability is
    withheld, the release is not.
  - Agents whose pin moved forward on a review that found no change to the
    projection contract: CodeBuddy `2.187.0` over `>=2.109.0`, Copilot `1.0.115`
    over `>=1.0.78`, Gemini `0.71.1` over `>=0.47.0`, Grok `1.0.93` over
    `>=1.0.8`, Pi `0.0.35` over `>=0.0.33`, Cline `3.0.75` over `3.0.29`,
    OpenCode `2.4.1` over `>=1.17.9`, Antigravity `1.5.2` over `1.0.0`, Kimi
    `2.8.0` over `2.2.0`, and
    Claude Code, whose adapter pin is `0.112.0` while
    `CLAUDE_CONFIG_ALIAS_VERSION_REQUIREMENT` stays `>=0.71.0` because the alias
    contract resolves the same `model` values in both releases. The older
    release is still projected, so the floor stays where the contract was last
    verified.
  - Cline's floor is the one entry that must be declared explicitly. Its
    `ReplaceableProvider` shape would otherwise derive `>=3.0.75` from the pin,
    turning every not-yet-upgraded runtime into the conservative surface with
    `agent_projection_version_mismatch`. The 3.0.49+ model-catalogue rule is
    answered at runtime instead: `CLINE_MODEL` stays only the process-start
    hint, the ACP `model` config option remains the authority, and the
    attachment now reports a substituted `currentModelId` as a warning once.
  - Codex, whose identity is composite. `codex-acp` moves to `2.12.0` and its
    managed runtime to `@openai/codex` `0.171.0`, which is what 2.12.0 declares
    (`^0.171.0`) rather than the `^0.165.0` its predecessor declared. `^0.171.0`
    is a 0.x caret range, so it stops below `0.172.0`; the newest Codex release
    (`0.172.0`) is outside the Adapter's own declaration and npm would install
    a `0.171.x` build anyway. The quirk, the config-option aliases and the
    event enricher are keyed on the exact identity
    `adapter=codex-acp@2.12.0;runtime=@openai/codex@0.171.0`, while
    `CODEX_COMPATIBLE_ADAPTER_VERSION_REQUIREMENT` stays `>=1.8.0`: a runtime
    that has not upgraded keeps the typed projection but stops inheriting the
    alias table, because that table is deliberately exact-identity only. Both
    versions live in `crates/agent-acp/src/registry.rs` and the identity string
    is derived from them rather than spelled out at a call site.
  - ZCode moves to `0.94.0` and its exact alias gate moves with it
    (`=0.94.0`). The mode catalogue gained `guarded` and stopped advertising
    `auto`, the bridge dual-emits turn state under `$/zcode/` and `_zcode/`,
    and `embeddedContext` turned on; the config option ids
    (`model`/`mode`/`thought`) did not move. The bridge now advertises
    `_session/steering` in its `initialize` result (`_meta.steering.supported`,
    with `now`/`next` timings), so the extension Vibex already implements
    reaches ZCode without a dialect entry; the answers it can return are
    `injected`, `queued` and `promptRequired`. `ZCODE_CREDENTIAL_SECRET` joins
    the scrub list because the encrypted credential store is keyed by it, and
    `zcode-credentials` answers `{}` or an error instead of `-32601`, so it
    stays out of the host-browser table either way. 0.94.0 adds
    `session/edit_user_message` and `session/retry_turn`, gated at `initialize`
    by `agentCapabilities._meta.zcode.rewind`; Vibex does not call either, and
    a missing capability is the only signal they need, so the typed projection
    is unchanged. The encrypted store also gained the `enc:v2:os:` form, whose
    key lives in the OS keyring under service `ZCode Credential Encryption`;
    Vibex still only scrubs the env override and never reads that store.
  - DeepSeek Harness moves to `0.4.43`, which bundles Harness runtime
    `0.2.2-rc.5` (`0.4.42` split the standalone runtime out of the npm shell,
    which the bridge still resolves from its own `vendor/runtime.json`). `0.4.38` made the packaged runtime the only default and
    turned an explicit `DSH_PATH` into a semver-gated override that is
    *refused* rather than falling back, so the managed launch must leave
    `DSH_PATH` unset; 0.4.39 turned that exact list into an `engines.dsh`
    `>=0.1.7-rc.2` floor, which the unset launch also satisfies. Its
    auth-method list is derived from the client's declared capabilities and has
    to be re-read per `initialize`. `0.4.40` moved `ask_user_question` fully
    onto generic form elicitation, whose skippable questions now validate
    instead of carrying a `minItems` no answer can satisfy; `0.4.41` adds
    `session/close` and honors `additionalDirectories`, both of which Vibex
    already drives only when the Agent advertises them, and `0.4.41` forwards
    tool presenter locations and diffs, which the tool-call path already reads.
  - Hermes stays at `0.19.0` because that is the last release on PyPI. Upstream
    ships 0.22.x only as GitHub source tags with no wheel or sdist, so the uvx
    channel cannot reach it; the pin is explicit instead of a "latest" lookup
    that would silently keep returning 0.19.0. Moving to 0.22 needs a VCS or
    installer distribution and is a separate change.
  - Pi's *runtime* is pinned rather than floated. `pi-acp@0.0.35` requires pi
    `>=0.81.0`, and the 1.x line has already changed provider wire defaults, so
    the managed companion installs `@earendil-works/pi-coding-agent@1.3.0`
    instead of resolving npm `latest` on every check.
  - Cursor's version string is compared by its release triple. The Registry
    names `2026.11.22` while the artifact is `2026.11.22-e9042b2`, and `semver`
    parses that suffix as a pre-release that sorts *below* the base — so a real
    build would look older than itself and either be rejected as a downgrade or
    never seen as an update. A trailing hex build id is read as metadata.
- A pin stays behind its Agent's newest release when the release changes a
  contract Vibex has to implement, not when it only changes a version string.
  The held pins and their reasons:
  - Cline — from 3.0.49 `resolveDefaultModelId(provider, CLINE_MODEL,
    catalogue)` replaces an id outside the selected provider's catalogue with
    that provider's default instead of using it verbatim. This still needs no
    pre-validation, because the catalogue only exists inside a running Agent.
    `CLINE_MODEL` is the process-start hint; the ACP `model` config option is
    the authority, and a substitution is now surfaced as one warning rather
    than silently running a different Model.
  - Cursor — the 2026.11.22 build has a resolvable artifact and the same
    `cursor/*` ACP extension surface 2026.10.22 shipped
    (`cursor/ask_question`, `cursor/create_plan`, `subagents`), even though
    Cursor publishes no note for that exact build. Both blocking methods are
    bridged onto the elicitation surface: replying `method-not-found` fails
    Cursor's tool call instead of degrading.
  - Kimi, which is not a pin bump but a move to a different product. Moonshot
    archived the Python `kimi-cli` line — 1.51.0 marked it end-of-life and
    1.52.0 turned its entry point into a deprecation gate that prints a
    migration notice and exits 0 without ever speaking ACP — and the successor
    is the npm package `@moonshot-ai/kimi-code`. The launch shape survives
    (`kimi acp`) and so does the `config.toml` provider/model table, but the
    state root moves from `KIMI_SHARE_DIR`/`~/.kimi` to
    `KIMI_CODE_HOME`/`~/.kimi-code`, and two provider types are respelled:
    `openai_legacy` becomes `openai` and `google_genai` becomes `google-genai`.
    The successor drops an entry whose type is outside its accepted set rather
    than translating it, so the old spelling silently loses the provider. No
    compatibility floor is declared, deliberately: the projection now writes the
    successor's vocabulary, and the archived CLI cannot read it, so advertising
    the floor would promise a credential and model surface that does not work.
    The managed install resolves the successor's npm channel directly, because
    the ACP Registry entry named `kimi` still points at the archived line.
  - DeepSeek Harness did move, and the move was in the bundled runtime rather
    than the adapter's own reader. Reading the bundles suggested 0.4.35 turned
    `settings.yaml` into a one-shot import renamed on read; running the
    published adapter disproved that — an invalid `settings.yaml` still makes it
    refuse to start with a `YAMLParseError`, and a full `initialize` neither
    renames the file nor writes a `profiles/` tree. But the runtime moved from
    `0.1.5` to `0.1.7`, which removed `@deepseek-ai/dsh-settings-file`: the
    `acp` route a Vibex projection writes into `settings.yaml` is no longer
    registered, so the adapter's `effortCatalog` cannot resolve
    `acp::<model>`, drops the `effort` ACP control, and a remembered
    `reasoningEffort: max` then resolves as `reasoning_effort_unavailable`. The
    adapter composes `$DSH_HOME/cordis.patch.yml` into its cordis entry list in
    both runtime versions, so the projection writes the route there as well.
    What also moved — Messages-only, a smaller default catalogue — applies to
    the official `deepseek-official` route, which a projected route does not
    use. `0.4.36` then moved the runtime to `0.2.0`: token deltas left the
    durable log for the `agent/assistant-stream` live channel, an unavailable
    Model started being substituted instead of sent verbatim, the question tool
    started arriving as form elicitation, and `mistral-conversations` joined the
    pi-ai compat gate. `0.4.37` added `session/fork` with the inclusive
    `jetbrains.air.fork` cut. Each of those is answered per release rather than
    by the projection floor, which stays on `0.4.32` because the `route::model`
    read-back qualification it covers is byte-identical through `0.4.43`.
  - Antigravity moved to `1.5.2` on Registry metadata alone: Google publishes
    no changelog for the ACP server, but the Registry's daily protocol probes
    report an identical ACP surface at 1.0.0, 1.1.1 and 1.2.1, and 1.5.2 keeps
    the same entry point, the same Linux `--uid=` argument and the same two
    archive members. The compatibility floor stays on 1.0.0 because the
    handshake, not the archive, is what the floor describes.
- `claude-agent-acp` 0.112.0 also carries the *idle compaction* `0.101.0`
  introduced: with a context of at least 200k tokens, a Provider that reported a 1-hour prompt-cache TTL, and
  about 54 minutes of idle time, the Adapter runs `/compact` on its own. It
  arrives as an ordinary turn on the same session with no client request
  behind it, and the Adapter's own `/compact` command and `DISABLE_AUTO_COMPACT`
  / `DISABLE_COMPACT` settings remain the way to steer it. The typed projection
  needs no change: a provider profile that resolves to a third-party gateway
  never reports the 1-hour TTL, so the timer never arms there.
- `_session/steering` answers more than `injected` / `promptRequired` on the
  pinned Adapters: ZCode 0.82.x answers `queued` when the running turn cannot
  take live injection, and both codex-acp and claude-agent-acp answer
  `startedNewTurn` when their liveness check loses the race and they start the
  turn themselves. All three mean the Agent owns the text, so the runtime maps
  them to `AcpSteerOutcome::Injected`; mapping them to `PromptRequired` would
  submit the same message twice.
- Codex's managed runtime pin follows what `codex-acp` declares, not the newest
  `@openai/codex`. `2.12.0` declares `^0.171.0`, a 0.x caret range that stops
  below `0.172.0`, so `0.171.0` is both the newest release inside that range and
  the pin; a newer runtime stays uninstallable through the managed path until
  the Adapter widens its declaration.
- Do not build a client for Gemini CLI's failure taxonomy. `MAX_TOKENS_EXCEEDED`,
  `SAFETY_BLOCKED`, `RECITATION_BLOCKED`, `OTHER_BLOCKED` and
  `THINKING_ONLY_RESPONSE` are internal stream-error classifications inside the
  CLI: they decide only that the turn ends gracefully instead of throwing, and
  the host receives `stopReason: end_turn` with a `_meta.quota` block carrying
  token counts. Nothing on the wire names the reason, so a `stopReason`-shaped
  decoder for them would never fire. The same applies to `NO_RESPONSE_TEXT`,
  `NO_FINISH_REASON`, `MALFORMED_FUNCTION_CALL` and `UNEXPECTED_TOOL_CALL`.
- Do not write a `subagentId` decoder for Copilot CLI. Its changelog says ACP
  clients "receive subagent IDs", but there is no ACP-level field: the string
  appears nowhere in the adapter's ACP region, and the official ACP schema has
  no such member. The identity reaches a client only through the raw-event
  passthrough `github.com/copilot/sessionEvent`, as that event's `agentId` or
  its deprecated `data.parentToolCallId`, and neither the notification's params
  shape nor a way to subscribe to it could be found — six plausible subscribe
  methods all answered `-32601`. Treat the capability as unavailable to a plain
  ACP client until that passthrough is documented.
- Streamed terminal output has two channels with opposite semantics, and a host
  that treats them alike corrupts the transcript. `_meta.terminal_output.data`
  is a delta: append it, never compare it against the previous text. The
  non-streaming fallback `content[0].content.text` is a full replacement
  rewritten on every frame, so it must replace. At settlement `rawOutput` still
  carries the whole output even when `terminal_output` carries only the tail,
  and a truncated stream makes that tail the entire text again — which is why
  `merge_tool_call_update` prefers `rawOutput` for the delta and treats the
  accumulated chunks as a fallback. Feeding the chunks through the
  prefix-comparison delta as if each were a growing total would report every
  chunk after the first as a replacement and drop what came before it.
- CodeBuddy's `multitask` switch needs no dedicated code, and adding some would
  duplicate a path that already works. It is an ordinary advertised
  config option — `{ "type": "boolean", "id": "multitask", "category":
  "_codebuddy.ai/multitask" }` — so `config_option_kind` reads it as
  `Boolean`, the runtime catalogue surfaces it as a Toggle, and
  `runtime_config_wire_value` sends a JSON boolean through the raw
  `session/set_config_option` envelope. That envelope exists precisely so a
  boolean is not coerced into the select builder's string. The id is not in
  `STRUCTURAL_KEYS`, so it is not filtered out of the catalogue either. The one
  thing never to do is pass `--multitask` or `--agent multitask` on the command
  line: the entry guard rejects the process outright when either meets `--acp`.
- `session/steer` is the second way to steer a turn, and the dialect table is
  what makes it safe to offer. It is neither ACP core nor namespaced with a
  leading underscore, so it travels the extension channel while looking like a
  core method, and no capability flag announces it. `session/steering` (the
  `_session/steering` extension) is tried first when negotiated; otherwise the
  bare method is sent **only** for an Agent the dialect table records as
  implementing it, because sending it to an Agent that does not turns an
  immediate local rejection into a round trip that waits out the prompt timeout
  on an adapter that accepts the request and never answers. The response still
  decides: `{"steered":true}` is `Injected`, `{"steered":false}` with any
  `reason` (`idle`, `stale`) is `PromptRequired`, and `-32601` maps back to
  `acp_steering_unsupported`.
- Cline delivers a generated image as an ordinary `agent_message_chunk` whose
  `content` is `{ "type": "image", "data": <base64>, "mimeType": ... }` — not a
  tool call and not a tool result — and falls back to a plain text placeholder
  `[Generated <modality>: <mediaType>]` when the media is not a base64 image.
  The text reader returns nothing for such a block, so the chunk used to vanish
  without a trace. It now emits an `ImageGeneration` event naming the media type,
  which is the most the host can honestly say about it: displaying the pixels
  needs somewhere to put them, and the two obvious places do not work.
  `generated_image_preview_source` resolves a reference through
  `generated_image_local_source`, which requires the path to start with the
  session's workspace root, so a private-root path renders nothing; and
  `raw_extension` truncates its blocks, so an inline `data:` URI cannot ride
  along either. Writing generated media into the user's workspace would work and
  is deliberately not done — it is a product decision about side effects in
  someone's repository, not a parsing one. Whoever makes that call should know
  the wire shape is already handled and only the destination is missing.
- DeepSeek Harness holds its model selection in `$DSH_HOME/acp-standalone-model.json`
  (`{"provider":"acp","model":"...","reasoningEffort":"..."}`), and reads
  `settings.yaml` only as a fallback for the model plus `permission.defaultPreset`.
  The `llm-pi-ai` provider route is consumed by the cordis entry list, which the
  adapter composes from its bundle patches plus the optional
  `$DSH_HOME/cordis.patch.yml` home patch; `settings.yaml` supplied that route
  only through `0.1.5`'s `dsh-settings-file`, which `0.1.7` removed. Settle the
  layer by running the Agent, not by reading bundles: with the route only in
  `settings.yaml`, 0.4.35 discovery logs
  `resolveModelInfo(acp::<model>) failed: no adapter registered for provider
  "acp"` and drops the `effort` option, while adding the same route as a
  `cordis.patch.yml` home patch restores `acp` and `off`/`high`/`max` in both
  0.4.33 and 0.4.35. The Adapter's `--help` also names
  `--provider`/`DSH_PROVIDER`, `--model`/`DSH_MODEL`, `--models`/`DSH_ACP_MODELS`,
  `--permission-mode`, and `--reasoning-effort`.
- Settle a question about a config file by running the Agent, not by reading its
  bundle: a parse error is a probe that costs one command. Corrupting
  `settings.yaml` and starting the published adapter produced an immediate
  `YAMLParseError` refusal, which proves the file is read every launch, while
  inspecting the same file after a full `initialize` showed it was neither
  renamed nor consumed. Both facts contradicted a careful reading of the
  shipped JavaScript. Reading is not consuming, though: 0.1.7 still parses the
  file for the standalone default and permission preset while deriving llm
  routes from the cordis home patch, so a `YAMLParseError` probe cannot prove
  that the route inside it is used. The adapter also documents its real projection surface in
  `--help` — `--provider`/`DSH_PROVIDER`, `--model`/`DSH_MODEL`,
  `--models`/`DSH_ACP_MODELS`, `--permission-mode`, `--reasoning-effort` — which
  is a faster route to a contract than any amount of bundle archaeology.
- Explicit refresh may run `<binary> --version` only for these trusted binary
  names: `copilot`, `codewhale`, `crow-cli`, `goose`, `grok`, `hermes`, `kilo`,
  `kimi`, `vibe-acp`, `pool`, `stakpak`, and `vtcode`. Dirac, Factory Droid,
  Pi, and Qwen Code derive the catalog version only when the
  complete `npx`/`uvx` command and argument vector exactly match the pinned
  catalog entry. Ordinary catalog reads remain process-free.
- The four environment projectors use these process contracts:

| Agent | Endpoint / Secret / Model | Additional selection or state |
| --- | --- | --- |
| Copilot | `COPILOT_PROVIDER_BASE_URL` / `COPILOT_PROVIDER_API_KEY` / `COPILOT_MODEL` | `COPILOT_HOME` points at the private projection root. |
| CodeWhale | `CODEWHALE_BASE_URL` / `OPENAI_API_KEY` / `CODEWHALE_MODEL` | `CODEWHALE_PROVIDER=openai`; `CODEWHALE_HOME` is private. |
| DeepSeek Harness | `DEEPSEEK_BASE_URL` / `DEEPSEEK_API_KEY` / `DSH_MODEL` | The ACP bridge documents all three launch variables; `DSH_HOME` keeps credentials and sessions in Vibex-owned state. The same Secret is also projected under the route-derived `<ROUTE_ID>_API_KEY` name the prompt-time gate reads. |
| Poolside | `POOLSIDE_STANDALONE_BASE_URL` / `POOLSIDE_API_KEY` / `POOLSIDE_STANDALONE_MODEL` | A trailing `/v1` is removed before launch. |

- The other 13 use code-owned typed overlays; serializers, relative paths,
  Secret environment keys, and selection controls are fixed in code:

| Agent | Overlay and Secret reference | Private selection boundary |
| --- | --- | --- |
| crow-cli | `config.yaml`, `${VIBEX_CROW_API_KEY}` | Append `--config-dir <projectionRoot>` after `acp`. |
| Dirac | `data/globalState.json`, child `OPENAI_API_KEY` | `DIRAC_DIR=<projectionRoot>`. |
| Factory Droid | `settings.json`, `${VIBEX_FACTORY_DROID_API_KEY}` | `FACTORY_HOME_OVERRIDE=<projectionRoot>`. |
| Goose | `config/custom_providers/vibex.json`, `VIBEX_GOOSE_API_KEY` by name | `GOOSE_PATH_ROOT`, `GOOSE_PROVIDER`, and `GOOSE_MODEL` select the injected entry. |
| Grok | `config.toml`, `env_key=VIBEX_GROK_API_KEY` | `GROK_HOME`; `[models].default` selects the injected model. |
| Hermes | `config.yaml`, `key_env=VIBEX_HERMES_API_KEY` | `HERMES_HOME=<projectionRoot>`. |
| Kilo | `kilo.json`, `{env:VIBEX_KILO_API_KEY}` | The same JSON is supplied through `KILO_CONFIG_CONTENT`. |
| Kimi | `config.toml` plus `credentials/kimi-code.json`, late-bound `VIBEX_KIMI_API_KEY` | `KIMI_SHARE_DIR=<projectionRoot>`; the private compatibility credential satisfies Kimi's pre-session login gate. |
| Mistral Vibe | `config.toml`, `api_key_env_var=VIBEX_MISTRAL_VIBE_API_KEY` | `VIBE_HOME=<projectionRoot>`. |
| Pi | `models.json`, `apiKey=$VIBEX_PI_API_KEY` | `PI_CODING_AGENT_DIR=<projectionRoot>`. |
| Qwen Code | `settings.json`, `envKey=VIBEX_QWEN_CODE_API_KEY` | `QWEN_HOME=<projectionRoot>`. |
| Stakpak | `stakpak.toml`, child `OPENAI_API_KEY` | Insert `--profile vibex --config <projectionRoot>/stakpak.toml` before root `acp`. |
| VT Code | `vtcode.toml`, `api_key_env=VIBEX_VTCODE_API_KEY` | `VTCODE_CONFIG_PATH` is the materialized file path. |

- Planned overlay content may contain only an environment-key reference, never
  the resolved API key. Secret lookup occurs once immediately before launch.
  Most Agents receive the value only in the child environment; formats that
  require an inline credential, including Kimi's private TOML and compatibility
  credential JSON, receive it only during owner-private materialization.
  Snapshots and fingerprints retain opaque Secret-reference versions, not values.
- Overlay roots are deterministic per binding and workspace, owner-only, and
  validated before atomic writes. Environment-only and inline projectors never
  write the user's Agent home. Agent-specific home variables and launch
  arguments point only at this root.
- Planning, process acquisition, and spawn use one projection identity.
  Materialized non-Secret env and process args enter the process snapshot;
  those exact args/env launch the child. Runtime Probe uses the same resolved
  child environment and argument-order helper as a real session.
- A Config Center version refresh re-synchronizes every non-local ACP Profile
  for that Agent before notifying Profile listeners. Profile endpoint, Secret
  reference, model, Wire API, overlay, home-key, or process-argument changes
  alter the fingerprint and mark the old process stale.
- All 17 descriptors use `RestartAndResume`. A save does not mutate or kill the
  current process in place; the switch coordinator prepares the new projection,
  restores the logical session when supported, commits the new binding, and
  then drains the old runtime.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Agent version is absent, manual, non-semantic, or below the catalog minimum | Conservative capability with `agent_projection_version_untrusted` or `agent_projection_version_mismatch`; inject nothing. |
| PATH binary basename is not the Agent's trusted name | Record `agent_version_probe_command_untrusted`; do not execute it or enable the projector. |
| Pinned `npx`/`uvx` command or any argument differs | Do not infer the catalog version; automatic projection remains closed. |
| Model Wire API is not in the descriptor's interface list | `agent_model_interface_unsupported`; preserve the current binding/process. |
| Required Secret reference or resolved value is missing | `agent_projection_secret_reference_missing` or `agent_projection_secret_missing`; do not spawn the target. |
| Legacy ACP Profile has no compatibility binding | `agent_projection_legacy_binding_missing`; retain the ordinary ACP Profile path without pretending projection succeeded. |
| Workspace key, overlay path, directory, or symlink is unsafe | The matching `agent_projection_workspace_key_invalid`, `agent_projection_overlay_path_unsafe`, `agent_projection_runtime_directory_invalid`, or `agent_projection_overlay_symlink_rejected` error. |
| Process snapshot fingerprint differs after a Profile/version refresh | Mark the process stale; new attachment returns `acp_process_config_stale` until restart-and-resume converges. |
| Crow or Stakpak projection args are already present | Keep one ordered copy; never duplicate config/profile flags. |

### 5. Good / Base / Bad Cases

- Good: Profile A and Profile B configure different endpoints, credentials, and
  models for Goose. Switching to B creates a new private overlay, sets
  `GOOSE_PROVIDER`/`GOOSE_MODEL` to B's generated entry, resumes the logical
  session on the new process, and leaves A's Secret out of B's child.
- Good: Grok registers a custom model and sets `[models].default` to that model;
  Crow and Stakpak probes receive the same materialized config arguments as
  real sessions.
- Base: Copilot or Poolside needs no config file. The process
  receives only its typed endpoint/key/model environment plus safe runtime
  metadata.
- Bad: apply a `1.33.1` Goose overlay to Goose `1.32.9`, a missing version, or
  a non-semantic version, or treat successful ACP `initialize` as proof that
  the endpoint was selected.
- Bad: register a Goose custom provider without selecting it, register a Grok
  custom model without `[models].default`, write an API key into an overlay, or
  materialize one set of args for the fingerprint and spawn another set.

### 6. Tests Required

- Core `catalog_projection_contracts_are_explicit_and_conservative` asserts all
  17 ids, catalog-derived `>=` semantic-version compatibility, typed
  provider/model boundaries, `VibexPrivate`, and `RestartAndResume`; the five
  blocked Agents remain conservative.
- DB `pinned_catalog_commands_supply_exact_versions_only_for_full_command_matches`
  asserts the four fixed-command identities and fail-closed mismatches.
- Config-switch
  `all_typed_catalog_projectors_map_provider_env_secret_model_and_private_state`
  parses every JSON/TOML/YAML overlay, checks all 17 endpoint/key/model
  projections, Goose/Grok selection, home paths, Crow/Stakpak args, fingerprint
  drift, and Secret redaction. It asserts the full projected Secret environment
  name list per Agent, so the DeepSeek Harness case must show both
  `DEEPSEEK_API_KEY` and the fixture's route-derived `MATRIX_PROVIDER_API_KEY`
  sharing one credential. Version-probe tests assert the 12 trusted system
  binary names.
- Config-switch
  `deepseek_harness_projects_the_route_derived_credential_name_beside_the_declared_one`
  pins the wrapper's name transform (including separator-run collapsing) and
  asserts the overlay keeps declaring `apiKeyEnv: DEEPSEEK_API_KEY` while the
  plan's Secret environment carries both names against one credential.
- ACP `projection_process_args_preserve_stakpak_root_argument_order` and
  `probe_process_args_use_materialized_probe_overlay_paths` assert real/probe
  argument parity, ordering, and deduplication. Process snapshot tests assert
  resolved Secret values never enter snapshots or diagnostics.
- Run `cargo fmt --all --check`, tests for `vibex-core`, `vibex-db`,
  `vibex-config-switch`, and `vibex-agent-acp`, scoped Clippy with
  `-D warnings`, `cargo check -p vibex-desktop --locked`, and
  `git diff --check` before commit.

### 7. Wrong vs Correct

#### Wrong

```rust
let snapshot = process_spawn_config_snapshot(profile, base_agent_args)?;
let projection = resolve_projection(profile)?;
spawn(base_agent_args, projection.child_environment())?;
```

This fingerprints the base command but launches a different process, and it
omits Crow/Stakpak config arguments from process acquisition.

#### Correct

```rust
let (key, materialized) = process_launch_materialization(
    profile_id,
    config,
    workspace,
    runtime_resources,
)?;
spawn_with_snapshot(
    key,
    materialized.snapshot.args.clone(),
    materialized.env_overlays,
)?;
```

One materialization supplies the process key, snapshot, ordered arguments, and
child environment. Profile switching therefore compares and launches the same
effective runtime configuration.

## Scenario: Agent Provider Runtime Verification Rollout

### 1. Scope / Trigger

- Trigger: adding or upgrading a catalog Agent descriptor, running an ACP
  provider probe, or deciding whether an existing binding may switch provider.
- The rollout manifest contains exactly four builtin and 33 catalog Agent ids.
  Catalog installability and provider verification remain separate claims.

### 2. Signatures

```text
agent_provider_rollout_manifest() -> VibexResult<Vec<AgentProviderRolloutManifestEntry>>
catalog_projection_descriptors() -> VibexResult<Vec<AgentProviderProjectionDescriptor>>
AgentProviderProjectionDescriptor::validate() -> VibexResult<()>
AgentRuntimeProbeService::{request, spawn, cancel, get, list}
effective_provider_fact(
  initialize, session, model_apply_response, projection,
  expected_provider_identities,
)
status_for_resolution(match_kind, descriptor) -> AgentModelProviderBindingStatus
apply_stale_state(binding, next_fingerprint, match_kind)
capture:agent-provider-runtime -> agent-provider-runtime-evidence.v1
check:agent-provider-runtime[:self-test]
```

### 3. Contracts

- `agent_provider_rollout_manifest()` is the checked source of truth for Agent,
  catalog version policy, descriptor identity, capability mode, credential/model
  shape, evidence state, smoke id, and any conservative diagnostic. Registry and
  catalog drift must fail tests instead of silently dropping an Agent.
- A descriptor with `Documented` evidence still requires a real runtime probe.
  An `Unverified` descriptor emits no automatic endpoint, Secret, model, overlay,
  or switch projection and carries a bounded diagnostic explaining the missing
  contract. Binary identity or ACP initialize alone never promotes it.
- A compatible runtime identity does not override conservative evidence. A
  binding resolved to `Unverified` stays
  `AgentModelProviderBindingStatus::Unverified`, stores no projection
  fingerprint, and cannot be changed to `Ready` by refresh/stale calculation.
  `Unsupported` follows the same rule with `Unsupported` status.
- GLM Agent `1.1.4` projects only the documented
  `ACP_GLM_BASE_URL`/`Z_AI_API_KEY`/`ACP_GLM_MODEL` environment contract.
  CodeBuddy `2.160.0` projects only
  `CODEBUDDY_BASE_URL`/`CODEBUDDY_API_KEY`/`CODEBUDDY_MODEL`. Both are
  process-scoped, restart-based, and remain `Documented` until a real smoke
  confirms the effective provider and model.
- A probe's requested timeout covers identity resolution, projection planning,
  process start, and ACP operations. Cleanup still runs after a terminal
  timeout/cancel decision and must terminate the probe process and remove its
  private root. Cancellation is observed while starting the process as well as
  between stages.
- Before spawn, remove every inherited/projected, case-insensitive occurrence of `HOME`,
  `USERPROFILE`, XDG config/data/state/cache homes, and `CODEX_HOME`, then append
  exactly one probe-owned value for each. Duplicate keys must not allow a later
  value to escape the isolated root.
- `SessionResume` evidence requires an actual successful negotiated
  `session/resume` or `session/load` request against the probe session. An
  advertised capability alone is not evidence; method-not-found is
  `Unsupported`, other request failures are `Failed`, and invalid restore
  responses are `Failed`.
- Provider verification requires an exact or semantic-version-range descriptor
  match, a safe projection fingerprint, passed binary/ACP/auth/session/model/
  provider facts, and passed redaction. A range match must include a detected
  semantic Agent version. Live switching additionally requires
  `LiveSessionConfig`, a passed switch compatibility fact, and proof that failed
  target preparation preserved the source.
- Effective-provider proof compares the runtime's explicit endpoint/provider
  observation with the safe normalized endpoint origins from the selected
  projection preview. The observed origin and exact target model must both
  match. A provider string with no planned safe identity, or the same model name
  served by a different origin, remains blocked.
- The checked evidence capture includes all 34 entries, hashes every bound
  implementation surface, scans forbidden Secret/native/path fields, and rejects
  binary-only or false live-switch claims. Missing accounts, licenses, cloud
  projects, or local model assets produce `blocked/not_run`; they never count as
  a passing real smoke.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Missing/duplicate Agent, descriptor, or Adapter identity | `agent_rollout_manifest_*` error; gate fails. |
| `Unverified` entry has a runtime home, credential/model interface, missing diagnostic, or non-Unverified switch | `agent_rollout_manifest_conservative_shape_invalid`. |
| Any descriptor control or evidence is `Unverified` without the complete fail-closed shape | `agent_projection_unverified_contract_incomplete`. |
| `Unverified`/`Unsupported` binding is created or refreshed | Keep matching conservative status and `projection_fingerprint = None`. |
| Probe timeout or cancel during spawn/ACP work | Terminal typed status, process shutdown, private-root cleanup. |
| Restore operation returns method-not-found | `SessionResume = Unsupported`; load may be tried only when negotiated. |
| Restore response is non-object, has a non-string id, or echoes another session id | `SessionResume = Failed`; never promote resume compatibility. |
| Binary/handshake succeeds without effective provider/model proof | Provider verification remains false. |
| Runtime reports another endpoint while the target model name matches | `effective_provider_mismatch`; provider verification remains blocked. |
| Projection has no safe expected endpoint identity | `effective_provider_not_confirmed`; never infer identity from the model name. |
| Operator credentials/assets are absent | Evidence is `blocked/not_run`, never a passed real smoke. |

### 5. Good/Base/Bad Cases

- Good: a Goose `>=1.33.1` runtime receives only its documented projection,
  the isolated probe confirms the planned safe origin plus exact model, and
  evidence remains scoped to the matching descriptor and runtime version.
- Good: an exact Cline descriptor without a typed projector remains
  `Unverified`, has no runtime home/fingerprint, and returns its stable
  capability diagnostic.
- Base: a licensed Agent is unavailable on the capture machine; the manifest
  and contract gate pass while the real smoke remains explicitly blocked.
- Bad: mark a descriptor `Ready` merely because version matching or ACP
  initialize succeeded, or retain a prior fingerprint for an `Unverified`
  binding.
- Bad: accept Profile B because it reports the requested model when the explicit
  endpoint observation still identifies Profile A.

### 6. Tests Required

- Core tests cover exact builtin and semantic-range catalog 34-entry
  catalog/descriptor/manifest identity, per-entry conservative diagnostics,
  and the two explicit environment descriptors.
- ACP probe tests cover duplicate isolation keys, bounded cleanup, independent
  fact aggregation, restore response identity, matching safe origins, wrong
  origins with identical model names, and missing expected identities.
  Mock/runtime tests must cover timeout, cancel, crash cleanup, prepare failure,
  source preservation, and startup reconciliation.
- `check-agent-provider-runtime.mjs --self-test` must reject missing/duplicate
  Agents, source/version drift, missing conservative diagnostics, Secret/path
  leakage, binary-only verification, false provider verification, and false live
  switching. Evidence changes are made only by the matching capture command.
- Config-switch tests assert conservative evidence never produces `Ready` or a
  projection fingerprint on create, update, or stale refresh.

### 7. Wrong vs Correct

#### Wrong

```rust
if resolution.match_kind == ProjectionDescriptorMatch::Exact {
    binding.status = AgentModelProviderBindingStatus::Ready;
    binding.projection_fingerprint = Some(plan.fingerprint);
}
```

Exact version matching says only which descriptor applies; it does not upgrade
that descriptor's evidence or enable an unimplemented projector.

#### Correct

```rust
binding.status = status_for_resolution(resolution.match_kind, &resolution.descriptor);
if binding.status == AgentModelProviderBindingStatus::Ready {
    binding.projection_fingerprint = Some(plan.fingerprint);
}
```

The descriptor evidence and match kind jointly determine whether any automatic
projection state may become active.

#### Wrong

```rust
if observed_provider.is_some() && current_model == target_model {
    provider_projection = Passed;
}
```

The model id is not a provider identity; two profiles may expose the same model
name.

#### Correct

```rust
let provider_matches = planned_safe_origins.contains(&observed_safe_origin);
if provider_matches && current_model == target_model {
    provider_projection = Passed;
}
```

Only descriptor-owned, redacted projection targets define the expected provider
identity. Raw endpoint paths, query strings, credentials, and response payloads
do not enter durable evidence.

## Scenario: Hermes ACP Provider Projection And Event Normalization

### 1. Scope / Trigger

- Trigger: creating or resuming a Hermes `0.19.x` ACP session from a Vibex
  Provider Profile that uses a managed `HermesYaml` overlay.
- This contract covers the model-id boundary and the conservative translation of
  Hermes tool updates into Vibex timeline events.

### 2. Signatures

```text
projected_runtime_model_id(provider, descriptor, configured_model) -> String
normalize_agent_event(AgentEventEnricherKind::Hermes, input)
  -> Vec<CanonicalAgentEvent>
```

The overlay writes a custom Provider entry to Hermes `config.yaml` and selects
that Provider/model pair through `model.provider` and `model.default`.

### 3. Contracts

- Vibex keeps the product model id unqualified. Hermes exposes models from a
  custom Provider over ACP as `custom:<model>`; every outbound session/model
  selection therefore uses that qualified id, and the reverse projection maps
  it back to the product id.
- The projection is idempotent: an already qualified `custom:<model>` must not
  become `custom:custom:<model>`.
- Hermes ACP tool updates use generic kinds, so the event enricher may recover
  only the verified title forms: `read:`, `write:`, `patch`, `search:`,
  `terminal:`, `python:`, `web search:`, and `todo`. Terminal/Python titles may
  supply a command when `rawInput` is absent; diff blocks become file
  operations. Unknown or ambiguous calls remain generic ToolCall events.
- Standard ACP message, reasoning, plan, permission, elicitation, terminal,
  filesystem, configuration, and usage updates remain on the shared runtime
  paths; the Hermes enricher must not reinterpret them.
- Credentials are resolved only while materializing the private overlay. Model
  projections, previews, Debug output, and event summaries remain secret-free.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Product model is `gpt-x` | ACP/runtime model is `custom:gpt-x`. |
| Product model is already `custom:gpt-x` | Keep exactly `custom:gpt-x`. |
| Hermes title is unknown or lacks a verified prefix | Emit a generic ToolCall. |
| Hermes diff contains a bounded file path | Emit a FileOperation with the inferred operation. |
| Secret lookup or endpoint projection fails | Return the existing typed projection error; do not spawn. |

### 5. Good/Base/Bad Cases

- Good: the overlay selects `custom:configured-model`, the ACP session starts,
  and a terminal title becomes a bounded command event while reasoning and plan
  updates remain visible.
- Base: a provider emits a new generic tool title; Vibex keeps the raw bounded
  ToolCall until a versioned Hermes descriptor proves a new mapping.
- Bad: send the unqualified product id to Hermes, double-prefix a qualified id,
  or classify every generic `execute` update as a shell command.

### 6. Tests Required

- Projection tests assert unqualified and prequalified Hermes model ids both
  resolve to one `custom:<model>` runtime id and reverse-map correctly.
- Overlay tests assert endpoint/model/provider fields and late secret
  materialization remain deterministic and redacted.
- Event tests cover terminal, write/diff, and read titles plus the generic
  fallback for an ambiguous title.
- The Hermes ACP smoke must exercise session creation and prompt streaming with
  the projected model before claiming the Provider binding is usable.

### 7. Wrong vs Correct

#### Wrong

```rust
session_new.model = configured_model.agent_model_id.clone();
```

#### Correct

```rust
session_new.model = projected_runtime_model_id(provider, descriptor, model);
```

The ACP-facing id belongs to Hermes' custom-provider namespace; the product id
must remain stable for Provider/Profile selectors and persisted bindings.

## Scenario: Source-Aware ACP Launch Projection

### 1. Scope / Trigger

- Trigger: an ACP process is started for authentication, model discovery, or a
  real session and the requested runtime source is either a Provider Profile or
  an Agent default account.
- Read this contract with the Agent session and runtime-switch source-revision
  contracts. Provider projection is a source-specific operation, not a generic
  Agent launch default.

### 2. Signatures

```text
RuntimeAuthSource = ProviderProfile { provider_profile_id }
                 | AgentAccount { auth_context_id }

AgentProviderProjectionEngine::plan/resolve_and_materialize(
  ProviderProfile source, agent/version/workspace
) -> ResolvedAgentProviderProjection

AcpRuntimeClient::process_spawn_config_snapshot_for_agent_account(
  agent_id, auth_context_id, context_revision
) -> redacted spawn snapshot

AgentAuthContextCapabilities {
  credential_env_keys_to_unset[],
  supports_logout,
  supports_direct_model_catalog,
  auth_verification_strategy
}
```

### 3. Contracts

- Provider Profile launches resolve secret references late, apply the
  versioned projection descriptor, materialize the Provider-scoped runtime
  home/overlay, and include projection identity in the spawn fingerprint. Secret
  values never enter the fingerprint, Debug, or persisted preview.
- AgentAccount launches verify the context/revision, resolve the Agent's normal
  default state home, do not call the Provider projection engine, and do not
  create an isolated Vibex account home. Every valid built-in ACP Agent may use
  this baseline with its ordinary Agent process environment.
- When an enhanced compatibility descriptor exists, AgentAccount launch unsets
  exactly its Registry-listed Provider/API-key/selector variables. Without a
  descriptor, the runtime uses no guessed global unset list and makes no
  enhanced logout or direct-model-discovery claim.
- The same source-aware launch decision is used by auth, model discovery, and
  real session creation. A successful login process is closed before a fresh
  verification/discovery process starts, so an in-memory credential cannot
  masquerade as persisted login.
- State-home identity, source kind/id, context/Profile revision, Agent/Adapter
  compatibility, and redacted environment fingerprint are part of runtime
  binding/restore identity. Workspace path is a separate compatibility input.
- AgentAccount process snapshots may expose only bounded command/config facts to
  diagnostics. They never persist raw default-home paths or environment values.
- Provider projection compatibility/backfill remains available for legacy
  Provider rows. It must not synthesize a Profile for an AgentAccount source.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Provider source lacks a valid enabled ACP Profile | existing Provider route/config validation error; no process. |
| AgentAccount context missing, Agent mismatch, or revision stale | `agent_auth_context_not_found`, `agent_auth_context_agent_mismatch`, or revision conflict; no projection. |
| Agent is absent from the built-in ACP catalog or has invalid Agent ACP config | `agent_not_found` or the typed ACP config validation error; source unavailable. |
| Agent lacks an enhanced compatibility descriptor | inherit the ordinary Agent environment; use no descriptor env-unsets and advertise no enhanced logout/direct-model capability. |
| AgentAccount path sees Provider projection plan | fail closed with source/projection mismatch; do not spawn. |
| Registry env-unset key is invalid/unbounded | compatibility descriptor validation error; do not guess a global key list. |
| Secret resolution fails on Provider path | redacted secret/config error; no partial overlay or process. |
| Auth/model/session fingerprints differ for same source revision | stale/recovery conflict; do not reuse the process or native session. |

### 5. Good / Base / Bad Cases

- Good: Provider source receives its configured API key and projection home;
  AgentAccount source starts from the normal Agent home with Provider keys
  explicitly unset, and both fingerprints remain distinct.
- Good: model discovery and the first real session use the same account source
  revision and state-home identity, so the discovered entitlement is relevant.
- Base: an Agent has no Registry descriptor; the runtime inherits its ordinary
  environment and falls back to ACP session evidence or `AgentDefault` without
  inventing a Provider model or enhanced account actions.
- Bad: set `CODEX_HOME`/equivalent to a Provider temp directory on AgentAccount,
  inherit a parent API key, or copy a token into the Vibex database.
- Bad: let a Provider projection write into the Agent's default state home or
  use a broad hard-coded env-unset list shared by every Agent.

### 6. Tests Required

- Projection tests cover Provider plan/materialization, secret-free preview,
  legacy compatibility, and source-specific fingerprints.
- ACP tests cover AgentAccount env unsets, default-home preservation, no
  projection calls, and equal launch identity across auth/probe/session.
- Registry tests cover enhanced descriptor validation and bounded env keys.
- ACP auth tests cover every built-in Agent accepting its valid default ACP
  config, a catalog Agent without a descriptor using its ordinary environment,
  and an unknown Agent failing before context creation.
- Restore/switch tests reject source/home/revision fingerprint mismatches and
  never reuse a Provider process for an AgentAccount target.
- Redaction tests inspect Debug, diagnostics, database rows, and remote DTOs for
  absence of secrets and raw paths.

### 7. Wrong vs Correct

#### Wrong

```rust
let projection = plan_provider_projection(profile_or_fake_profile)?;
spawn_with_home(projection.runtime_home);
```

#### Correct

```rust
match selection.auth_source {
    RuntimeAuthSource::ProviderProfile { .. } => {
        let projection = resolve_provider_projection(...)?;
        spawn_with_projection(projection)
    }
    RuntimeAuthSource::AgentAccount { auth_context_id } => {
        let env_unsets = registry
            .auth_context_capabilities(agent_id)
            .map(|capabilities| capabilities.credential_env_keys_to_unset)
            .unwrap_or_default();
        spawn_with_default_home_and_unsets(auth_context_id, env_unsets)
    }
}
```
