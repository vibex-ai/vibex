# Provider Configuration

Vibex owns Provider Profile state as a first-class product feature. Provider
configuration is not a thin environment-variable editor and must not globally
rewrite the user's native Agent configuration by default.

Related specifications:
- Architecture baseline: [baseline.md](../../architecture/baseline.md)
- Runtime projection & option synthesis: [provider-projection.md](./provider-projection.md)
- ACP process registry & Agent catalog: [acp-agent-registry.md](./acp-agent-registry.md)
- MCP, Skills, Prompts, and Hooks: [mcp-and-skills.md](./mcp-and-skills.md)
- Local model gateway & route groups: [model-gateway.md](./model-gateway.md)
- Desktop Provider workbench UI: [provider-workbench.md](../surfaces/provider-workbench.md)

## Source of Truth

Vibex stores its own Provider Profile SSOT with:

- Base URL and endpoints.
- API key, auth token, OAuth/account references, and account alias.
- Model defaults, small/large model choices, reasoning effort, sandbox and
  network defaults.
- Headers, proxy settings, CLI env, and provider-specific options.
- Permission defaults.
- MCP, Skills, prompts, and app matrix relationships.

New online sessions must bind to an enabled ACP Provider Profile. Project and
workspace defaults may select a profile, and session-level overrides must be
recorded explicitly in `SessionRuntimeSelection`.

Claude/Codex configuration and import APIs may also create profiles whose
`ProviderProfile.kind` is `claude` or `codex`. Those records preserve API-probe,
secret, native-import, and provenance behavior only. They are not eligible for
the Runtime Option Catalog, runtime binding, or online dispatch. An online
Claude/Codex profile uses the same concrete `agent_id` with `kind = acp` and a
typed managed-Adapter configuration.

The Config Center's model-provider display order is an independent Agent-scoped
preference. It is persisted separately from the failover queue, which remains a
runtime selection policy and must not be reused for visual ordering. Reordering
replaces the complete current profile id list atomically; the service rejects
duplicates, profiles belonging to another Agent, and incomplete lists.

## Assistant and Workflow Presets

Assistant/Workflow Presets are not Provider Profiles. A Provider Profile answers
"which execution backend and credentials should this session use"; a Preset
answers "which task workflow defaults should be applied."

Preset records may reference:

- A default Provider Profile or provider kind.
- Model, reasoning effort, sandbox, network, and permission defaults.
- Enabled MCP servers, Skills, prompts, and disabled built-in tools.
- Context templates, display metadata, localization, sort order, and enabled
  state.

Detected execution engines only describe what is available on the machine. Do
not store detected engines as user-facing assistant presets, and do not copy
Provider secrets into preset records. Scheduled tasks, delegation flows, and
remote "new session" shortcuts should reference a preset plus explicit
overrides instead of duplicating Provider Profile fields.

## Runtime Injection Order

When starting or resuming an online Agent session, project the selected ACP
profile in this order:

1. Typed ACP `session/new`, `session/load`, or negotiated session configuration.
2. Managed Adapter command and CLI arguments.
3. Process environment variables.
4. A controlled, session/profile-stable runtime home or configuration overlay.

Do not inject through a Native Claude/Codex SDK and do not write user home
configuration as the default switching mechanism.

## Scenario: ACP Agent Authentication And Profile Secret Transactions

### 1. Scope / Trigger

- Trigger: an ACP Agent advertises an environment-variable authentication
  method and the Management Center saves or clears its credentials.
- Trigger: an authentication method must work across Agents whose environment
  key names differ, while preserving Vibex's multi-Profile switching and
  keychain ownership.
- This contract crosses ACP discovery, Provider Profile persistence, OS
  keychain writes, legacy Provider projection, and runtime process injection.

### 2. Signatures

```text
update_agent_auth_environment(AgentAuthEnvironmentUpdateRequest)
  -> ProviderProfile

AgentAuthEnvironmentUpdateRequest {
  agent_id, provider_profile_id, method_id,
  values: AgentAuthEnvironmentValue[]
}
AgentAuthEnvironmentValue {
  name, value?, secret, optional, clear
}

AcpProviderEnvReference {
  key, source: literal | process_environment | secret_reference,
  value?, secret_lookup_key?, redacted_hint
}
```

### 3. Contracts

- The method id and exact variable names come from the same
  `initialize.authMethods` catalog shown to the user. The service preserves
  the Agent's key spelling; it does not normalize every credential to
  `API_KEY`.
- `secret = true` stores plaintext only through the OS keychain and records an
  opaque Profile-local `ProviderSecretReference`. The ACP config stores a
  `SecretReference`, never the value. Non-secret values use a typed literal
  env reference.
- A blank value with `clear = false` preserves an existing reference. Removal
  requires `clear = true`; clearing a required variable leaves the Profile
  without a usable credential and the UI reports authentication required.
- Profiles never share secret lookup keys by accident: a new key is scoped to
  the Profile and exact environment name. Existing references are updated in
  place so Profile switching remains stable.
- The transaction captures previous keychain values, applies new values, then
  commits the Profile and secret-reference rows together. A database/readback/
  commit failure restores prior keychain values and removes newly created ones.
  Obsolete keychain entries are deleted only after the Profile commit succeeds.
- Legacy Provider projection may already provide an environment key. The
  update preserves an existing projected reference when the user leaves the
  masked field blank, and removes it only on explicit replacement/clear.
- Runtime resolution reads the selected Profile's references at process launch;
  authentication changes do not write native Agent config files or global user
  home state.
- A documented CLI whose ACP mode cannot advertise authentication before login
  may expose an Agent-scoped terminal login fallback. The fallback must match
  the exact known ACP launch argument and replace only that argument with
  `login`; unexpected commands fail closed. An authentication-required
  initialize exit may still return this catalog entry when terminal auth is
  enabled, while Agents without a configured fallback retain the original
  structured error.
- Secret values and resolved keychain material are absent from Profile JSON,
  diagnostics, Debug, runtime-option snapshots, and projection previews.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Profile missing | `provider_profile_not_found`. |
| Profile Agent differs from request Agent | `agent_auth_profile_mismatch`. |
| Profile is not ACP | `agent_auth_profile_kind_invalid`. |
| Empty/control/oversized method id | `agent_auth_method_id_invalid`. |
| Empty, malformed, or duplicate env key | `agent_auth_env_key_invalid`. |
| `clear = true` and a non-empty value are both supplied | `agent_auth_env_clear_value_conflict`. |
| Required value is absent and no existing reference is preserved | `agent_auth_env_value_required`. |
| Keychain write/readback fails | return the storage error and restore every already-applied keychain value. |
| Profile transaction fails after keychain writes | return the storage error and report `keychainRollbackFailures` only when restoration also fails. |
| Known CLI exits initialize because login is required | return `authentication_required` with its terminal login fallback when terminal auth is enabled. |
| Known Agent id with an unexpected ACP command shape | expose no synthetic login method; return the original catalog/error. |

### 5. Good / Base / Bad Cases

- Good: one Agent advertises `GEMINI_API_KEY`, another advertises
  `OPENAI_API_KEY`; each Profile stores the exact key in its own reference and
  the runtime injects only the selected Profile's value.
