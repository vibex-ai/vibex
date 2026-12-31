# MCP Servers, Skills, Prompts, and Hooks

This document defines Vibex-owned resource management for MCP servers, Skills,
Prompts, and preview-only Hooks, including upstream marketplace discovery,
concrete Agent enablement matrices, and ACP MCP runtime forwarding.

Related specifications:
- Provider configuration & injection preview: [provider-config.md](./provider-config.md)
- ACP runtime callbacks: [acp-runtime-callbacks.md](./acp-runtime-callbacks.md)
- Terminal-mode MCP delivery & Agent quirks: [acp-options-and-quirks.md](./acp-options-and-quirks.md)
- Vibex-use collaboration sidecar: [vibex-use.md](./vibex-use.md)

## MCP and Skills

MCP and Skills are managed as shared Vibex resources with Agent matrices. The
same MCP server or Skill may be enabled for Claude, Codex, or other ACP-backed
Agents independently. `ProviderKind` matrices may describe configuration or
import provenance, but online runtime injection and command discovery resolve a
concrete `agent_id` and an enabled ACP profile without ProviderKind fallback.

### Delivery paths differ, and only one of them is automatic

An Agent can only see a resource through a channel its own CLI implements. Vibex
has two, and they are not interchangeable:

| Resource | Automatic path | Explicit path |
| --- | --- | --- |
| MCP server | ACP `session/new.mcpServers`, for Agents whose dialect delivers wire entries | `ProviderNativeExportMode::Mcp` writes the Agent's own MCP config file |
| Skill | none — ACP has no Skills field | `ProviderNativeExportMode::Skills` writes `SKILL.md` into the Agent's Skills folder |

Two facts follow, and product surfaces must not contradict them:

- **MCP wire forwarding is gated per Agent.** `McpWireDelivery` in
  `crates/agent-acp/src/dialect.rs` classifies each Agent as `Delivered`,
  `NativeConfig`, `AcceptedButDropped`, or `Rejected`. Only `Delivered` Agents
  receive entries; for the others the runtime emits
  `acp_mcp_wire_forwarding_skipped` and sends an empty array. An Agent marked
  `NativeConfig` reads its own file at launch, so **native export is its only
  delivery path** — configuring MCP for it without exporting changes nothing.
- **A Skill is inert until it is exported.** Enabling a Skill for an Agent adds
  a `$command` composer entry and changes the session's `skills_revision`
  fingerprint (which restarts the Agent process so a stale session cannot keep
  an old Skill set). It does not put the Skill anywhere the Agent reads. Native
  export is what makes an Agent see it.

Native export therefore follows the same preview → diff → backup → atomic write
→ rollback requirements as Provider export, and adds three of its own:

- **Never re-serialize a file Vibex does not own.** JSON files are edited by
  replacing the byte span of the container value, preserving key order,
  indentation and unrelated subtrees. TOML and YAML files cannot be spliced
  safely without a format-preserving parser, so Vibex owns a marker-delimited
  block and **refuses** a file whose container already exists outside it rather
  than deleting servers the user configured by hand.
- **Export targets come from the import scanner.** The Agent home and Skills
  folder are resolved by `agent_native_home_roots` and
  `import_scan_agent_skill_roots`, the same functions the discovery flow uses,
  so everything Vibex writes is discoverable again. Export/import round trips
  are covered by tests.
- **MCP secrets are materialized; provider-profile secrets are not.** A native
  config file is read by the Agent's own process, which cannot reach Vibex's
  secret store, so `ProviderNativeExportMode::Mcp` resolves secret references
  and writes the values. A secret that fails to resolve is dropped with a
  diagnostic naming only its lookup key, never an empty placeholder that would
  look configured. Provider-profile export still writes public settings only.

## Scenario: Market Catalogs Are Searched Upstream

### 1. Scope / Trigger

- Trigger: the Config Center's **Browse MCP market** and **Skill market** read
  their catalogs from `crates/config-switch/src/market.rs`.
