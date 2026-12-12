# Authentication & Management State

Contracts for GPUI Agent authentication projection, authentication-source
cascade and default account login, and Management Center section lifetime.

## Scenario: GPUI Agent Authentication Projection

### 1. Scope / Trigger

- Trigger: a user selects an Agent in the Management Center and the detail
  surface must show the current ACP authentication methods.
- Trigger: discovery, environment save, native Agent login, terminal login,
  logout, and terminal exit can complete out of order while the user changes
  Agent or authentication scope.
- The Agent detail surface must keep authentication understandable without
  exposing runtime verification, runtime-option, or Provider projection
  implementation panels.

### 2. Signatures

```text
auth_scope = (agent_id: String, provider_profile_id: Option<String>)

ManagementCenter {
  agent_auth_generation: u64,
  agent_auth_scope: Option<auth_scope>,
  agent_auth_catalog: Option<AgentAuthCatalog>,
  agent_auth_inputs: Map<(method_id, env_name), InputState>,
  agent_auth_operations: Map<agent_id, {
    operation_id, scope, method_id, phase: Running | Cancelling
  }>,
  agent_auth_terminal: Option<TerminalAuthActionDescriptor>,
  agent_auth_terminal_state: None | Running | Succeeded | Failed
}

load_agent_auth(force) -> BackendFuture<AgentAuthCatalog>
authenticate_agent(method_id, operation_id) -> BackendFuture<(AgentAuthCatalog, terminal?)>
cancel_agent_authentication(agent_id, operation_id) -> BackendFuture<bool>
logout_agent() -> BackendFuture<AgentAuthCatalog>
```

### 3. Contracts

- The catalog is rendered from the Agent's dynamic `AgentAuthMethod` list.
  `Agent`, `Environment`, and `Terminal` kinds each have their own action and
  input treatment; the UI never creates a generic API-key field for an Agent
  that did not advertise one.
- An auth callback may mutate state only when its generation and exact scope
  still match. Selecting another Agent/auth scope clears inputs, errors, catalog,
  terminal surface, and the old temporary terminal.
- Environment inputs are keyed by an unambiguous `(method_id, env_name)` value,
  masked when `secret`, and show only `configured` for an existing secret.
  Empty masked input means preserve; Clear is an explicit action. Plaintext
  values are sent only in the single backend mutation and are never copied to
  snapshots, Debug, or notices.
- The Agent page renders authentication first, followed by Provider Profile
  configuration. Runtime verification, runtime-option catalogs, and Provider
  projection internals are not rendered in the Agent detail surface.
- Logout is rendered only when the catalog advertises `supports_logout`.
  Discovery/auth errors are structured status text; they do not expose raw ACP
  envelopes or credential values.
- A terminal method opens a shared PTY surface with a bounded fixed panel size,
  retains the final output, shows running/succeeded/failed state, and treats
  non-zero or signaled exit as authentication failure. The temporary terminal
  is killed on close, scope change, runtime disconnect, or stale callback and
  is excluded from persisted workspace terminals.
- The UI exposes refresh/retry, loading, unavailable, not-verified,
  authentication-required, authenticated, and terminal-pending states without
  making a hover-only primary action.
- Authentication and logout use the existing Agent-keyed mutation lane, never
  the global Management mutation slot. A pending login blocks conflicting
  actions only for its target Agent; other Agents and their sessions remain
  usable. The operation task is retained independently from the currently
  selected auth scope so navigation cannot detach the backend work.
- While an Agent/environment authenticate call is waiting, that method's action
  becomes an accessible danger Stop action. The first click changes its phase
  to `Cancelling`, disables repeat clicks, and invokes the typed cancel request.
  A running terminal method uses the same Stop action and kills its temporary
  PTY. Successful cancellation clears pending state without presenting an error,
  after which the original sign-in action is available again.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| No runtime or disabled Agent | disable auth actions and show the unavailable state. |