- Good: editing a masked configured field while leaving it blank keeps the
  previous keychain value; pressing Clear removes the reference explicitly.
- Base: a non-secret project id is stored as a literal env value and appears
  only in redacted configuration metadata.
- Bad: write a secret into `AcpProviderConfig.value`, reuse one global lookup
  key for every Profile, or delete the old keychain value before the DB commit.
- Bad: save credentials by editing a native Agent config file or trigger a
  hidden `session/new` probe for every Profile save.

### 6. Tests Required

- `cargo test -p vibex-config-switch agent_auth_environment_preserves_and_clears_projected_profile_secrets --locked`
  asserts projection compatibility and explicit clear semantics.
- `cargo test -p vibex-config-switch agent_auth_environment_preserves_blank_values_and_requires_explicit_clear --locked`
  asserts masked-input preservation and required-field validation.
- `cargo test -p vibex-config-switch agent_auth_environment_rolls_back_keychain_writes_when_database_commit_fails --locked`
  asserts transaction rollback and no leaked new secret.
- Provider projection/debug tests assert that serialized Profiles and previews
  contain lookup metadata only, never plaintext values.
- Runtime authentication tests assert the selected Profile's env overlay is
  used and another Profile's secret is never injected.
- ACP auth/runtime tests assert known terminal fallbacks replace the exact ACP
  mode with `login`, fail closed for unexpected commands, and remain available
  when a known CLI exits initialize before login.

### 7. Wrong vs Correct

#### Wrong

```rust
profile.provider_options.insert("API_KEY", user_input);
```

#### Correct

```rust
let lookup_key = profile_scoped_lookup_key(&profile.id, &advertised_name);
store_keychain(&lookup_key, value)?;
profile.env.push(secret_reference(&advertised_name, &lookup_key));
commit_profile_or_restore_keychain(previous_values)?;
```

The Profile owns the reference and switching context; the Agent owns the exact
environment key and the final ACP authentication decision.

## Scenario: Provider Request Headers And Session Variables

### 1. Scope / Trigger

- Trigger: the Provider editor's request-header rows (name + value) carry a Profile's headers into the Agent's model requests, and a value may be a built-in dynamic variable rather than a literal. The concrete case is OpenCode Go, whose endpoint rejects a request without a stable per-conversation `x-opencode-session` header; a Vibex Profile expresses that as the built-in `session_id` variable.

### 2. Contracts

- Persist rows in the legacy `headerOverrideJson` Provider option: a JSON object keyed by header name whose value is a string (literal) or `{"variable":"session_id"}` (dynamic). The Profile sync and the editor accept exactly those two shapes and ignore anything else, so a hand-edited option never becomes a header the user never configured. Header names are HTTP field tokens, unique case-insensitively, at most 32 rows; a rejected save names the row and keeps the dialog open.
- A Provider whose address names an OpenCode gateway is repaired at startup when its record predates the preset rule: both the v2 `headers` and the legacy `headerOverrideJson` gain `x-opencode-session` bound to `session_id`, unless that name is already declared. The repair is versioned and idempotent, and leaves a malformed legacy override untouched rather than replacing rows the user may have hand-edited.
- Header values are literal or dynamic — never credentials. Do not map a sensitive-looking value onto the Profile credential the way the pre-header-era sync did; the credential keeps its own `apiKeyEnv` / `apiKey` surface, and a `SecretReference` header is skipped by projections rather than repeated as a header.
- The built-in variable set is typed in `ModelProviderHeaderVariable`; each entry owns its stable wire id (`session_id`), its environment key (`VIBEX_SESSION_ID`), and a projection spelling per Agent. Adding a variable means adding those three, not a string at a call site.
- Fill a session variable at launch, not in the overlay file: the projection names the environment keys it references through `session_env_keys`, and the ACP launch writes each key with the Vibex session id of the process it is spawning. Fill them only when the effective process strategy is `PerSession` — a pooled process would answer every session with the first session's id — and only when the launch serves a session. The value is child-only: it is deliberately excluded from the spawn snapshot, so two sessions of one Profile keep one process identity and a profile-refresh comparison never sees a stale snapshot.
- DeepSeek Harness writes literal headers to both `settings.yaml` and `cordis.patch.yml`. A dynamic header travels only through the Cordis home patch, spelled `!!js process.env.<KEY>`: `settings.yaml` is read as plain YAML by the bundled runtime's own loader, which would send the expression text itself, while the Cordis loader evaluates `!!js` on every launch (verified on the bundled `0.1.5` and `0.2.0` runtimes). Because `serde_yaml` cannot emit a secondary (`!!`) tag, the writer emits the reserved `VIBEX_DYNAMIC_HEADER_ENV_` plain-scalar placeholder and expands it after encoding; a placeholder not followed by an environment key fails the projection instead of reaching the Agent.
- OpenCode writes headers to `provider.<id>.options.headers`; a dynamic value is spelled `{env:<KEY>}`, the same substitution OpenCode already applies to the projected credential.
- Every other verified native surface writes its own spelling: Codex `model_providers.<id>.http_headers` plus `env_http_headers`, Grok `[models].extra_headers` plus `env_http_headers`, Pi `providers.<id>.headers` with `$NAME` values, Kilo `provider.<id>.options.headers` with `{env:<KEY>}`, Kimi `providers.<id>.custom_headers`, Qwen `modelProviders[].generationConfig.customHeaders`, Cline and Dirac `openAiHeaders`, Factory Droid `customModels[].extraHeaders`, Mistral Vibe `providers[].extra_headers`.
- Environment-only Agents take one header list: Claude Code `ANTHROPIC_CUSTOM_HEADERS` and CodeBuddy `CODEBUDDY_CUSTOM_HEADERS` use newline separators; Gemini CLI `GEMINI_CLI_CUSTOM_HEADERS` uses commas. A literal-only list goes into the ordinary process environment. A list containing `session_id` is stored in `session_header_env` instead, with a placeholder the launch replaces, because the value must be rebuilt for the session that owns the process.
- A config format that accepts only a literal (Kimi, Qwen, Cline, Dirac, Factory Droid, Mistral Vibe) cannot carry `session_id` without writing one session's id into a shared overlay. Their projection drops the dynamic row and reports `agent_projection_header_dynamic_unsupported`; the editor withholds the variable from those Agents. The same Profile reaches them correctly through the Vibex gateway.
- The gateway resolves a Profile's headers for every upstream call. A literal row is sent as written; a dynamic row uses the request's `x-vibex-session` header when present, otherwise the body-derived conversation key, so one conversation keeps one id across turns. The classifier request uses the same headers.
- The header fingerprint is part of the projection fingerprint whenever a Profile declares headers, so adding, removing, or re-spelling one relaunches the Agent instead of leaving a process built from the previous header set.
- The editor offers one-click common headers (`x-opencode-session` bound to `session_id`, `User-Agent`, `HTTP-Referer`, `X-Title`), imports a JSON object whose values are strings or `{"variable":...}`, and copies the rows back in the same shape. The copy action tolerates unfinished rows; save does not. The section appears where `AgentProviderProjectionCapability::supports_request_headers` holds, and the variable picker offers `session_id` only where `supports_session_header_variable` holds.

### 3. Tests Required

