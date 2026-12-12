# Desktop Provider and Route Group Workbench

This document defines the GPUI surface contracts for the global Providers list,
the two-step Add Provider flow, the Shared Provider workbench tabs, and the
Route Group workbench tabs.

Related specifications:
- UI architecture boundary: [ui-boundary.md](../../architecture/ui-boundary.md)
- Model routing operator overview: [model-routing.md](../../architecture/model-routing.md)
- Provider configuration & v2 contracts: [provider-config.md](../runtime/provider-config.md)
- Local model gateway & route groups: [model-gateway.md](../runtime/model-gateway.md)

## Scenario: Provider List Favorites, Filters, and Sort

### 1. Scope / Trigger

- Trigger: the global Providers list is filtered, sorted, or a Provider is
  starred.

### 2. Contracts

- Search matches display name, endpoint URL, configured model id, and Key
  display name.
- Status filters: all, enabled, disabled, needs key, needs attention, shared
  (two or more Agents), and one Agent.
- Sort: name, recently updated, Agent count, and health. Favorites sort before
  every other key.
- Favorites are persisted as a JSON string array in
  `management-provider-favorites.json` beside the desktop UI state; a read or
  write failure is non-fatal.
- Health is the worst summary across the Provider's bound legacy Profiles; an
  unchecked Provider reads `Unchecked`, not `Healthy`.
- Row counts and Agent icons are read-only; binding changes stay on the Agent
  page.

### 3. Tests Required

- `vibex-desktop`: the favorite control, status filters, sort controls, and
  favorite file name remain wired; a 10+ Agent row wraps without changing the
  page width.

## Scenario: Two-Step Add Provider — Source Step

### 1. Scope / Trigger

- Trigger: the user adds a Provider from the global Providers page or an Agent
  page.

### 2. Contracts

- Step one is the source step; step two is the existing connection-and-model
  editor. There is no third step.
- Category chips are exactly Vendors / Relays / Local, multi-select, all
  selected by default. There is no "All" chip.
- A preset tile shows a logo (bundled SVG or monogram fallback), its name, and
  one detail line. Plan notes are badges, not categories.
- A local preset is one with `no_key`, a loopback endpoint, or a known local id
  (`ollama`, `lmstudio`). A relay is one of the reseller presets
  (`openrouter`, `opencode-go`, `clinepass`, `commandcode`). Every other preset
  is a vendor.
- When the step is reached from an Agent page, the scope control offers "Only
  this Agent" and "Share with Agents"; the choice drives the existing shared-vs-
  Agent save branch.
- "Import configuration" opens the existing native import preview for the
  selected Agent; "Custom provider" opens the empty form. Both stay on step one.
- Search matches the preset id, name, and endpoint host.

### 3. Tests Required

- `vibex-desktop`: all three categories classify known presets; search filters
  tiles; category selection never empties the set; the source step keeps the
  import and custom entries; the picker starts at step one for a new Provider.

### Source library sizing

- The curated source library ships 40–60 presets and covers the top vendor set
  by id; it is not a flat dump of the models.dev long tail.
- Provider UI persistence covers favorites only (`management-provider-favorites.json`,
  plus preset dismissals); the source picker does not maintain a separate
  recents row or recents file.

### Source tile badges

- A source tile shows one badge derived from its shape: Plan, Region, Local,
  or Official. The badge is separate from the three category chips and never
  becomes a fourth category.

## Scenario: Shared Provider Workbench Tabs

### 1. Scope / Trigger

- Trigger: a shared Provider is selected on the Providers page.

### 2. Contracts

- The workbench tabs are Overview / Models / Keys / Routing / Traffic /
  Advanced. The tab state is page state, not persisted per Provider.
- Overview owns the Agent binding list, the bind-another-Agent offer, and the
  shared editor entry. It does not duplicate Keys.
- Models lists the configured catalogue with enable/default/limit labels; it
  never renders a price column.
- Keys owns the credential list and per-Key status. Routing lists the route
  groups whose member set includes this Provider, with the member position.
- Traffic reads only observed `GatewayRequestSummary` and health rows: request
  count, success, tokens, and the aggregate health label. It never computes
  cost, quota, or balance.
- Advanced lists endpoint roles, proxy policy, header count, and the
  only-through-route-groups visibility flag; Delete lives only here.
- Editing remains one shared v2 write; an Agent-only field is reached from the
  Agent page, not silently written into v2.

### 3. Tests Required

- `vibex-desktop`: the six tab labels and tab bar remain wired; Delete is only
  rendered in Advanced; Models has no price header; Traffic has no cost/quota
  control.

### Models tab controls

- The Models tab owns a search field, filters (all/enabled/disabled/reasoning/
  vision), bulk enable/disable, and a per-row default star.
- A bulk visibility write goes through the same v2 update as an inline edit; a
  disabled default is replaced by the first enabled model, or cleared when none
  remain.
- The table never renders price, cost, quota, or balance. It may render model
  capability declarations and the default marker.

### Shared Key batch and per-Key controls

- The Keys tab supports adding one Key, pasting several (one per line), and
  per-Key enable/disable, prefer, replace, remove, and account limits.
- Batch add is sequential, not atomic: the report names how many landed and the
  first failure. A failed line leaves the earlier Keys stored.
- Batch input is a multiline text area; the lines are never echoed back after a
  successful write.
- Per-Key limits live in the gateway policy map keyed by credential id, not in
  the Provider credential reference.
