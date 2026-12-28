# Type Safety

Surface types must model Vibex protocol contracts, not provider-native SDK
payloads. Use Rust enums and typed DTOs for timeline items, permission
requests, capabilities, and remote events.

GPUI Desktop, native mobile (`apps/mobile`), and the TUI (`apps/tui`) consume
the canonical Rust crates (`vibex-core`, `vibex-ui`, `vibex-desktop-model`)
directly.

## Type Ownership

Protocol types belong to the established Rust domain/protocol owner
(`crates/core`). Surface feature modules may define local view models, but must
not redefine wire or Backend contracts. Do not add a language-specific binding
package or code-generation dependency without an explicit non-Rust consumer
design.

## Timeline Types

`crates/core/src/timeline.rs` defines the canonical `TimelineItem` and tagged
`TimelinePayload` enum:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineItem {
    pub id: TimelineItemId,
    pub session_id: VibexSessionId,
    pub sequence: i64,
    pub timestamp_ms: i64,
    pub source: TimelineSource,
    pub kind: TimelineItemKind,
    pub correlation_id: Option<CorrelationId>,
    pub provider_correlation_id: Option<String>,
    pub redaction_state: TimelineRedactionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_attribution: Option<TurnExecutionAttributionView>,
    #[serde(default)]
    pub payload_depth: TimelinePayloadDepth,
    pub payload: TimelinePayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum TimelinePayload {
    UserMessage(UserMessagePayload),
    AgentMessageDelta(AgentMessageDeltaPayload),
    AgentMessage(AgentMessagePayload),
    Reasoning(ReasoningPayload),
    Plan(PlanPayload),
    Goal(crate::goal::GoalPayload),
    ToolCall(ToolCallPayload),
    Command(CommandPayload),
    FileOperation(FileOperationPayload),
    WebSearch(WebSearchPayload),
    TodoUpdate(TodoUpdatePayload),
    Collaboration(CollaborationPayload),
    ImageGeneration(ImageGenerationPayload),
    GitNotice(GitNoticePayload),
    SystemNotice(SystemNoticePayload),
    PermissionRequest(PermissionRequest),
    PermissionResolution(PermissionResolution),
    ElicitationRequest(ElicitationRequest),
    ElicitationResolution(ElicitationResolution),
    UiSurface(UiSurfacePayload),
    UiSurfaceAction(UiSurfaceActionPayload),
    Retry(AgentRetryPayload),
    Error(TimelineErrorPayload),
}
```

Every renderer `match` over `TimelinePayload` or `TimelineItemKind` must be
exhaustive.

## Capability Types

Runtime selectors consume the canonical Rust `SessionRuntimeOptionCatalog` and
`SessionRuntimeSelection` contracts directly. Model, Effort, and Mode options
must be derived from the selected catalog option (or negotiated session config),
not from provider-kind constants or static pseudo-capabilities. Preserve the
catalog availability state so unavailable combinations cannot be submitted.

Provider capability data should answer whether an operation exists before UI
shows it as available:

- Session persistence.
- Session listing.
- Dynamic modes.
- Model list.
- MCP servers.
- Slash commands.
- Skills.
- Reasoning stream.
- Plan support.
- Tool invocations.
- Permission requests.
- Image input.
- File attachments.
- Fork/rollback.
- Terminal activity hooks.

Unsupported capabilities should render disabled states or fallback messaging,
not hidden provider-specific crashes.

## Preset and Engine Types

Keep detected execution engines, Provider Profiles, and Assistant/Workflow
Presets as separate types:

- Detected engine: what local binaries or backends are available.
- Provider Profile: credentials, endpoint, model/provider defaults, and
  injection strategy.
- Assistant/Workflow Preset: task-facing defaults that may reference Provider
  Profiles, MCP, Skills, prompts, permission modes, and disabled tools.

Do not copy secrets or provider-native config blobs into preset view models.
Scheduled tasks, delegation flows, and remote new-session UI should pass preset
ids plus explicit overrides through typed protocol contracts.

Provider-specific message variants such as Codex or ACP tool-call payloads must
be normalized at the protocol boundary. UI renderers should merge streaming text
and tool-call updates by Vibex ids, not by provider-native event names.

## Runtime Validation

Validate inbound remote payloads at protocol boundaries, especially for:

- Pairing and device auth.
- WebSocket event envelopes.
- Chunked file or screenshot transfer.
- Provider import/export forms.
- Plugin, MCP, Skills, and prompt metadata from external sources.

Validation should produce structured errors that can map to backend error codes.

## Forms

Provider, MCP, Skills, prompt, and device permission forms should have explicit
form schemas. Secrets must use secret-specific field types and redacted display
models.

## Forbidden Patterns

- Do not pass untyped `serde_json::Value` blobs across UI boundaries where a
  typed protocol struct or enum exists.
- Do not cast raw provider events into UI timeline types.
- Do not duplicate Rust enum variants manually in multiple feature folders.
- Do not store redacted display values back into secret fields.

## Scenario: Turn Attribution Header Projection

### 1. Scope / Trigger

- Trigger: Desktop groups authoritative `TimelineItem` records into user/Agent
  turns and displays the execution source of a response turn.
- The backend Agent Session Protocol owns audit/fence semantics. Surface code
  owns only a safe display projection and must not infer runtime identity from
  current composer selectors.

### 2. Signatures

```rust
// crates/core/src/timeline.rs
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnExecutionAttributionView {
    pub agent_label: String,
    #[serde(alias = "providerProfileLabel")]
    pub auth_source_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_source: Option<RuntimeAuthSource>,
    pub model_label: String,
}

// apps/desktop/src/app/composer_render.rs
fn timeline_turn_execution_attribution(
    &self,
    turn: &TimelineConversationTurn,
) -> Option<vibex_core::TurnExecutionAttributionView>;
```

### 3. Contracts

- Consume `TurnExecutionAttributionView` and `TimelineItem` directly from
  `vibex_core`; feature code must not redefine or augment the transport shape
  with binding, generation, or provider-native fields.
- Derive attribution once at the turn-grouping boundary
  (`turn.runtime_attribution`, resolved in GPUI via
  `timeline_turn_execution_attribution`). Ignore missing views for compatibility,
  require every present view within a turn to agree, and return `None` on any
  conflict.
- `auth_source_label` keeps `#[serde(alias = "providerProfileLabel")]` for
  backward-compatible decoding of older persisted records. When `auth_source`
  is `Some(RuntimeAuthSource::AgentAccount)`, localize the account kind via
  `runtime_attribution_auth_label` rather than showing the raw English label.
- Adjacent live text/reasoning compaction preserves the consistent view. It must
  stop merging when two present views differ so compaction cannot hide an
  execution-source boundary.
- A `Some` turn view renders compact execution metadata before the existing
  response body (`render_timeline_runtime_header`). `None` keeps the legacy
  layout without a placeholder or guessed selector value.
- The metadata header is orthogonal to payload dispatch. `FileOperation`,
  `Command`, `WebSearch`, `TodoUpdate`, `Collaboration`, `ImageGeneration`,
  `PermissionRequest`, `Plan`, `Reasoning`, and final `AgentMessage` content
  keep their canonical renderers.

### 4. Validation & Error Matrix

- All response items omit attribution -> `None`, render legacy turn.
- Some response items omit attribution and all present views agree -> render
  the agreed safe labels.
- Any two present views differ -> `None`, hide the header rather than selecting
  the first/last source.
- Empty pending turn -> `None`, keep existing thinking indicator.
- Unknown provider-native payload or internal identity field -> do not parse or
  render; `vibex_core::TurnExecutionAttributionView` remains the only contract.

### 5. Good/Base/Bad Cases

- Good: plan, command, permission, streamed text, and final answer share one
  view; the header renders once while each payload keeps its dedicated
  component.
- Base: an imported/legacy turn has no view (or legacy `providerProfileLabel`
  JSON without `authSource`) and renders cleanly without guessing from composer
  state.
- Bad: render current composer selection above historical turns after a runtime
  switch, or collapse semantic event cards into generic `ToolCall` text to
  attach metadata.

### 6. Tests Required

- `vibex-core` serialization tests assert `TurnExecutionAttributionView`
  contains only the four safe fields (`agent_label`, `auth_source_label` with
  `providerProfileLabel` alias, `auth_source`, `model_label`) and never exposes
  binding, generation, or native fields.
- `vibex-desktop-model` and `vibex-desktop` tests cover consistent attribution
  extraction, conflict suppression, localized `RuntimeAuthSource` rendering,
  and legacy/unattributed turn parity.

### 7. Wrong vs Correct

#### Wrong

```rust
let source = format!("{selected_agent} · {selected_auth_source} · {selected_model}");
```

This labels history from mutable Composer state rather than the runtime that
accepted the turn.

#### Correct

```rust
if let Some(attribution) = self.timeline_turn_execution_attribution(turn) {
    render_timeline_runtime_header(&turn.id, attribution, cx)
}
```

## Scenario: Descriptor-Driven Agent Provider Binding Editor

### 1. Scope / Trigger

- Trigger: rendering or refreshing Provider binding controls in GPUI Desktop or
  native mobile.
- The editor consumes the backend's version-matched capability and redacted
  preview. It never parses a Provider-native options blob or invents support
  from Agent/catalog metadata.

### 2. Signatures

```rust
AgentProviderBindingEditorState {
    capability: Option<AgentProviderProjectionCapability>,
    preview: Option<AgentProviderProjectionPreview>,
    draft_revision: u64,
    secret_touched: bool,
    secret_clear: bool,
}

ProjectionCredentialSurface =
    ApiKey | OAuth | Cloud | AgentManaged | Local |
    ServiceMarketplace | Unsupported

AgentProviderBindingEditorState::{
    replace_capability,
    replace_preview,
    mark_draft_changed,
    set_secret_intent,
    credential_surface,
    wire_api_choices,
    accepts_wire_api,
}
```

### 3. Contracts

- `AgentProviderProjectionCapability.form_controls` is the only source for
  visible Provider controls. API key, OAuth, AWS/GCP/Azure/Snowflake,
  Agent-managed, local, marketplace, and unsupported states use distinct
  semantic surfaces.
- Wire choices come only from descriptor model interfaces marked
  `user_selectable`. Codex displays/accepts only the wire interfaces its
  version-matched descriptor marks selectable (e.g., Responses); Claude does
  not receive a fake Wire API menu.
- The shared editor state contains no Secret value. A blank Secret control means
  no mutation until explicit user input sets `secret_touched`; clearing requires
  both `secret_touched=true` and `secret_clear=true`.
- Native Desktop may keep the resolved Provider Profile API Key transiently in
  its local masked `InputState` so the standard eye toggle can reveal it. This
  does not add the Secret to `AgentProviderBindingEditorState`, snapshots, Debug,
  notices, or mobile. The async read is fenced by the exact Agent/Profile
  scope, programmatic `set_value` leaves `secret_touched=false`, and dialog close
  cancels the read and clears the input.
- Capability/preview refresh replaces authoritative read state but preserves
  `draft_revision` and Secret intent. A background query must not reset an open
  draft or turn an untouched blank field into deletion.
- Preview renders only descriptor/version, bounded command/target summaries,
  restart behavior, verification state, and redacted values supplied by the
  backend. UI code does not reconstruct env, overlay content, native paths, or
  fingerprints.
- Desktop is the visual authority, and Desktop and native mobile share this
  controller and typed DTO. Remote entity reads/writes and
  `RemoteProviderRequest::MutateProviderCredentialSecret` are real audited RPCs
  executed against the authoritative `DesktopRuntime` (authorized via
  `RemoteActionClass::MutateProviderSettings`); only reading stored secrets back
  is withheld from unprivileged or non-reveal remote flows, and previews remain
  strictly redacted on every transport.

### 4. Validation & Error Matrix

- No capability yet -> empty/disabled editor state; do not infer controls.
- Capability is unsupported/unverified/version-mismatched -> explicit status
  surface and no automatic Secret action.
- Submitted Wire API is absent from `wire_api_choices` -> reject before mutation;
  backend remains authoritative with `agent_model_interface_unsupported`.
- Background capability refresh while draft is dirty -> preserve draft and
  Secret intent.
- Saved Secret read completes for a closed or different Agent/Profile editor ->
  ignore it and do not populate the current input.
- Unauthorized or unsupported remote provider/secret mutation -> surface the
  structured backend authorization/capability error; never fall back to a local
  mutation or cache secrets on the remote client.

### 5. Good/Base/Bad Cases

- Good: an API-key descriptor shows a Secret-specific control and sends a
  separate Secret mutation (`MutateProviderCredentialSecret` remotely) only
  after the user edits or explicitly clears it.
- Good: native Desktop loads a configured API Key into a masked input; the eye
  toggle reveals the original value, while saving another field leaves the
  Secret mutation untouched.
- Good: AWS and local descriptors show cloud/local controls rather than an API
  key field with a different label.
- Base: an unknown Agent shows an unverified state with no selectable model
  interface.
- Bad: branch on `agent_id == "codex"` in each client to build controls.
- Bad: preserve a redacted placeholder in a field and submit it as a new Secret.
- Bad: render a fixed `***` placeholder for a configured Provider Profile key;
  the eye toggle cannot reveal the original value.
- Bad: deserialize `provider_options` in GPUI to construct env or overlay files.

### 6. Tests Required

- Shared UI tests map all eight credential kinds to semantic surfaces and assert
  unsupported states expose no credential input.
- Shared UI and Desktop tests assert capability refresh preserves draft and
  `secret_touched`/`secret_clear` intent.
- Desktop Management tests assert that the editor calls the local Secret-value
  read, writes the response into the masked `InputState`, keeps the eye toggle,
  and rejects stale Agent/Profile callbacks.
- Codex tests assert Responses is accepted and unsupported wire interfaces are
  absent/rejected in the editor and at the backend validation boundary.
- Backend parity tests cover Native, Disconnected, and Remote capability
  behavior: assert audited `MutateProviderCredentialSecret` authorization and
  audit logging, verify stored secret values are not leaked in projections or
  previews, and confirm previews contain no Secret env, overlay content, or
  native paths.
- Run `cargo test -p vibex-ui --locked`, `cargo test -p vibex-desktop --lib --locked`,
  `cargo test -p vibex-remote --locked`, `cargo test -p vibex-remote-client --locked`,
  and `pnpm check:rust`.

### 7. Wrong vs Correct

#### Wrong

```rust
if agent_id.as_str() == "codex" {
    show_api_key = true;
    wire_choices = vec![Responses, ChatCompletions];
}
```

#### Correct

```rust
let surface = editor.credential_surface();
let wire_choices = editor.wire_api_choices();
let preview = editor.preview.as_ref(); // already bounded and redacted
```

For the native Desktop Provider Profile editor only:

```rust
// Wrong: there is no original value for the eye toggle to reveal.
state.set_placeholder("***", window, cx);
state.set_value("", window, cx);

// Correct: keep the resolved value local and masked by default.
state.set_masked(true, window, cx);
state.set_value(secret.value.unwrap_or_default(), window, cx);
profile_secret_touched = false;
```

The exact descriptor determines the controls once, and every client consumes
the same typed capability.