- Core tests assert the header value round-trips as `{"type":"dynamic_variable","value":"session_id"}`, that `dynamic_variable_env_keys` de-duplicates and orders keys, and that profile validation rejects duplicate names and non-token names.
- DB tests assert the legacy override maps string values to literals and `{"variable":...}` values to dynamic variables while skipping unknown shapes.
- Projection tests assert a Harness route carries a literal header in both `settings.yaml` and `cordis.patch.yml`, carries a dynamic header as `!!js process.env.VIBEX_SESSION_ID` only in the home patch, and that the plan names `VIBEX_SESSION_ID` in `session_env_keys`.
- Projection tests assert an OpenCode route spells a dynamic header as `{env:VIBEX_SESSION_ID}` in the inline provider config and that its plan names the same key.
- Projection tests assert Codex and Grok write literals to `http_headers` / `extra_headers` and dynamic rows to `env_http_headers`, Pi writes `$VIBEX_SESSION_ID`, and Kilo writes `{env:VIBEX_SESSION_ID}`. They assert the literal-only writers emit their native field and report `agent_projection_header_dynamic_unsupported`.
- Projection tests assert the environment-only Agents use the newline or comma separator, that a dynamic list becomes a `session_header_env` template, and that a literal-only list stays in `non_secret_env`.
- Runtime tests assert a session-scoped launch resolves the session environment and the header template from the session id while a pooled or session-less launch resolves none, and that the editor's override parser round-trips literals and variables and ignores unknown shapes.
- Gateway tests assert a Profile's literal header and its dynamic session header both reach the upstream, and that the dynamic value is the request's `x-vibex-session` (or the stable conversation key when absent).

## Scenario: Declared Model Context And Output Limits

### 1. Scope / Trigger

- Trigger: the Provider Model editor declares a Model's context window or maximum output tokens, and a projection carries that limit into an Agent's own configuration.
- Codex, DeepSeek Harness, OpenCode, and ZCode read the declaration. Codex carries it in the private model catalogue (`vibex-models.json`); every other Agent resolves its window from its own catalogue or API, so the declaration must not be invented for it.

### 2. Contracts

- `ProviderModelCapabilities.context_tokens` and `output_tokens` are authored data, entered per Model in the Provider Model editor. Never infer either from a Model id, endpoint, or vendor, and never expect a catalogue refresh to carry one: an Agent-owned catalogue answers ids and wire protocols only.
- An empty field means "not declared", and the projection omits the key or keeps its own default. Zero is rejected by the editor rather than read as unknown, so clearing the field is the only way back to the Agent default.
- The editor parses both fields before it mutates the Model, so a rejected value leaves the draft exactly as it was instead of half-applying the edit.
- DeepSeek Harness writes `contextWindow` / `maxTokens` (undeclared -> 262,144 / 32,768), OpenCode writes `limit.context` and `limit.output` only when both are declared, and ZCode writes `limit.context`.
- Codex writes `context_window` / `max_context_window` into the projected catalogue entry. The catalogue is generated when any enabled Model declares a context window **or** a thinking depth: a context-only declaration must still project it, or Codex answers `model/list` from its bundled entry. `gpt-6-astra` is the concrete failure: bundled at 272,000 tokens with `effective_context_window_percent: 95`, a session reports 258,400 instead of the declared window.
- The declaration survives profile save normalization, catalogue merge, and an authoritative catalogue refresh, like every other declared capability.

### 3. Tests Required

- Editor parse unit: an empty pair returns undeclared, whole positive numbers are accepted, and zero, negative, fractional, or oversized values are rejected with the field named.
- Round-trip unit: declared limits survive profile normalization, catalogue merge, and an authoritative catalogue refresh.
- Projection units assert each Agent's keys for a declared and an undeclared Model. For Codex, a Model that declares only `context_tokens` still produces `vibex-models.json`, the `model_catalog_json` line, and the declared `context_window` / `max_context_window` with an empty reasoning-level list.

## Import and Export

Import existing Claude/Codex configuration in read-only mode by default. Imported
profiles are Vibex records and do not imply future writes back to native files.

Export to native Agent configuration only after explicit user confirmation. The
export flow must show:

- A diff of native files to change.
- A backup path.
- The atomic write plan.
- The rollback plan.
- Marker-owned deletion behavior where Vibex writes managed blocks.

Failed export must leave native configuration either unchanged or restored from
backup.

## Scenario: Native Import Secret Keychain Fallback

### 1. Scope / Trigger

- Trigger: Native Provider import creates a Vibex Provider Profile from
  Claude/Codex/cc-switch data and may discover a plaintext secret in the native
  source. This crosses file/SQLite parsing, secret storage, Provider profile
  persistence, typed service responses, and UI feedback.

### 2. Signatures

```text
provider_create_profile_from_import(ProviderNativeImportCreateRequest)
  -> ProviderNativeImportCreateResult {
       profile: ProviderProfile,
       source: ProviderNativeImportSource,
       diagnostics: ProviderNativeImportDiagnostic[]
     }

secrets::store_provider_secret(lookup_key, secret) -> VibexResult<()>
ProviderSecretReferenceCreateRequest {
  backend: os_keychain | environment | external | placeholder,
  setup_state: available | referenced | missing
}
```

### 3. Contracts

- Preview remains read-only and must never write native files, Vibex profiles,
  or OS keychain entries.
- Create may migrate a discovered cc-switch secret into the Vibex OS keychain.
- If OS keychain storage succeeds, replace the imported placeholder secret with
  an `os_keychain` reference in `available` state.
- If OS keychain storage fails, do not fail the import and do not persist the
  plaintext secret anywhere in Vibex. Keep or create a `placeholder` reference
  in `missing` state so the user can enter the secret later.
- Return a `ProviderNativeImportDiagnostic` with code
  `provider_native_import_cc_switch_secret_keychain_unavailable` when the
  fallback path is used. Redacted details may include backend and stable error
  code, but not the secret value.

### 4. Validation & Error Matrix

- Missing import item -> `provider_native_import_item_not_found`.
- Blocked parse item -> `provider_native_import_item_not_importable`.
- cc-switch database unreadable or item metadata missing -> structured
  validation/storage error; do not silently create a profile from incomplete
  identity data.
- cc-switch secret found and keychain write succeeds -> profile secret backend
  `os_keychain`, setup state `available`.
- cc-switch secret found and keychain write fails -> import succeeds, profile
  secret backend `placeholder`, setup state `missing`, diagnostic code
  `provider_native_import_cc_switch_secret_keychain_unavailable`.

### 5. Good/Base/Bad Cases

- Good: cc-switch Codex provider with `OPENAI_API_KEY` imports a profile and
  stores the API key in OS keychain; debug/profile output contains no plaintext
  secret.
- Base: OS keychain is unavailable on Linux. Import still creates the profile,
  returns a diagnostic, and leaves API Key setup required.
- Bad: Import fails solely because Secret Service/keyring is unavailable.
- Bad: Fallback stores the cc-switch plaintext secret in Provider options,
  diagnostics, SQLite, local UI storage, or logs.

### 6. Tests Required