| Discovery completes for an old scope/generation | ignore it; keep the current Agent/auth-scope state. |
| Environment method has no Profile | keep the action disabled and show the Profile-required state. |
| Required credential is explicitly cleared | refresh catalog, mark authentication required, and do not invoke ACP authenticate. |
| Selected method has a Running auth operation | render Stop; keep other methods for that Agent disabled. |
| Stop is clicked | transition to Cancelling once, cancel by exact operation id, and wait for authoritative completion. |
| Backend returns `agent_authentication_cancelled` | clear Agent-keyed pending state, keep auth required, and allow restart without an error notification. |
| Terminal callback is stale or terminal was closed | kill/release the old terminal if still owned; do not alter current auth state. |
| Terminal exits non-zero or by signal | show failed state and the structured exit diagnostic only. |
| Logout is not advertised | do not render the logout action. |

### 5. Good / Base / Bad Cases

- Good: selecting a new authentication scope while discovery is in flight leaves the
  new Profile's catalog intact when the old request returns.
- Good: two methods both contain a variable named `TOKEN`; their input state
  remains independent because the method id is part of the key.
- Good: a terminal login remains visible while running, then reports its final
  output and refreshes auth status after exit.
- Good: Codex browser login remains waiting while another Agent can be toggled
  or used; the Codex action becomes Stop and returns to Sign in after cancellation.
- Base: an Agent advertises no methods; the page shows a compact unavailable
  state and still allows Provider Profile management.
- Bad: show runtime validation or projection debug cards beside auth methods,
  fill a configured secret into an InputState, or let a stale callback replace
  the selected Agent's credentials.
- Bad: store login in `ManagementCenter.mutation`, disable every Agent action,
  or make closing the settings window the only way to abandon browser login.

### 6. Tests Required

- Desktop Management tests assert that the Agent renderer includes dynamic
  method kinds and authentication, while internal runtime panels are absent.
- Input-key tests assert `(method_id, env_name)` cannot collide and that masked
  configured values are represented by a placeholder only.
- Generation/scope tests assert stale discovery, mutation, logout, and terminal
  monitor callbacks do not mutate current state.
- Agent-keyed mutation tests assert auth reports its target Agent rather than
  occupying the global lane; renderer tests assert Running/Cancelling actions
  expose Stop and invoke `cancel_agent_authentication`.
- Terminal tests assert bounded surface creation, final output retention,
  success/failure/signal classification, and temporary-terminal cleanup.
- Run the locked `vibex-desktop`, `vibex-desktop-runtime`, and `vibex-terminal`
  tests plus dark-mode/responsive checks for the Management Center.

### 7. Wrong vs Correct

#### Wrong

```rust
self.auth_catalog = response.catalog;
self.auth_inputs.insert(variable.name, input);
self.mutation = Some(ManagementMutation::AgentAuth(method_id));
```

#### Correct

```rust
if response.generation == self.agent_auth_generation
    && response.scope == self.agent_auth_scope
{
    self.agent_auth_catalog = Some(response.catalog);
    self.agent_auth_inputs
        .insert((method_id, variable_name), input);
}
self.agent_mutations.insert(
    agent_id.clone(),
    ManagementMutation::AgentAuth {
        agent_id: agent_id.clone(),
        action: method_id.clone(),
    },
);
self.agent_auth_operations.insert(
    agent_id,
    AgentAuthPendingOperation {
        operation_id,
        scope,
        method_id,
        phase: AgentAuthOperationPhase::Running,
    },
);
```

The view owns transient presentation state; `DesktopRuntime` and the ACP
adapter remain authoritative for authentication and credentials.

## Scenario: GPUI Authentication-Source Cascade And Default Account Login

### 1. Scope / Trigger

- Trigger: the Composer's two-in-one or three-in-one runtime selector must let
  a user switch between Provider Profiles and the selected Agent's one default
  logged-in account, then choose a model or the Agent's own default behavior.
- `DesktopRuntime`/Backend owns catalog and authentication state. GPUI stores
  only the selected view, pending presentation state, and bounded desired
  request; mobile consumes the same projection through the remote backend.

### 2. Signatures

```text
RuntimeCascadeProjection {
  agents[], auth_sources[], models[], reasoning_efforts[], modes[]
}

ComposerRuntimeMenuView = Agent | AuthSource | Authentication | Model

RuntimeAuthSourceSummary {
  source, agent_id, label, kind, auth_source_revision,
  availability, account_hint?, model_catalog_status, supported_actions[]
}

RuntimeModelSelection = Explicit { model_id } | AgentDefault

New-session selector: AuthSource -> Model -> Effort -> Mode
Current-session selector: Agent -> AuthSource -> Model -> Effort -> Mode
```