- Cross-layer: the runtime fetches and maps, `crates/core/src/market.rs` owns
  the wire vocabulary, `crates/vibex-backend` exposes it on the typed facade,
  and `apps/desktop` / `crates/vibex-tui` render it.

### 2. Signatures

```text
ProviderConfigService::search_mcp_market(McpMarketSearchRequest)
  -> McpMarketSearchResponse
ProviderConfigService::mcp_market_icon(entry_id) -> McpMarketIcon
ProviderConfigService::search_skill_market(SkillMarketSearchRequest)
  -> SkillMarketSearchResponse
```

`McpMarketSearchRequest` carries `query`, `limit`, `offset`, `cursor`, and
`transport`; the response carries `entries`, `has_more`, `next_cursor`,
`total_matches`, `total_is_exact`, `catalog_size`, `catalog_exhausted`.

### 3. Contract

- **One upstream per market, asked the reader's own question.** MCP sends
  `GET https://registry.modelcontextprotocol.io/v0.1/servers?version=latest`
  with `search` (when the query is at least three characters) and `limit` at
  most 100. Nothing is pre-indexed: a catalog walked into memory cannot be
  complete within an interactive wait, and the registry's search answers a
  single query in about a second. Because the official registry indexes ASCII
  reverse-DNS `server.name` values only (`^[a-zA-Z0-9.-]+/[a-zA-Z0-9._-]+$`),
  non-ASCII (e.g. Chinese) queries are expanded locally via built-in brand /
  category aliases and GB2312 Level-1 pinyin fallback into up to three ASCII
  terms queried in parallel, merged, deduplicated, and ranked before paging.
- **A browse is the same endpoint without `search`, and responses disclose how
  a query was handled.** Pure ASCII queries shorter than three characters fall
  back to a browse with `search_notice: query_too_short` (`total_is_exact` is
  `false` because the runtime stops walking after a bounded number of cursor
  pages). Expanded Chinese queries carry `effective_queries` and
  `search_notice: translated_keywords`; non-ASCII queries that cannot map to
  any searchable ASCII term return an explicit empty response with
  `search_notice: non_ascii_unsupported` instead of silently showing the
  default browse list.
- **The transport filter narrows the window, never the upstream request.**
  Filtering before paging would make a page of twenty depend on how many of a
  hundred happened to match, which skips entries and breaks the pager.
- **Paging walks the registry's cursor.** `offset` is what the pager counts;
  the runtime reads cursor pages until the offset is covered and cuts the window
  from what it read, keeping the result set per question so paging back is a
  redraw rather than a second walk.
- **Only installable forms are listed.** An entry becomes a market row only if
  it has an `npm` or `pypi` package or a public `streamable-http` remote.
  `oci` and `mcpb` forms are not offered because no host can start them, and a
  withdrawn (`deleted`, `deprecated`) record is not offered at all.
- **Remote headers are inputs, not decoration.** The registry publishes a
  remote's headers as variables; a header that is a placeholder, required, or
  secret becomes a `MarketEnvRequirement` with
  `target: MarketEnvTarget::Header`, and the install writes it into
  `McpServerCreateRequest::headers` rather than `env`.
- **An entry's picture is its own, or the account it belongs to.**
  `McpMarketEntry::icon_url` is the first `icons[].src` that passes the market's
  public-`https` policy. Most records publish none, so the fallback is the GitHub
  account the entry names — the owner of its `repository`, else the
  `io.github.<owner>` namespace it is registered under — at
  `https://github.com/<owner>.png?size=96`, the same owner avatar the Skill
  market leads with. An entry that names no account keeps no picture.
  `mcp_market_icon` fetches whichever address was chosen through the same
  redirect and size policy (1 MiB cap), decides the media type from the bytes
  rather than the address, and caches by entry id. A client renders the returned
  bytes; it never fetches a publisher URL itself, which is what makes the picture
  work on a paired device.