- `cargo test -p vibex-config-switch native_import` must include:
  - successful cc-switch secret migration to `os_keychain`;
  - keychain store failure fallback to `placeholder` + `missing`;
  - no plaintext secret in `ProviderProfile` debug output or diagnostics;
  - idempotent repeated cc-switch imports.
- Desktop UI checks must cover the import mutation path and display a warning
  notice when the fallback diagnostic is returned.

### 7. Wrong vs Correct

#### Wrong

```rust
secrets::store_provider_secret(&lookup_key, &secret_value)?;
```

This turns a local keychain availability problem into a full import failure.

#### Correct

```rust
if let Err(error) = secrets::store_provider_secret(&lookup_key, &secret_value) {
    keep_missing_placeholder_secret();
    diagnostics.push(keychain_unavailable_diagnostic(error.code));
}
```

The profile import completes, the secret is not persisted as plaintext, and the
UI can tell the user that API Key setup is still required.

## Scenario: Provider Profile Metadata Update Does Not Touch Secrets

### 1. Scope / Trigger

- Trigger: Desktop Provider settings update a model Provider Profile from an
  editor that also displays an editable API key / auth JSON view. This crosses
  editor draft state, snapshot refresh, typed management handles, SQLite
  Provider Profile persistence, and OS keychain side effects.

### 2. Signatures

```text
ProviderConfigService::update_agent_model_provider_profile(
  AgentModelProviderProfileUpdateRequest
) -> VibexResult<ProviderProfile>

ProviderConfigService::update_agent_model_provider_secret_value(
  AgentModelProviderProfileSecretValueUpdateRequest {
    agent_id,
    provider_profile_id,
    value: Option<String>,
    clear: bool,
  }
) -> VibexResult<AgentModelProviderProfileSecretValueResponse>

Editor draft state:
  api_key_touched: bool
```

### 3. Contracts

- Profile metadata updates and secret updates are separate operations.
- Callers must invoke the profile metadata update for display name, endpoint,
  model, and provider option changes.
- Callers must invoke the secret update only when the user explicitly changed
  the API key field or a parseable auth JSON key/value.
- Snapshot refreshes that populate the API key field must not mark the secret
  as touched.
- Re-fetching the selected Provider Profile after a successful mutation must
  not reset an open editor draft for the same profile id.
- Empty API key means clear only when `api_key_touched = true`; an untouched
  empty field means "leave the existing secret as-is".

### 4. Validation & Error Matrix

- Metadata-only update with untouched API key -> profile metadata update only;
  no keychain read/write/delete.
- User edits API key to non-empty value ->
  `update_secret_value(clear = false, value = Some(trimmed))`.
- User edits API key to empty value ->
  `update_secret_value(clear = true, value = None)`.
- Secret update keychain failure -> user-visible save error; profile metadata
  may already be saved, but the editor must not silently close as success.
- Snapshot refresh returns a new `ProviderProfile` value with the same id ->
  keep the active draft instead of reinitializing from backend state.

### 5. Good/Base/Bad Cases

- Good: user edits only Base URL and saves; Vibex updates Provider Profile
  metadata and leaves the OS keychain untouched.
- Good: user clears the API key field and saves; Vibex sends an explicit clear
  request and removes the secret reference if deletion succeeds.
- Base: opening an editor loads a secret from keychain and fills the form, but
  saving without editing the key does not re-store the same secret.
- Bad: every profile save sends an empty `value` with `clear = true`, deleting
  a valid secret during metadata-only edits.
- Bad: every profile save re-stores the currently loaded key, causing a local
  keychain outage to break unrelated endpoint/model updates.

### 6. Tests Required

- Desktop editor tests must cover metadata-only profile save without invoking
  the secret update path, plus API key edit and clear paths invoking it only
  when touched.
- Backend secret update tests remain responsible for keychain store/delete
  behavior once an explicit secret update request reaches the service.

### 7. Wrong vs Correct

#### Wrong

```rust
providers.update_profile(profile_payload)?;
providers.update_secret_value(SecretValueUpdateRequest {
    agent_id,
    provider_profile_id,
    value: form.api_key.clone(),
    clear: form.api_key.trim().is_empty(),
})?;
```

This turns an untouched empty form field into an explicit secret clear and can
trigger OS keychain failures during metadata-only updates.

#### Correct

```rust
providers.update_profile(profile_payload)?;
if form.api_key_touched {
    providers.update_secret_value(SecretValueUpdateRequest {
        agent_id,
        provider_profile_id,
        value: form.api_key.clone(),
        clear: form.api_key.trim().is_empty(),
    })?;
}
```

The metadata update path stays independent from keychain side effects unless
the user intentionally edits the secret.

## Injection Preview

Before creating a session, expose a redacted preview of:

- Selected Provider Profile.
- Endpoint and model.
- Typed ACP session and Adapter options.
- CLI args.
- Env keys and redacted values.
- Temporary config directory or overlay files.
- MCP and Skills that will be enabled.
- Sandbox, network, and permission defaults.

The preview must be available for diagnostics even if the UI only shows a
compact summary.

## Dynamic Switching

Running sessions may switch Provider Profile fields only within evidence-backed
ACP boundaries. If the Adapter cannot hot-switch a field, the service must
prepare a replacement attachment and either resume or bridge current context.
Do not silently mutate global config and pretend the running session changed.

Every switch attempt, success, or failure is durable switch audit data. Only a
bounded actionable terminal failure becomes a conversation system notice.

## Health and Usage

Provider health checks should be split into independent probes:

- Binary exists.
- Version.
- Auth status.
- Model list.
- Streaming first byte.
- Simple prompt.

Usage lookup may be provider-specific and should be recorded separately from
session timeline data.

## Scenario: Provider Profile Core And Injection Preview

### 1. Storage & Service Surface

- `crates/core` owns Provider Profile, secret reference, default selection, and
  injection preview DTOs.
- `crates/db` (schema v5+) owns `provider_profiles`, `provider_secret_references`,
  `provider_default_profiles`, and `provider_injection_previews`.
- `crates/config-switch` (`ProviderConfigService`) owns profile CRUD/duplication,
  default selection, and redacted injection preview construction.

### 2. Contracts & Error Matrix

- `provider_secret_references` stores reference metadata only
  (`secret_ref_id`, `provider_profile_id`, `secret_kind`, `backend`,
  `setup_state`, `lookup_key`, `display_label`, `redacted_hint`), never
  plaintext secret values. `backend = placeholder` cannot resolve plaintext
  credentials at session startup.
- Local compatibility defaults are seeded lazily for
  `provider_local_default_codex`, `provider_local_default_claude`,
  `provider_local_default_acp`, and `provider_local_default_mock`.
- Injection preview fields are redacted at construction time (env keys such as
  `OPENAI_API_KEY` or `ANTHROPIC_API_KEY` may appear, with redacted hints such
  as `not configured`, never plaintext keys).
- Error codes: empty display name -> `validation/provider_profile_name_empty`;
  missing lookup -> `validation/provider_profile_not_found`; deleting local
  default -> `validation/provider_profile_default_delete_rejected`; missing
  scoped ids -> `validation/provider_default_project_missing` /
  `validation/provider_default_workspace_missing`; storage failures ->
  `storage/provider_profile_*`.

### 3. Tests Required

- `cargo test -p vibex-db provider` asserts profile, secret reference, default
  selection, and preview persistence round-trips.