- There is no balance, quota, or budget control.

### Import preview, the Models list, and list keyboard

- The source step can run a native import scan before importing; the scan stores
  the preview, the panel shows the importable count, and Apply runs the existing
  import path. A successful import leaves a dismissible report with imported
  and missing-secret counts.
- The shared Provider Models tab draws every filtered row through one measured
  list. It is not paged, and its rows scroll inside the Models card rather than
  scrolling the page.
- The Provider list container is focusable: Up/Down move the selection,
  Home/End jump to the edges, and Enter leaves the current selection. Escape and
  search shortcuts keep their existing paths.
- Per-Key proxy URLs are validated for http/https/socks5/socks5h; the policy
  editor offers System, 7890, and 1080 shortcuts that rewrite only `proxyUrl`.

### No export entry, traffic ranges, request paging

- The Advanced page no longer hosts a native export card. The native export
  functions remain unreachable from this surface; the product exposes import
  only.
- Provider and route-group Traffic cards share a 1h/24h/7d range and show the
  most frequent HTTP error status in the window, alongside request/success/
  token/p50/p95 values.
- The Gateway request ledger is filtered first, then paged with a count label
  and a `Load older` action; the clear action still clears the whole ledger, not
  the page.

### Inline Model editor

- Clicking a Models-tab row expands an inline editor; the default star stops
  propagation and does not toggle the row.
- The editor edits context/output tokens and four tri-state capabilities
  (image, PDF, temperature, reasoning); there is no price/cost field.
- Context/output are parsed as optional positive whole numbers and written into
  the same v2 profile update as the rest of the shared record.
- Reasoning off also clears fixed reasoning efforts, matching the Agent model
  editor's declaration rule.

### Measured Models table, endpoint probes, field controls, row keyboard

- The Models tab renders through `gpui::list` with a `ListState` the page keeps,
  so every row — including the one whose inline editor is open — is placed by
  the height it measured. There is no fixed row or editor height to predict: the
  panel's real height depends on the pane width, the locale and how the protocol
  chips wrap, and any constant is wrong somewhere. Opening or closing the editor
  re-measures the rows; a changed row set resets the list.
- The Models card takes the height the page leaves and the rows scroll inside
  it, which is why this tab uses the fixed detail page rather than the page's
  own scroll. The list owns the scrollbar gutter; the bar is a sibling of the
  list, never a child of the content it tracks.
- Endpoint latency probes GET each saved endpoint through the first Key's proxy,
  order passing probes by latency, and `Use fastest` moves the fastest API
  endpoint to the front of the profile before a v2 update.
- Advanced exposes auth-header, User-Agent, TLS, and auto-refresh as direct
  controls; timeouts and aliases remain in the JSON editor, and request body
  fields have their own row editor above it. TLS is disabled for catalogued
  non-local Providers.
- Provider, Model, and Gateway Request rows are focusable; Enter opens the same
  detail the click opens, while the default star stops propagation.

## Scenario: Route Group Workbench Tabs

- Tabs: Overview / Members / Policy / Traffic.
- Overview owns the Agent pills, bind-another-Agent offer, and Delete.
- Members lists the attempt order, Provider, model, enabled state, and fixed
  effort; editing still opens the group editor.
- Policy lists strategy, pin, failover, first-token timeout, context, and the
  local token ceiling. It never shows a remaining-token percentage.
- Traffic aggregates only observed Gateway requests across the group's member
  Providers; it shows request/success/token counts and no cost or quota.

### Gateway request ledger filters

- The recent-request ledger has a search field (Provider, model, Agent) and
  outcome filters: all, OK, failover, failed/cooldown.
- The visible list is capped at 50 rows per read; it is metadata-only and keeps
  the existing per-row trace detail.
- Clearing still deletes the whole ledger, not the filtered view; the button and
  its retention copy sit at the foot of the unfiltered list.

### Static gateway topology

- The topology card has three columns: Agents, Gateway, Route groups/Providers.
- Edges are static text/columns; the only live number is `gateway_inflight.len()`.
- Direct Provider edges are omitted; route-group membership is the drawn path.
- The card never animates traffic and never shows prompt, reply, Key value, cost,
  or quota.

### Agent default stars in binding pills

- A bound Agent pill on a shared Provider or route group carries a star.
- The star writes the unified `AgentModelSourceDefault` for that Agent; it does
  not change the object-level default and does not bind or unbind.
- A Provider source uses the Agent's legacy v1 Profile id, not the shared v2 id.
- A missing legacy Profile means no star is offered for that Agent.
- The star is read-only when a mutation is already in flight.

### Traffic percentiles

- Provider and route-group Traffic cards compute p50/p95 from observed
  `GatewayRequestSummary.latency_ms` values; missing latency is ignored and an
  empty sample renders `—`.
- The calculation is nearest-rank over observed values, not a vendor report or
  a money/cost projection.

### Interactive binding pills and removal guards

- Clicking a bound Agent pill removes that binding; clicking an unbound Agent
  pill binds the shared Provider or route group for that Agent.
- The default star stops propagation and writes only the default source.
- Removing the Agent's only model source is refused with a blocking message.
- Removing the current default source asks first and says the source record is
  not deleted; the Agent needs a new default afterwards.
- Provider unbinding deletes the Agent's legacy v1 Profile; the shared v2 record
  survives for every other Agent. Route unbinding removes only the reference.