- **The Skill market reads a public catalog, not a registry API.**
  `GET https://www.skills.sh/api/search?q=&limit=` ranks the catalog against a
  query; the browse list is the array the catalog's home page renders
  (`initialSkills`), parsed out of the escaped JSON in its payload and kept for
  six hours, with `src/skill_catalog.json` embedded as the copy a fresh install
  shows before it has ever reached the site. A browse page folds one repository
  to at most four entries and carries an opaque `skill:<offset>` cursor.
- **A Skill is installed from the repository the catalog names.** The catalog
  publishes `owner/repo` and the Skill's name inside it, never the folder, so
  `skill_market_document` downloads `codeload.github.com/<repo>/tar.gz/HEAD`
  once and lifts the folder whose `SKILL.md` parent is named after the entry.
  `codeload` is used rather than the REST tarball endpoint because the market
  must not spend the API's hourly budget. The archive is untrusted: only files
  inside that folder, only UTF-8 text, symlinks and directories skipped, and
  per-file/per-count/total ceilings bound what is written. The ceilings track
  what a real published Skill contains rather than what an early registry's
  bundles contained, because a Skill with thousands of template files was being
  silently truncated: the download bound is the whole repository (128 MiB), the
  file count is 16384, and the extracted total is 64 MiB. A refusal past the
  report ceiling is counted rather than named, so a repository with tens of
  thousands of unused entries cannot inflate the preview payload.
- **The card's elements come from three places.** Title, repository, slug and
  install count are the catalog record; the picture is the repository owner's
  avatar (`https://github.com/<owner>.png?size=96`), loaded through
  `market_asset` by URL so two Skills of one owner cost one fetch; the
  description is read from the Skill's own `SKILL.md` frontmatter by
  `skill_market_summaries`, asked for the page on screen because a catalog
  record carries no description. `official` is the catalog's own publisher
  tick.
- **A market read starts on the Tokio runtime, never the foreground
  executor.** Every market read is blocking I/O handed to
  `tokio::task::spawn_blocking` by `crates/vibex-backend`, so the desktop
  dispatches it through `gpui_tokio::Tokio::spawn`. Polling one of those
  backend futures straight from a `cx.spawn` foreground task panics with
  `there is no reactor running, must be called from the context of a Tokio 1.x
  runtime` on the first market picture a card loads.

### 4. Failure handling

- A registry refusal is `SearchError`-shaped: `market_rejected` carries the
  status, and a malformed body is `market_malformed` with the host. A read that
  answered nothing is an outage; a read that answered an empty list is a search
  that found nothing, and the two are reported differently.
- An entry whose picture fails to load keeps the transport glyph. A market
  never invents a picture, just as it never invents an entry: an owner avatar is
  derived from the repository or namespace the record published, not chosen for
  it.

### 5. Tests

```text
cargo test -p vibex-config-switch market
cargo test -p vibex-config-switch -- --ignored live_registry_search
cargo test -p vibex-config-switch -- --ignored live_registry_entry_icon
cargo test -p vibex-desktop --lib market
cargo test -p vibex-tui --test config_center
```

## Scenario: Skills, Prompts, and Hooks Resource Management Baseline

### 1. Scope / Trigger

- Trigger: Vibex-owned Skills, Prompts, and preview-only Hooks across
  `crates/core`, SQLite schema v8+ (v55 added `skills.body`),
  `crates/config-switch`, typed management handles, and redacted injection
  preview.
- Resource records flow from storage through service validation into the
  desktop settings surface and redacted injection preview.

### 2. Signatures

Service / management operations:

```text
skill_list() -> Vec<Skill>
skill_create(SkillCreateRequest) -> Skill
skill_update(SkillUpdateRequest) -> Skill
skill_delete(SkillDeleteRequest) -> ()
skill_set_provider_matrix(SkillSetProviderMatrixRequest) -> Skill
skill_validate(SkillValidateRequest) -> SkillValidationResult

prompt_list() -> Vec<Prompt>
prompt_create(PromptCreateRequest) -> Prompt
prompt_update(PromptUpdateRequest) -> Prompt
prompt_delete(PromptDeleteRequest) -> ()
prompt_validate(PromptValidateRequest) -> PromptValidationResult

hook_list() -> Vec<Hook>
hook_create(HookCreateRequest) -> Hook
hook_update(HookUpdateRequest) -> Hook
hook_delete(HookDeleteRequest) -> ()
hook_preview_install(HookInstallPreviewRequest) -> HookInstallPreview

provider_preview_injection(ProviderInjectionPreviewRequest)
  -> ProviderInjectionPreview { mcp_servers: Vec<String>, skills: Vec<String>, ... }
```

SQLite owns (Skills table as of schema version 55, which added `body`):

```text
skills(
  skill_id, display_name, source_kind, status, scope_kind, project_id,
  workspace_id, source_uri, description, tags_json, content_preview, body,
  created_at_ms, updated_at_ms, deleted_at_ms
)

skill_provider_matrix(
  skill_id, provider_kind, enabled, created_at_ms, updated_at_ms
)

prompts(
  prompt_id, display_name, kind, status, scope_kind, project_id,
  workspace_id, body, description, tags_json, created_at_ms,
  updated_at_ms, deleted_at_ms
)

hooks(
  hook_id, display_name, provider_kind, event_kind, status, install_state,
  command_preview, managed_marker, description, created_at_ms,
  updated_at_ms, deleted_at_ms
)

hook_install_previews(
  preview_id, hook_id, target_path, marker, redacted_preview, created_at_ms
)
```

### 3. Contracts

- `crates/core` is the source of truth for `Skill*`, `Prompt*`, `Hook*`, and
  `HookInstallPreview*` DTOs plus `SkillId`, `PromptId`, and `HookId`.
- Skills are Provider-neutral Vibex resources. `skill_agent_matrix` is the
  canonical per-Agent enablement table (with `skill_provider_matrix` retained
  only as legacy fallback).
- Skill sources are metadata-only for default validation:
  `manual`, `git_repo`, `local_folder`, and `marketplace`. Default validation
  must not clone, fetch, scan folders, or write native skill files.
- Prompts are Vibex-owned text records. Enabled prompts appear in injection
  preview summaries and expand into composer messages at send time.
- Hooks store managed hook intent and install preview metadata only. The
  baseline must not mutate shell startup files, `~/.claude`, Codex config, or
  hook files.
- `ProviderInjectionPreview.skills` contains concise display entries for
  enabled Skills and enabled Prompts. Entries must be diagnostic summaries, not
  provider-native config blobs.

### 4. Validation & Error Matrix

- Empty Skill display name -> `validation/skill_name_empty`.
- Manual Skill without description/content preview ->
  `validation/skill_manual_content_missing`.
- Non-manual Skill with invalid source URI shape ->
  `validation/skill_source_uri_invalid`.
- Missing Skill lookup -> `validation/skill_not_found`.
- Empty Prompt display name -> `validation/prompt_name_empty`.
- Empty Prompt body -> `validation/prompt_body_empty`.
- Missing Prompt lookup -> `validation/prompt_not_found`.
- Empty Hook display name -> `validation/hook_name_empty`.
- Missing Hook lookup -> `validation/hook_not_found`.
- Hook install preview persistence failure -> `storage/hook_install_preview_failed`.
- SQLite insert/update/delete/matrix failures -> `storage/skill_*`,
  `storage/prompt_*`, or `storage/hook_*`.

### 5. Good/Base/Bad Cases

- Good: A user creates one manual Skill, enables it for concrete Agents,
  creates one reusable Prompt, and sees both in Provider injection preview
  without native config writes.
- Base: No Skills, Prompts, or Hooks exist; Provider Profiles, MCP servers, and
  injection preview still work, and preview resource arrays are empty.