### 3. Contracts

- The catalog's `auth_sources` list is independent of `options`. A source with
  no models, a stale catalog, or `RequiresAuthentication` must still render a
  stable source row and its status/action affordance.
- New-session menus skip the Agent level because the selected Agent is already
  implied by the surrounding composer. Current-session menus keep the Agent
  level and filter sources to that Agent. Both paths use the same
  `RuntimeCascadeProjection` and complete `SessionRuntimeSelection` values.
- Source rows show Provider Profile or AgentAccount semantics with distinct
  icon/label treatment. An AgentAccount row is the sole default account for
  that Agent, may show a bounded account hint, and must not expose Add account,
  Duplicate, account list, or account deletion controls.
- `Available` sources enter the model view. `RequiresAuthentication` opens the
  authentication view; `Verifying`/`DiscoveringModels` keeps the same row size
  with a progress state; temporary failure exposes retry; unsupported/config
  states remain actionable where the backend advertises an action.
- Browser/Agent-owned methods can complete in the popover. Terminal and
  Provider-required methods open Config Center, which owns PTY/environment
  input and the full login lifecycle. A successful login/verify returns to the
  model view only after the catalog is refreshed.
- If a source has no concrete model evidence, the model view shows the semantic
  label “Selected automatically by Agent”. The projection key is
  `agent-default`, but `RuntimeModelSelection::AgentDefault` is preserved in
  the request and no model sentinel is sent to ACP.
- Selecting a new source/model creates a complete desired selection with the
  catalog revision and stable idempotency key. It never locally changes
  effective state. Desired/effective differences render “Preparing”, “Waiting
  for current work”, “Needs sign-in”, or “Still using previous source”.
- Active turns are not reconfigured in place. The backend waits/rejects per its
  active-work policy; the UI does not disable unrelated Agents or fabricate a
  successful switch when the target fails.
- Context revision/catalog refresh invalidates old explicit model and effort
  choices. The UI clears an unavailable choice or asks for a fresh selection;
  it does not silently substitute a Provider or another account.
- Remote clients receive the same source/model projection and revisions. A
  read-only client may inspect but cannot authenticate or change the source;
  all permission checks remain server-side.

### 4. Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Source absent from current catalog | reject click/no mutation; refetch catalog. |
| Catalog revision changed after menu opened | backend CAS conflict; clear overlay and rebuild choices. |
| AgentAccount requires authentication | open authentication view; preserve old effective source. |
| AgentAccount has no model list | expose `AgentDefault`; never use `"default"` as a model id. |
| Login/verify changes context revision | refresh catalog and discard old model/effort selection. |
| Browser/terminal auth callback is stale | ignore it by auth generation and exact source/context id. |
| Runtime switch fails | keep old effective label and show actionable retry/login/configure state. |
| Read-only remote client attempts source/auth mutation | backend returns permission denial; local disabled state is convenience only. |
| Long label/account hint exceeds row width | truncate within a stable row; tooltip carries the bounded full label, never raw path. |

### 5. Good / Base / Bad Cases

- Good: new session opens the two-level menu, shows “Codex · default CLI
  account · Sign in”, completes browser login, refreshes models, and returns to
  the model list without creating a Provider Profile.
- Good: current session opens Agent -> AgentAccount -> AgentDefault, then later
  switches back to a Provider Profile; desired/effective feedback remains tied
  to the same logical session.
- Base: a Provider Profile exposes eight models while the Agent account exposes
  only AgentDefault; both source rows remain visible and independently usable.
- Base: terminal login routes to Config Center and returning to the composer
  preserves the selected Agent/source but reloads its status and catalog.
- Bad: hide an account source because its model list is empty, render a second
  account row for a relogin, set effective state optimistically, or silently
  fall back to a Provider after authentication failure.

### 6. Tests Required

- Shared GPUI model tests cover source grouping, AgentDefault projection key,
  model filtering by exact source, stable ordering, and revision invalidation.