- `cargo test -p vibex-config-switch` asserts local default seeding and redacted
  preview construction without plaintext secrets.
- `pnpm smoke:db` reports schema version 5 or later after migration.

## Scenario: Claude/Codex Native Config Read-Only Import

### 1. Service Surface

- `ProviderConfigService` exposes read-only preview
  (`ProviderNativeImportPreviewRequest -> ProviderNativeImportPreview`) and
  profile creation
  (`ProviderNativeImportCreateRequest -> ProviderNativeImportCreateResult`).

### 2. Contracts & Error Matrix

- Codex discovery reads `CODEX_HOME` (fallback `~/.codex`); Claude discovery
  reads `CLAUDE_CONFIG_DIR` (fallback `~/.claude`). Discovery may inspect
  `auth.json`, `config.toml`, model cache/catalog JSON, `settings.json`,
  fallback `claude.json`, and `~/.claude.json`.
- Import is strictly read-only on native files (no create, modify, delete,
  rename, backup, or rewrite). Missing or malformed native files emit
  per-file diagnostics without failing the preview when other files remain
  readable.
- Secret values from native config become placeholder/reference metadata only
  (except explicit cc-switch keychain migration covered above); plaintext tokens
  never enter SQLite, preview DTOs, logs, or UI state.
- Error & diagnostic codes: missing item after re-preview ->
  `validation/provider_native_import_item_not_found`; blocked by parse error ->
  `validation/provider_native_import_item_not_importable`; preview diagnostics ->
  `provider_native_import_file_unreadable`,
  `provider_native_import_parse_failed`,
  `provider_native_import_source_missing`.

### 3. Tests Required

- `cargo test -p vibex-config-switch native_import` covers Codex/Claude parsing,
  malformed/missing files, unknown fields, redaction, and no-write behavior.

## Scenario: Provider Health, Usage, And Failover Recommendation

### 1. Storage & Service Surface

- `crates/db` (schema v6+) owns `provider_health_probe_records` and
  `provider_usage_records` (kept strictly separate from `agent_timeline_items`).
- Core probe kinds: `binary_exists`, `version`, `auth_status`, `model_list`,
  `streaming_first_byte`, `simple_prompt`.
- `ProviderConfigService` derives `ProviderHealthSummary` from the latest record
  per `(provider_profile_id, probe_kind)`, aggregates `ProviderUsageSummary`
  from `provider_usage_records`, and computes advisory
  `ProviderFailoverRecommendation` entries.

### 2. Contracts & Error Matrix

- Default health probes are provider-auth-free and deterministic; `pnpm check`
  must not spawn Claude/Codex or hit live provider APIs.
- Probe-level failures record `ProviderHealthStatus::Fail` (or `unsupported` /
  `skipped` for unsupported probe kinds) rather than failing the whole summary
  call. Missing or placeholder secrets produce a redacted `auth_status` fail
  record.
- Failover recommendations are strictly advisory and compare only same-`ProviderKind`
  enabled candidates. They must never mutate `provider_default_profiles`,
  running sessions, timeline events, native files, or gateway routing. No
  same-kind candidate -> `ProviderFailoverRecommendationStatus::Blocked` with
  `no_candidate`.
- Error codes: single-profile missing -> `validation/provider_profile_not_found`;
  storage failures -> `storage/provider_health_record_*` /
  `storage/provider_usage_record_*`.

### 3. Tests Required

- `cargo test -p vibex-db provider` asserts health and usage round-trips separate
  from timeline tables.
- `cargo test -p vibex-config-switch health`, `usage`, and `failover` assert
  deterministic provider-free probes, usage aggregation, and non-mutating
  advisory recommendations.

## Scenario: Native Config Export With Diff Backup Rollback

> Scope note: Native config export is an engine / TUI capability only. The
> Desktop Providers Advanced workbench does not expose an export entry (desktop
> exposes read-only import only; see
> [provider-workbench.md](../surfaces/provider-workbench.md)).

### 1. Storage & Service Surface

- `crates/db` (schema v9+) owns `provider_native_export_records` and
  `provider_native_export_file_operations` (storing `target_path`,
  `backup_path`, `temp_path`, `marker`, `status`, `redacted_diff`, sizes, and
  redacted diagnostics).
- `ProviderConfigService` owns `preview_native_export`, `apply_native_export`,
  `rollback_native_export`, and export history listing.

### 2. Contracts & Error Matrix

- Native export is always explicit opt-in; normal Profile/MCP/Skill/Prompt/Hook
  edits never write native files.
- Preview is strictly no-write (no directories, temp files, backups, or native
  files) and redacted.
- Apply executes only a persisted preview: creates backups for existing files,
  writes temp files in the target directory, then atomically renames into place.
  A failure after backup attempts restoration and records `failed_restored` on
  recovery.
- Rollback restores recorded Vibex backups. A file *created* by the export is
  removed only while it still matches exactly what Vibex wrote; an edited file
  is left untouched with `provider_native_export_rollback_skipped`.
- Codex `config.toml` provider-profile export requires a missing/empty file or
  an existing Vibex provider-profile marker (unmarked TOML is blocked). MCP
  export uses its own separate marker block and may append to a user-managed
  file. Claude `settings.json` export owns only the top-level `vibex` key and
  preserves all other fields byte-for-byte.
- `ProviderNativeExportMode::Mcp` and `Skills` target Agents registered in
  `crates/config-switch/src/native_surface.rs`; `Combined` runs profile + MCP +
  Skill plans together; `Prompts` stays blocked because prompts expand in the
  composer.
- Resource modes target the selected profile's Agent (`AgentDefault` always
  matches; concrete mismatch -> `provider_native_export_source_agent_mismatch`).
  Agents with no native MCP file return a blocked plan citing
  `native_mcp_absent_reason`. Unwritable MCP entries report
  `provider_native_export_entry_skipped` (TOML/YAML surfaces carry stdio only).
  Skills without a stored `body` are refused
  (`provider_native_export_skill_body_missing`) rather than writing the 2 KiB
  preview.