- Bad: A validation action clones a Git Skill source, reads an arbitrary local
  skill folder, fetches a marketplace entry, writes `.claude/skills`, mutates
  Codex config, or installs a terminal hook.

### 6. Tests Required

- `cargo test -p vibex-db skill` asserts Skill persistence, matrix persistence,
  enabled lookup, and soft-delete behavior.
- `cargo test -p vibex-db prompt` asserts Prompt persistence, enabled prompt
  lookup, update behavior, and soft-delete behavior.
- `cargo test -p vibex-db hook` asserts Hook persistence and hook install
  preview metadata persistence without native writes.
- `cargo test -p vibex-config-switch skill` and `prompt` assert deterministic
  no-network/no-native-write validation and injection preview inclusion.
- `cargo test -p vibex-config-switch hook` asserts preview-only Hook install
  metadata and `preview_only` state transition.
- `pnpm check:rust` passes after changing resource DTOs or service wiring.

### 7. Wrong vs Correct

#### Wrong

```rust
std::process::Command::new("git")
    .args(["clone", skill.source_uri.as_ref().unwrap()])
    .status()?;
```

This turns default Skill validation into network/filesystem side effects and
violates the metadata-only contract.

#### Correct

```rust
if skill.source_kind != SkillSourceKind::Manual
    && !skill_source_uri_shape_is_valid(skill.source_uri.as_deref())
{
    return Err(VibexError::validation(
        "skill_source_uri_invalid",
        "Skill source URI shape is invalid; no network or filesystem read was used",
    ));
}
```

Default validation checks local metadata shape only. Real clone, marketplace
install, folder scan, explicit native Skill export, and Hook installation
belong behind explicit user-consent flows.

## Scenario: MCP And Skills Agent Matrix Resource Libraries

### 1. Scope / Trigger

- Trigger: Vibex-owned MCP servers and Skills operate as resource-first
  libraries where each resource is stored once and owns its concrete per-Agent
  enablement matrix (`mcp_server_agent_matrix`, `skill_agent_matrix`),
  deterministic metadata validation, secret references, read-only native
  discovery/import, and runtime injection preview.
- Resource records flow through `crates/core`, SQLite schema v7/v18+,
  `crates/config-switch`, typed management handles, and Agent runtime
  command/resource injection.

### 2. Signatures

SQLite owns:

```text
mcp_servers(
  mcp_server_id, display_name, transport_kind, status, scope_kind,
  project_id, workspace_id, command, args_json, url, description,
  tags_json, created_at_ms, updated_at_ms, deleted_at_ms
)

mcp_server_secret_references(
  secret_ref_id, mcp_server_id, secret_kind, backend, setup_state,
  lookup_key, display_label, redacted_hint, target, created_at_ms,
  updated_at_ms
)

mcp_server_agent_matrix(
  mcp_server_id, agent_id, enabled, source_kind, created_at_ms, updated_at_ms,
  PRIMARY KEY(mcp_server_id, agent_id)
)

skill_agent_matrix(
  skill_id, agent_id, enabled, source_kind, created_at_ms, updated_at_ms,
  PRIMARY KEY(skill_id, agent_id)
)

-- Legacy fallback table retained for pre-v18 rows:
mcp_server_provider_matrix(
  mcp_server_id, provider_kind, enabled, created_at_ms, updated_at_ms
)
```

Service / management operations:

```text
mcp_list_servers() -> Vec<McpServer>
mcp_create_server(McpServerCreateRequest) -> McpServer
mcp_update_server(McpServerUpdateRequest) -> McpServer
mcp_delete_server(McpServerDeleteRequest) -> ()
mcp_validate_server(McpServerValidateRequest) -> McpServerValidationResult
mcp_set_agent_matrix(McpServerSetAgentMatrixRequest) -> McpServer
mcp_list_agent_matrix(McpServerAgentMatrixListRequest) -> Vec<McpServerAgentMatrix>
mcp_list_for_agent(McpServerForAgentListRequest) -> Vec<McpServer>
mcp_discover_sources(McpServerDiscoverRequest) -> McpServerDiscoveryResponse
mcp_import_servers(McpServerImportRequest) -> McpServerImportResult

skill_set_agent_matrix(SkillSetAgentMatrixRequest) -> Skill
skill_list_agent_matrix(SkillAgentMatrixListRequest) -> Vec<SkillAgentMatrix>
skill_list_for_agent(SkillForAgentListRequest) -> Vec<Skill>
skill_discover_sources(SkillDiscoverRequest) -> SkillDiscoveryResponse
skill_import(SkillImportRequest) -> SkillImportResult

provider_preview_injection(ProviderInjectionPreviewRequest)
  -> ProviderInjectionPreview { mcp_servers: Vec<String>, ... }
```

### 3. Contracts

- `crates/core` owns `McpServer*`, `McpServerId`, `McpServerAgentMatrix`,
  `SkillAgentMatrix`, discovery rows, import requests, and import results.
- MCP server transports are `stdio`, `http`, and `sse`. Scopes are `global`,
  `user`, `project`, and `workspace`.
- MCP server global `status` is independent from per-Agent enablement. A server
  must be globally `enabled` and enabled in the Agent matrix (or legacy
  provider-kind fallback) before it enters runtime forwarding or injection
  preview.
- MCP secrets store references only: `secret_kind`, `backend`, `setup_state`,
  `lookup_key`, `display_label`, `redacted_hint`, and target `environment` or
  `header`. `ProviderInjectionPreview.mcp_servers` contains redacted diagnostic
  display entries only — never plaintext env values, bearer tokens, raw auth
  headers, or provider-native config blobs.
- Default MCP validation checks metadata shape only; it must never spawn a
  server process or perform a network request.
- `source_kind` describes matrix provenance: `manual`, `native_import`, or
  `legacy_backfill`. Migration v18 backfills legacy provider-kind matrix rows
  into built-in `agent_id` rows for `mock`, `claude`, `codex`, and `acp`.
- MCP servers and Skills are stored once per resource. Do not duplicate
  resources per agent just to represent enablement.
- Discovery reads native config or local Skill manifests only. Import creates
  or updates Vibex-owned resources and enables only `source_agent_id` unless
  explicit `enable_agent_ids` are supplied.
- Import must not create, edit, delete, back up, or rewrite native Claude,
  Codex, `$CODEX_HOME`, `$AGENTS_HOME`, `~/.claude`, `~/.codex`, or local
  `SKILL.md` files.
- Agent runtime startup summaries, `$` Skill command discovery, MCP lookup, and
  Skill lookup must query by concrete `agent_id` first (`mcp_server_agent_matrix`
  / `skill_agent_matrix`) and use provider-kind fallback only when no agent
  matrix row exists for a legacy resource.

### 4. Validation & Error Matrix

- Empty MCP display name -> `validation/mcp_server_name_empty`.
- Missing MCP lookup / matrix target -> `validation/mcp_server_not_found`.
- `stdio` server without a non-empty command ->
  `validation/mcp_server_stdio_command_missing`.
- `http` or `sse` server without `http://` or `https://` URL shape ->
  `validation/mcp_server_url_invalid`.
- Validation target without id or candidate ->
  `validation/mcp_server_validation_target_missing`.
- Missing Skill on matrix update/list -> `validation/skill_not_found`.
- Missing Skill workspace during discovery -> `validation/workspace_not_found`.
- Storage failures -> `storage/mcp_server_*`,
  `storage/mcp_server_agent_matrix_*`, or `storage/skill_agent_matrix_*`.
- Malformed native MCP JSON/TOML -> discovery diagnostic, never native file
  mutation.

### 5. Good/Base/Bad Cases

- Good: creating a `stdio` filesystem MCP server, enabling it for concrete
  Agents, and inspecting redacted entries in injection preview without starting
  the server or touching native files.