- Desktop app tests cover two-level new-session and three-level current-session
  navigation, source status labels/icons, login subview, Config Center routing,
  and one-account-per-Agent rendering.
- Async generation tests cover stale catalog/auth callbacks, login completion,
  model refresh, failed switch feedback, and desired/effective reconciliation.
- Remote/client tests cover identical DTO projection, legacy capability
  filtering, read-only rendering, and permission-denied mutation handling.
- Responsive/dark-mode checks cover fixed menu row dimensions, long account
  hints, compact layout, and no overflow at desktop and phone widths.

### 7. Wrong vs Correct

#### Wrong

```rust
set_effective(selection);
let model_id = source.models.first().unwrap_or("default");
hide_source_when_models_empty();
```

#### Correct

```rust
let source = catalog.auth_sources_for(agent_id).find(source_id)?;
set_desired_runtime(catalog.revision, source, RuntimeModelSelection::AgentDefault);
render_status(source.availability);
// Backend commits effective state only after the source-specific switch is ready.
```

## Scenario: GPUI Management Section Lifetime

### 1. Scope / Trigger

- Trigger: a native management center contains independent dense forms and an
  Automation graph draft while async refreshes and mutations may finish out of
  order.

### 2. Signatures

```text
ManagementNavigation::switch(section, discard_dirty_current) -> bool
ManagementCenter::refresh() -> generation-fenced snapshot
AutomationGraphDraft::to_definition_request() -> Result<..., issues>
InputEvent::{Change, Focus, Blur, PressEnter { .. }}
```

### 3. Contracts

- Section entities live for the management center lifetime; switching sections
  does not recreate form state, pending mutation state, or retry context.
- A dirty section blocks navigation until an explicit discard confirmation. Each
  accepted switch increments a generation, and stale refresh completions are
  ignored.
- Management form subscriptions mark a draft dirty only for `InputEvent::Change`.
  `Focus`, `Blur`, and `PressEnter` are interaction events, not evidence that
  the input value changed; treating them as edits creates false discard prompts
  and can incorrectly mark credentials as touched.
- The graph draft is a pure model. Canvas controls only dispatch reducer actions;
  runtime/DB services execute and persist automation.
- Pairing, diagnostics, backup, and plugin projections contain bounded display
  values and never become a second source of durable state.

### 4. Validation & Error Matrix

- Dirty current section plus no confirmation -> switch returns `false`.
- Focus, blur, or submit without a value change -> keep the section clean.
- Value change -> mark the owning section dirty and preserve the draft until it
  is saved or explicitly discarded.
- Refresh completion with an old generation -> discard without mutating active
  section data.
- Invalid graph title/node/edge -> render validation issues and do not submit.
- CAS conflict -> keep the draft dirty and show reload/recovery guidance.

### 5. Good/Base/Bad Cases

- Good: editing a provider form, switching away, and returning preserves the
  input until the user confirms discard.
- Good: a refresh that completes after a section switch cannot replace the new
  section's visible error or draft.
- Base: a clean section can switch immediately and keeps authoritative data.
- Bad: subscribing to every `InputEvent` and marking the section dirty when a
  field merely receives focus.
- Bad: rebuilding a section entity on every tab click or clearing a form when a
  background query enters loading.

### 6. Tests Required

- Model tests cover blocked/confirmed section switches and generation increments.
- A GPUI event test emits `Focus` and asserts the section remains clean, then
  emits `Change` and asserts that the section becomes dirty.
- GPUI tests cover stale refresh fencing, dirty graph confirmation, and redacted
  Provider draft debug/serialization.
- Run narrow layout/accessibility checks and `pnpm check:rust` for any
  state-contract change.

### 7. Wrong vs Correct

#### Wrong

```rust
self.active_section = next;
self.form = Default::default();

cx.subscribe(&input, |this, _, _: &InputEvent, _| {
    this.navigation.mark_dirty(section, true);
});
```

#### Correct

```rust
if self.navigation.switch(next, confirmed_discard) {
    self.generation = self.generation.saturating_add(1);
}

cx.subscribe(&input, |this, _, event: &InputEvent, _| {
    if matches!(event, InputEvent::Change) {
        this.navigation.mark_dirty(section, true);
    }
});
```