- Error & diagnostic codes: `provider_native_export_profile_not_found`,
  `provider_native_export_preview_not_found`, `provider_native_export_blocked`,
  `provider_native_export_capability_refused` (target already defines container
  outside Vibex's block), `provider_native_export_source_agent_mismatch`,
  `provider_native_export_secret_unresolved` (naming lookup key only),
  `provider_native_export_unsafe_target`, and `provider_native_export_*`
  storage/validation codes.

### 3. Tests Required

- `cargo test -p vibex-db native_export` asserts export record/operation
  persistence and list summaries.
- `cargo test -p vibex-config-switch native_export` asserts preview no-write,
  redaction, blocked unmarked Codex target, backup + atomic write, failed-write
  restore, rollback restore/remove/skip-edited, MCP round-trip via
  `parse_mcp_candidates_for_path`, TOML preservation, Skill sibling write, and
  mismatched-source / body-less Skill refusals.
- `cargo test -p vibex-config-switch native_surface` asserts JSON untouched-byte
  preservation, nested-key isolation, idempotent text writes, and user-owned
  container refusal.

## Scenario: Desktop Management Facade And Automation CAS

### 1. Scope / Trigger

- Trigger: GPUI management workflows need Provider, Scheduled, Automation,
  Relay, recovery, and right-rail mutations without opening SQLite or writing
  native configuration from the view layer.
- Trigger: graph editors can hold a definition loaded at an older revision and
  must not overwrite a newer durable definition silently.

### 2. Signatures

```text
DesktopRuntime::management() -> ManagementHandle
ManagementHandle::providers() -> ProviderHandle
ManagementHandle::scheduled() -> ScheduledHandle
ManagementHandle::automation() -> AutomationHandle
ManagementHandle::remote() -> RemoteHandle

AutomationGraphRepository::replace_definition(
  connection, graph_id, nodes, edges, expected_version: Option<u32>
) -> VibexResult<AutomationGraph>
```

### 3. Contracts

- GPUI calls only typed management handles. SQLite repositories, config-switch,
  Relay lifecycle, diagnostics, and backup services remain authoritative.
- Every durable management mutation claims a stable key at the runtime boundary;
  the UI pending flag is only a duplicate-click convenience.
- `expected_version = Some(v)` is an atomic compare-and-swap fence. A mismatch
  returns `automation_graph_version_conflict` and leaves both durable rows and
  the local draft unchanged. `None` is reserved for legacy trusted callers.
- Provider projections contain presence/reference metadata only; secret values
  never enter GPUI entities, redacted summaries, logs, or fixtures.

### 4. Validation & Error Matrix

- Duplicate local mutation key -> `management_mutation_in_progress`.
- Expected graph revision differs from the database ->
  `automation_graph_version_conflict` with bounded expected/actual revisions.
- Self, missing, or duplicate graph edge -> typed graph validation issue before
  the repository call.
- Redaction sentinel appears in a diagnostic bundle -> export fails before the
  temporary file is published.

### 5. Good/Base/Bad Cases

- Good: a stale graph save reports conflict and preserves the user's draft for an
  explicit reload decision.
- Good: concurrent scheduled pause calls coalesce at the facade and the durable
  repository still owns the state transition.
- Base: a legacy caller omits `expected_version` and retains the existing trusted
  command behavior.
- Bad: a GPUI component opens a database, patches TOML/JSON strings, or returns
  a successful "delegated" message without invoking a service.

### 6. Tests Required

- DB test: definition replacement succeeds at the expected revision, then a
  second stale replacement fails and the stored node/edge set is unchanged.
- Runtime test: duplicate mutation claims fail while the first claim is held and
  are available again after its guard is dropped.
- Desktop-model tests: graph reducer rejects invalid edges, preserves dirty state
  after CAS conflict, and serializes only redacted Provider projections.
- GPUI contract test: all ten sections are generation-fenced, pairing URLs are
  exact, and Web activation reports unsupported embedding without a native host.
- Run `cargo check --workspace --all-targets --locked`, workspace tests, and
  `git diff --check`.

### 7. Wrong vs Correct

#### Wrong

```rust
repository.replace_definition(&mut conn, &graph_id, nodes, edges, None)?;
// An editor loaded an older graph, but the newer definition is overwritten.
```

#### Correct

```rust
repository.replace_definition(
    &mut conn,
    &graph_id,
    nodes,
    edges,
    draft.base_version,
)?;
// On conflict, keep the local draft and require an explicit reload/merge.
```

## Scenario: Provider Profile Deletion And Runtime Catalog Coherence

### 1. Scope / Trigger

- Trigger: a Provider Profile is deleted, recreated by import, or updated while
  a client surface has cached the Runtime Option Catalog.
- This crosses SQLite profile/default state, Provider mutations, runtime catalog
  invalidation, and the `SessionRuntimeSelection` sent during session creation.

### 2. Contracts

- A successful Provider create, import, update, secret update, or delete that
  can change runtime eligibility or capability evidence must refresh/invalidate
  both Provider/model snapshots and the Runtime Option Catalog.
- Soft-deleting a Provider Profile atomically clears active default and
  failover references to that Profile. Session/runtime history may retain the
  id for audit and restore diagnostics.
- Default-profile reads join against non-deleted Provider rows so databases
  created by older builds do not return an orphaned selection.
- An explicitly requested missing Profile must still fail closed. Do not
  silently route a session to an arbitrary fallback Provider; refresh the
  catalog and require a valid selection instead.

### 3. Validation & Error Matrix

- Profile mutation succeeds -> refresh/invalidate the Runtime Option Catalog
  before a later new-session form reuses cached data.
- Profile deletion succeeds -> Provider row is soft-deleted and its generic
  defaults, Agent defaults, and failover entries are removed in one transaction.
- Legacy default points to a soft-deleted Profile -> default query returns no
  selection and normal enabled-profile fallback may run.
- Explicit session selection contains a missing Profile id ->
  `validation/provider_profile_not_found`; never substitute another Provider.

### 4. Tests Required

- Database tests cover transactional cleanup of generic defaults, Agent
  defaults, and failover entries when a Profile is soft-deleted.
- Database tests insert legacy orphaned default rows and verify default queries
  ignore them.
- Desktop and runtime tests cover Runtime Option Catalog refresh after Provider
  mutations.

### 5. Wrong vs Correct

#### Wrong

```rust
// Refresh only the Provider list after deletion; new-session UI can still
// submit a deleted provider_profile_id from its cached Runtime Option Catalog.
management.refresh_providers()?;
```

#### Correct

```rust
management.refresh_providers()?;
runtime.refresh_runtime_option_catalog()?;
```

The Runtime Option Catalog is derived Provider state and must be refreshed
alongside its source records.

## Scenario: Unsaved Provider Draft Model Discovery

### 1. Scope / Trigger

- Trigger: the Provider editor asks an endpoint for its Model list while the
  Provider is still a draft, because the user has typed a request URL and an API
  key but has not saved anything.
- This contract crosses the desktop Provider editor, the typed Backend boundary,
  the config-switch Model-discovery path, and the remote provider RPC.

### 2. Signatures

```text
AgentModelProviderDraftFetchModelsRequest {
  agent_id, base_url, api_key, configured_models[], provider_options?
}
AgentModelProviderDraftFetchModelsResponse { agent_id, models[], diagnostics[] }

ManagementBackend::fetch_agent_model_provider_draft_models(request)
  -> response
```

### 3. Contracts

- Draft discovery is offered as soon as the editor holds what a fetch reads: an
  Agent is selected, the credential surface is an API key, the Agent accepts a
  caller-supplied endpoint, and both the request URL and the key are non-empty.
  An Agent that pins its own endpoint owns its catalogue too, so it keeps the
  saved-Profile path instead of a draft one.
- The request carries the typed key for exactly one call. It creates no Profile
  row, persists nothing, and the key never appears in Debug output: the request
  implements `Debug` by hand and reports `has_api_key` instead.
- The draft is described to the fetch path exactly as a saved Profile is: the
  normalized Models the draft already configures can pin the wire protocol, the
  first enabled one is the default a save would record, and the draft's Provider
  options carry per-protocol address overrides and `apiRequestFullUrl`. When no
  Model pins a protocol, `agent_id` resolves the default through the projection
  registry.
- A blank key is refused before any request leaves the runtime
  (`agent_model_provider_secret_missing`); a missing address fails the protocol
  fetch (`agent_model_provider_endpoint_missing`).
- The answer fills the picker's catalogue only. It never writes the Models the
  Provider offers, and it is authoritative for the rows it advertises.
- A paired device reaches the same command through
  `RemoteProviderRequest::FetchAgentModelProviderDraftModels` under
  `ReadProviderSettings`, and the call hands it no stored Secret.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Draft key blank after trimming | `agent_model_provider_secret_missing`; no HTTP request. |
| Draft has no request URL | `agent_model_provider_endpoint_missing`. |
| Protocol is Mistral Conversations | `agent_model_provider_protocol_unsupported`; add Models manually. |
| No Model pins a protocol and the Agent declares none | `agent_model_provider_protocol_missing`. |
| Endpoint answers 404/405 on one candidate path | try the next candidate; other HTTP failures surface with the exact endpoint and status. |

### 5. Good / Base / Bad Cases

- Good: the user types an address and a key in "Add model provider", fetches, and
  picks from the returned ids before saving anything.
- Good: a draft whose only configured Model declares Anthropic Messages lists
  through the Anthropic endpoint, and a per-protocol override wins over the
  default URL.
- Base: the fetch fails; the editor reports it beside the dialog's own actions
  and the draft stays exactly as typed.
- Bad: create a hidden Profile row so a fetch can run, send an empty bearer
  credential, or let the typed key reach Profile JSON, diagnostics, or Debug.

### 6. Tests Required

- `cargo test -p vibex-core draft_fetch` asserts the typed key survives
  serialization and is absent from Debug output, both on the request and through
  the remote provider envelope.
- `cargo test -p vibex-config-switch provider_draft_fetch` asserts the draft is
  described like a saved Profile (protocol pinning, per-protocol override,
  default Model) and that a blank key never reaches the endpoint.
- `cargo test -p vibex-desktop provider_draft_fetch_waits_for_a_request_url_and_a_key`
  asserts the fetch command appears only once the request URL and the key are
  both typed.

## Scenario: Unified Agent Default Model Source

### 1. Scope / Trigger

- Trigger: a new session, scheduled task, or automation needs the model source an
  Agent starts on.
- Trigger: the Config Center reads or writes the default that used to live in
  `agent_default_model_provider_profiles` and
  `agent_model_route_bindings.is_default`.

### 2. Signatures

```rust
AgentModelSourceRef::Provider(ProviderProfileId)
AgentModelSourceRef::RouteGroup(ModelRouteId)

AgentModelSourceDefault {
    scope: ProviderProfileDefaultScope,
    agent_id: AgentId,
    source: Option<AgentModelSourceRef>,
    updated_at_ms: i64,
}

AgentModelSourceDefaultRequest { scope, agent_id }
SetAgentModelSourceDefaultRequest { scope, agent_id, source }
ClearAgentModelSourceDefaultRequest { scope, agent_id }
```

The stored table is keyed by `(scope_kind, scope_id, agent_id)`. `source` is
optional on a read because a read is a resolution, not a row lookup.

### 3. Contracts

- Precedence: explicit unified row, then the Agent's route default, then the
  scoped Provider default, then the Agent's sole binding, then `None`.
- A Provider source must be an Agent Profile that belongs to this Agent, is not
  deleted, is enabled, and is not an internal placeholder.
- A route source must exist, be enabled, have at least one enabled member, and
  be bound to this Agent.
- Writing a Provider source clears the Agent's route default; writing a route
  source clears the scoped Provider default. Both happen in one immediate
  transaction so no reader sees two defaults.
- Clearing removes only the explicit unified row; the legacy fallbacks remain.
- The retired `get/set_agent_model_provider_default` pair reads and writes the
  unified source for user-facing Providers. The hidden gateway Profile and the
  per-kind local fallback keep their legacy row because the launch path still
  reads it and they are machinery rather than a user default. The retired
  `set_agent_default_model_route` writes the unified route source in the same
  call as the binding's default flag, so the route the user chose is the one the
  unified read returns.
- The snapshot carries explicit rows only, not resolved fallbacks. A client that
  needs the answer calls the read API; it must not invent a row.
- A disabled or deleted source is never promoted by fallback. An explicit row
  that later becomes unusable is a data-repair case, not a new default.
- Repair deletes the stale unified row, never rewrites the legacy row: the
  Agent card offers "Clear saved default" for the Agent it describes, and the
  Advanced page lists every stale row in the current scope with the same
  action. Clearing lets the resolver fall back; it does not invent a new source.

### 4. Tests Required

- `vibex-core`: tagged camelCase wire shape; `None` source.
- `vibex-config-switch`: the retired Provider-default get/set pair reads and
  writes the unified source; the retired route-default setter makes the unified
  route source win over an explicit Provider source.
- `vibex-db`: a disabled explicit Provider source is ignored by resolution and
  falls through to a usable route default.
- `vibex-db`: unique row per scope/Agent; backfill precedence; double-default
  report; clear is idempotent.
- `vibex-config-switch`: read fallback order; Provider write clears route
  default; route write clears scoped Provider default; ownership and usability
  validation.
- `vibex-desktop`: Agent page shows one resolved default; global Provider and
  route pages do not show an object-level default.

## Scenario: Provider Advisory Metadata

### 1. Scope / Trigger

- Trigger: the Provider editor stores a models.dev catalogue id, icon key,
  category, tags, or the "only through route groups" visibility choice.
- The data is advisory: no launch projection reads it as a credential, command,
  protocol, or model declaration.

### 2. Signatures

```rust
ModelProviderMetadata {
    catalog_id: Option<String>,
    only_through_route_groups: bool,
    icon: Option<String>,
    category: Option<String>,
    tags: Vec<String>,
}

ModelProviderProfile.metadata: ModelProviderMetadata
```

`model_provider_profiles.metadata_json` stores the record; older rows read as
the empty value. The table keeps the column out of the launch contract.

### 3. Contracts

- `catalog_id` keys capability suggestions; a missing id means no suggestion,
  never a guessed one.
- `only_through_route_groups` hides the Provider from direct Agent pickers; the
  Provider still appears in route-group member choices.
- Metadata never overwrites a hand-typed model capability and never carries a
  price, cost, currency, or quota field.
- A create request that carries no metadata writes the empty record; the
  catalogue id may be added by a follow-up v2 update when it comes from a
  preset.

### 4. Tests Required

- `vibex-db`: metadata round-trips; older rows default; schema migration adds the
  column without rewriting rows.
- `vibex-core`: serde defaults and no money field.
- `vibex-desktop`: shared editor writes the metadata through the v2 update; a
  Provider marked only-through-groups is absent from the direct picker.

## Scenario: Shared Provider Discovery and Catalogue Status

### 1. Scope / Trigger

- Trigger: a shared Provider's detail page runs `Test` or `Refresh models`.
- Trigger: the Providers page shows or refreshes the advisory models.dev catalogue.

### 2. Signatures

```rust
ModelProviderFetchModelsRequest { model_provider_profile_id }
ModelProviderFetchModelsResponse { model_provider_profile_id, models, diagnostics }
ModelProviderTestRequest { model_provider_profile_id }
ModelProviderTestResult { model_provider_profile_id, status, code, message, diagnostics, checked_at_ms }

ModelCatalogStatus { availability: Fresh|Stale|Bundled|Missing, fetched_at_ms? }
```

### 3. Contracts

- Shared discovery resolves the first API-credential Secret from the v2
  credential references and builds a transient v1 Profile only to reuse the
  protocol-specific fetch path. The transient Profile is never persisted.
- A shared Provider has no Agent, so it has no descriptor to inherit a protocol
  from. The record's own declaration is authoritative and travels into the
  transient Profile: a Model's `wireApi` metadata, else an API endpoint's
  `wireProtocolId`. When neither exists, discovery asks the endpoint in turn —
  Chat Completions, Responses, Messages, Gemini — and records the answer as a
  `wireProtocolId` diagnostic. A record that declares its protocol keeps the
  single-request path.
- The walk ends early only on a transport failure, because a host that never
  answered cannot answer the next protocol. An HTTP answer keeps it going: the
  protocols do not share an auth header, so a relay that only speaks Messages
  refuses the bearer request with `401` before its own route is tried.
- The Provider editor's unsaved draft resolves its protocol the same way, since
  the Agent it borrows may speak no protocol for the address the user typed.
- A shared test is a model-list probe: it proves the endpoint, protocol, and
  Secret without sending a prompt or spending completion tokens.
- Existing configured Models are carried over by id when a refresh returns
  them, so capabilities and provenance survive.
- The catalogue status is advisory: `Bundled`, `Missing`, and `Stale` are normal
  states and never block Provider editing. A missing/corrupt cache reads the
  compiled fallback (`Bundled`) rather than returning no suggestions. A manual
  refresh failure leaves the previous document in place and reports the failure
  to the caller.
- The catalogue never carries a price, cost, currency, or quota field.

### 4. Tests Required

- `vibex-model-catalog`: status reports missing/fresh/stale and its fetch time.
- `vibex-config-switch`: shared discovery maps credentials/endpoints and carries
  existing model metadata; a missing Secret reports the normal missing-secret
  error; a persisted record with an address, a Key, and no protocol fetches its
  list instead of failing `agent_model_provider_protocol_missing`.
- `vibex-desktop`: shared detail exposes Test and Refresh models; the Providers
  page shows catalogue freshness and a refresh control.

## Shared Provider v2 Overrides, Probing, and Per-Key Policies

### Advanced override metadata (v2)

- Advanced overrides live in `ModelProviderMetadata`, never in the launch
  contract: auth header mode, request body fields, User-Agent mode, TLS
  acceptance, connect/request/stream-idle timeouts, auto-refresh, and model
  aliases.
- The shared Advanced tab edits them as a JSON object. The object is validated
  before the v2 update; invalid JSON or an unknown auth/UA mode leaves the draft
  open and reports the error.
- `tlsAcceptInvalid` is refused for a catalogued vendor Provider; it is only for
  a custom or local record.
- `modelAliases` is an object of local id to upstream id.
- None of these fields may carry a price, cost, quota, or balance value.

### Provider request body fields

- A Provider's body fields are one stored object,
  `ModelProviderMetadata::extra_body_json`, and one typed contract,
  `ModelProviderExtraBody`. The editor, the save path, and the gateway read that
  single contract; no second writer may exist for the same object.
- The Provider page edits them as name/value rows, not as raw JSON. A value is
  JSON as typed, so a nested object or array survives the form. A row with
  neither a name nor a value is an abandoned row and is dropped; any other
  incomplete row names itself and keeps the editor open.
- `MODEL_PROVIDER_EXTRA_BODY_RESERVED` refuses the fields the gateway decides:
  `model`, `stream`, the conversation itself (`messages`, `input`, `contents`,
  `system`, `systemInstruction`, `system_instruction`, `instructions`), and
  `tools`. A save that names one is rejected with
  `model_provider_extra_body_field_reserved`.
- Reading for a request is lenient on purpose
  (`ModelProviderExtraBody::for_request`): a hand-edited record whose object
  carries a reserved field, a duplicate, or an unusable name still sends the
  fields it may carry, instead of failing the call. The editor is the strict
  direction (`parse`, `from_fields`).
- The gateway applies the fields after the body is built and after protocol
  translation, so one declaration shapes every protocol the Provider speaks.
  The model id the gateway routed to is written last and cannot be replaced.
- These fields reach a request only through the gateway, which means a route
  group. An Agent that calls the Provider directly builds its own body, and the
  section says so; it must not imply the fields shape a direct call.
- The metadata JSON editor does not offer `extraBody`. Two writers for one
  object would let a save of the other overrides undo a field the row editor
  had just added.

### Pre-save connection test

- Creating a Provider can test the draft's URL and key before any row exists.
- The test uses the draft model-list request; it returns status, discovered
  model count, latency diagnostics, and a typed failure.
- A failed test leaves the draft intact and does not clear the key field.
- The saved-Provider Test still uses the saved credential and model-list probe.

### Detect APIs

- Detect APIs tries the four supported wire protocols in order against the
  draft URL and key: OpenAI Chat Completions, OpenAI Responses, Anthropic
  Messages, Gemini.
- The first protocol whose model-list request succeeds is written into the
  draft's `wireApi` option; the dialog is not saved.
- All four failing is a typed "No supported API answered" error; the draft and
  key remain.
- Detection is a sequence of draft fetches, so it uses the draft fetch API and
  never persists a transient Profile.

### Per-Key model scope and proxy

- A shared Provider credential may carry `models` (empty means every model) and
  `proxyUrl` (empty inherits the Provider/gateway proxy).
- The fields live inside the Provider's `credentials` JSON, so an older record
  reads empty/default fields and no schema migration is needed.
- The gateway skips a Key whose non-empty model scope does not contain the bare
  requested model, before it evaluates cooldown or limits.
- A per-Key proxy builds a one-attempt HTTP client; an unusable URL is logged and
  falls back to the gateway client rather than failing the request.
- The Keys tab edits both fields through a small JSON object and writes them in
  the same v2 profile update as the rest of the shared Provider.

### Single-Key Test

- A per-Key Test resolves that credential's own Secret and reuses the shared
  Provider's transient probe Profile.
- It is a model-list request: status, discovered model count, and latency; it
  never sends a prompt.
- A missing/expired Secret reports the normal missing-secret failure and leaves
  the Key in place.
- The result is correlated by the clicked credential in the UI; the backend
  result keeps the existing profile-level shape.

### Per-Key proxy connectivity preview

- `Test saved proxy` resolves the Key's saved proxy URL and sends a GET to the
  Provider's primary API endpoint through it.
- Any HTTP response proves the proxy reached the endpoint; status code and
  latency are reported. A transport failure reports a failed proxy test.
- The probe carries no credential, prompt, or response body.
- The proxy policy editor validates the URL scheme and offers System / 7890 /
  1080 shortcuts; the test always uses the saved value, not the unsaved draft.

## Anti-Patterns

- Do not treat Provider switching as editing `~/.claude` or Codex config files.
- Do not store secrets in logs, raw event payloads, or injection previews.
- Do not rely only on environment variables when ACP or the managed Adapter
  offers a typed session/config option.
- Do not let MCP/Skills management become provider-specific duplicate pages.