- Good: importing one Codex MCP server from `$CODEX_HOME/config.toml` creates
  one Vibex MCP resource, enables only `agent_id = codex`, and leaves the TOML
  file byte-for-byte unchanged.
- Good: importing one local Skill from `$AGENTS_HOME/skills/*/SKILL.md` creates
  one Vibex Skill, enables only `agent_id = claude`, and leaves `SKILL.md`
  unchanged.
- Base: an older resource only has provider-kind matrix rows; runtime lookups
  still find it through provider-kind fallback.
- Bad: validation spawns `mcp-filesystem` or probes an HTTP endpoint; Config
  Center duplicates Skill rows per Agent; or import rewrites native config to
  "sync" the resource.

### 6. Tests Required

- `cargo test -p vibex-db mcp` and `cargo test -p vibex-db skill` cover core
  CRUD, secret reference redaction, schema v18 agent matrices, legacy backfill,
  agent lookup, legacy fallback, and soft-delete behavior.
- `cargo test -p vibex-config-switch mcp` and
  `cargo test -p vibex-config-switch skill` cover deterministic
  no-process/no-network validation, injection preview inclusion, discovery and
  read-only native import, and source-agent default enablement.
- `cargo test -p vibex-agent resource` covers runtime resource summaries using
  concrete `agent_id`.
- Agent command discovery tests cover `$` Skill entries coming from
  `skill_agent_matrix`, not only `skill_provider_matrix`.
- `cargo test -p vibex-desktop skill` passes after management surface changes.

### 7. Wrong vs Correct

#### Wrong (Validation Side Effects)

```rust
std::process::Command::new(server.command.unwrap()).status()?;
```

Default MCP validation must check metadata shape only — never spawn arbitrary
processes.

#### Correct (Metadata-Only Validation)

```rust
if server.command.as_deref().is_none_or(|command| command.trim().is_empty()) {
    return Err(VibexError::validation(
        "mcp_server_stdio_command_missing",
        "stdio MCP servers require a command",
    ));
}
```

#### Wrong (ProviderKind-Only Lookup)

```rust
let skills = SkillRepository::list_enabled_for_provider(conn, provider_kind)?;
```

This ignores multiple ACP-backed agents that share one `ProviderKind::Acp` and
cannot represent resource enablement per concrete agent.

#### Correct (Agent-First Matrix Lookup)

```rust
let skills = SkillRepository::list_enabled_for_agent(conn, &agent_id, provider_kind)?;
```

The repository checks the concrete agent matrix first and uses provider-kind
fallback only for legacy resources.

## Scenario: ACP MCP Runtime Forwarding

### 1. Scope / Trigger

- Trigger: ACP-backed sessions forward enabled Vibex MCP resources into native
  ACP `session/new` and `session/load` requests.
- This is a cross-layer contract because `crates/agent` resolves
  Provider-runtime resources from Provider Profile/workspace policy and
  `crates/agent-acp` validates and serializes those resources into ACP JSON-RPC
  payloads.

### 2. Signatures

Agent provider creation must carry runtime resources:

```text
ProviderCreateRequest {
  session_id: VibexSessionId,
  provider_profile_id: ProviderProfileId,
  model: Option<String>,
  workspace_root: String,
  safety: AgentSessionSafety,
  runtime_resources: ProviderRuntimeResources
}

AcpCreateSessionRequest { ..., runtime_resources: ProviderRuntimeResources }
AcpImportSessionRequest { ..., runtime_resources: ProviderRuntimeResources }
AcpSendTurnRequest { ..., runtime_resources: ProviderRuntimeResources }
```

ACP request builders serialize MCP descriptors into:

```json
{
  "cwd": "/workspace",
  "mcpServers": [
    {
      "id": "filesystem",
      "name": "Filesystem",
      "transport": "stdio",
      "command": "mcp-server-filesystem",
      "args": ["--root", "/workspace"]
    },
    {
      "id": "remote",
      "name": "Remote",
      "transport": "http",
      "url": "https://example.invalid/mcp"
    }
  ]
}
```

### 3. Contracts

- `AgentManager` resolves `ProviderRuntimeResources` immediately before
  provider `create_session`, import, failover, and Provider Profile switching.
- ACP adapters must not query MCP storage directly; they consume the resolved
  runtime resources supplied by `crates/agent`.
- MCP forwarding is profile/config feature-gated. ACP profiles must include
  `mcp` or `mcp_servers` before non-empty runtime MCP resources are serialized.
- When forwarding is disabled, `session/new`, `session/load`, and initialize
  client capabilities must behave as if the MCP resource list is empty.
- When forwarding is enabled, `initialize.params.clientCapabilities.mcpServers`
  is `true` only if at least one descriptor will be forwarded.
- Supported ACP MCP transports are `stdio`, `http`, and `sse`. `stdio`
  descriptors include `command` and `args`; `http`/`sse` descriptors include
  `url`.
- Debug logs and test request logs may record descriptor shape but must not
  include plaintext MCP secrets, bearer tokens, or raw auth headers.

### 4. Validation & Error Matrix

- Feature disabled with invalid runtime MCP resources -> forwarding omitted,
  no ACP MCP validation error.
- Missing descriptor id -> `acp_mcp_server_id_missing`.
- Missing descriptor display name -> `acp_mcp_server_name_missing`.
- `stdio` descriptor without a non-empty command ->
  `acp_mcp_stdio_command_missing`.
- `http` or `sse` descriptor without an `http://` or `https://` URL ->
  `acp_mcp_url_invalid`.
- Runtime-resource resolution failure before provider startup -> transition
  the Vibex session to `Error`, append a provider error event, and do not start
  the ACP process.

### 5. Good/Base/Bad Cases

- Good: an ACP profile with `mcp_servers` enabled receives validated MCP
  descriptors in both `session/new` and `session/load`.
- Good: disabled MCP resources and resources blocked by agent/workspace matrix
  are absent because runtime-resource resolution filters them before ACP sees
  them.
- Base: an ACP profile without `mcp`/`mcp_servers` starts normally with no MCP
  descriptors and `clientCapabilities.mcpServers = false`.
- Bad: ACP runtime starts and only then discovers an enabled MCP descriptor is
  missing a command.
- Bad: ACP adapter bypasses `ProviderRuntimeResources` and re-queries global
  MCP state, ignoring profile/workspace policy.

### 6. Tests Required

- `cargo test -p vibex-agent-acp session_request_builders` must assert
  `session/new` and `session/load` include serialized ACP MCP descriptors.
- `cargo test -p vibex-agent-acp acp_mcp` must assert feature gating and
  validation codes for invalid stdio/http/sse descriptors.
- Mock ACP runtime tests must log JSON-RPC requests and assert initialize,
  `session/new`, and `session/load` MCP payloads.
- `cargo test -p vibex-agent` must continue to cover Provider runtime-resource
  resolution paths when session creation, import, failover, or profile switch
  starts a provider.
- `cargo test -p vibex-config-switch -p vibex-agent-acp -p vibex-agent` must
  pass after ACP MCP forwarding contract changes.

### 7. Wrong vs Correct

#### Wrong

```rust
let descriptors = config_service.list_all_mcp_servers()?;
let params = build_session_new_params(&cwd, model.as_deref(), &descriptors);
```

This bypasses Provider Profile, workspace policy, concrete agent matrix, and
ACP feature gating.

#### Correct

```rust
let runtime_resources =
    manager.resolve_runtime_resources(provider_kind, &provider_profile_id)?;
provider.create_session(ProviderCreateRequest {
    provider_profile_id,
    runtime_resources,
    // ...
}).await?;
```

The manager resolves only approved runtime resources, and the ACP adapter
serializes them only when the ACP profile advertises MCP forwarding support.
