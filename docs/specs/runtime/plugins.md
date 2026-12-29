# Plugin System, Marketplace & Theme Hot-Reload Runtime Specification

- **Status**: Proposal / Engineering Contract (ready for phased implementation)
- **Authority**: `DesktopRuntime` (`crates/desktop-runtime`) via `crates/core`, `crates/db`, `crates/config-switch`, `crates/vibex-backend`, and `crates/vibex-ui`
- **Related specs**:
  - [Architecture Baseline](../../architecture/baseline.md)
  - [UI Architecture Boundary](../../architecture/ui-boundary.md)
  - [MCP & Skills](mcp-and-skills.md)
  - [Database](database.md)
  - [Remote Protocol](remote-protocol.md)
  - [Remote Domain APIs](remote-domain-apis.md)
  - [Utility / Helper AI](helper-ai.md)
  - [Rust Dependencies](rust-dependencies.md)
  - [Packaging & PTY](packaging-and-pty.md)
  - [Error Handling](error-handling.md)
  - [Desktop Styling & Themes](../surfaces/desktop-styling-themes.md)
  - [Plugin System & Marketplace Surface Specification](../surfaces/plugins.md)

---

## 1. Scope, Authority & Ownership Invariants

The Vibex Plugin System enables users and developers to author, install, configure, update, preview, and publish extensible capabilities — spanning declarative AI workflow bundles, hot-reloadable visual themes, native-rendered interactive UI plugins, and MCP-backed backend services — without rebuilding Vibex or compromising its security model.

### 1.1 Sole Authority & Cross-Surface Boundaries

1. **`DesktopRuntime` is the sole authority for plugin state, registry transport, and execution policy.**
   - All plugin metadata, installation records, version history, pinned preferences, user settings, secret references, permission grants, marketplace catalog fetches, icon proxies, security advisory checks, archive verification, and publish uploads execute inside `DesktopRuntime` (`apps/desktop` authority seat or headless `apps/server`).
   - Clients (`apps/desktop` remote seat, `apps/mobile`, `apps/tui`) consume typed projections through `PluginBackend` (`crates/vibex-backend`) and Remote Protocol v2 (`crates/remote`). Clients never fetch marketplace catalogs, download untrusted plugin bundles directly from third-party publishers, or hold marketplace publish credentials outside the runtime.
   - The relay server (`apps/relay-server`) remains zero-knowledge encrypted transport only.
2. **Three-layer composable plugin model under one manifest.**
   - Every plugin uses one canonical manifest (`vibex-plugin.json`, `schemaVersion: "vibex-plugin.v1"`) and may combine any subset of three capability layers:
     - **Layer 1 — Declarative Resource & Theme Bundle**: Skills, Prompts, Hooks, MCP server descriptors, commands/menus/keybindings, and hot-reloadable Theme definitions (`vibex-theme-file.v1` and extensions). Zero custom script execution; 100% portable across Desktop, Mobile, TUI, and headless server.
     - **Layer 2 — Native Interactive UI Runtime (`nsh(js)`)**: Sandboxed TSX/Solid bundles distributed as UTF-8 ESM JS source (`ui/bundle.js`) importing Vibex's host-injected `@vibex/api` and `@vibex/ui` virtual module shims, locally AOT-compiled and cached into engine-matched QuickJS bytecode per host (`BYTECODE_VERSION`), and rendered natively through `nsh-platform-gpui` (`features = ["js"]`) on Desktop and `nsh` native views on Mobile. Runs on an isolated engine thread and interacts with Vibex exclusively through a capability-gated `HostChannel` bridged to `BackendFacade`.
     - **Layer 3 — Out-of-Process & Headless Backend Extensions**: Standard MCP servers (`stdio` / Streamable HTTP) and MCP Apps (`UiSurfaceMode::McpApp`, proxied via `McpAppBridgeService`) for heavy computation, persistent background watchers, database drivers, and tools directly callable by external CLI Agents. Future headless runtime hooks (e.g., Model Gateway filters) may optionally introduce Wasm Component Model / WIT inside `DesktopRuntime` without affecting the UI layer.
3. **Single embedded JavaScript UI engine invariant.**
   - `vibex-desktop` MUST embed at most one JavaScript UI engine: `nsh-platform-gpui` with its `js` feature (`nsh-engine/js-core`, `nsh-js`, `nsh-package`, `oxc_sourcemap`). Do not link a second QuickJS or script UI runtime alongside `nsh`.
   - **`webview` feature remains disabled on `nsh-platform-gpui`.** Enabling `nsh-platform-gpui/webview` pulls `gtk 0.18` + `webkit2gtk` on Linux, conflicting with Vibex's pinned `gtk = "0.19"` (`RUSTSEC-2024-0429` mitigation) and AppImage host graphics ABI rules ([packaging-and-pty.md](packaging-and-pty.md)). Rich HTML/Web plugin views use Vibex's existing sandboxed CDP `BrowserSurface` + `UiSurfaceMode::McpApp` pipeline.
4. **Backend mutual exclusion & atomic transactions.**
   - Every state-mutating plugin lifecycle operation (install, upgrade, switch version, uninstall, publish, unlist, withdraw) MUST be claimed atomically in `plugin_action_ledger` via an idempotency key before performing network I/O or filesystem swaps.
   - Package installation writes into a content-addressed staging directory verified by per-file SHA-256 before atomically flipping the active revision pointer. A failed update MUST leave the prior version, its runtime resources, and all persisted user settings intact.
5. **Zero secret leakage & host-held credentials.**
   - Plugin secret settings store `SecretRef` metadata in SQLite and materialize raw values only in the OS keychain (`vibex-config-switch` `os-keychain`) scoped to `(plugin_id, setting_key)`.
   - Plugins cannot read Provider credentials, Agent auth tokens, or other plugins' secrets.
   - Marketplace publishing credentials live exclusively in `DesktopRuntime` (`os-keychain`); AI Agents and plugin scripts never receive raw publish tokens.

---

## 2. Crate & Module Architecture

### 2.1 Dependency Direction

```text
crates/core (src/plugin.rs, src/ids.rs, src/error.rs)
  ├── crates/db (migrations v112+: plugins, plugin_versions, plugin_settings,
  │              plugin_secret_refs, plugin_permissions, plugin_advisories,
  │              plugin_action_ledger, plugin_published_drafts)
  ├── crates/vibex-ui (default-features = false; hot-reloadable ThemeCatalogSnapshot
  │                    in theme_catalog.rs + plugin theme namespace & validation)
  ├── crates/config-switch (PluginConfigService, PluginMarketService, publish_check,
  │                         advisory checker, immutable package store)
  ├── crates/vibex-backend (PluginBackend trait + NativeBackend / WebRemoteBackend)
  ├── crates/desktop-runtime (PluginRuntimeService, HostChannel RPC router,
  │                           MCP tool bridge, AI authoring & publish approval gate)
  ├── crates/agent (Agent tool bridge for plugin-declared tools, Skill/MCP projection)
  ├── crates/vibex-management-ui (Config Center `Plugins` section & 5-Tab detail workbench)
  └── apps/desktop (nsh-platform-gpui `js` feature, PluginHost, RightRail/Workbench/Bot/
                    Settings/Window slot mounting, hot-reload theme sync)
```

### 2.2 Dependency & License Policy Compliance

- Enabling `features = ["js"]` on the already-pinned `nsh-platform-gpui = "0.11.1"` adds `nsh-js`, `nsh-package`, `nsh-updater`, and `oxc_sourcemap` from crates.io under Apache-2.0 / MIT licenses, fully compatible with Vibex's `AGPL-3.0-or-later` policy ([rust-dependencies.md](rust-dependencies.md)).
- No vendored crates, Git patches, or forks are permitted. After updating `Cargo.toml` and `Cargo.lock`, regenerate license artifacts via `node scripts/check-licenses.mjs --write` and verify `pnpm check:licenses`.

---

## 3. Unified Plugin Package & Manifest Contract

### 3.1 Package Formats

1. **Development folder**: An unpacked local directory containing `vibex-plugin.json` at its root, mounted directly in `LocalDev` mode with file-watching hot reload.
2. **Distributable archive (`.vbxpkg`)**: A deterministic ZIP archive containing `vibex-plugin.json`, optional UTF-8 ESM JS UI bundle (`ui/bundle.js` + optional `ui/bundle.js.map` — raw `.nshc` QuickJS bytecode is strictly forbidden in packages for security and cross-version portability; the host compiles and caches engine-matched bytecode locally), declarative assets (`themes/*.json`, `skills/*/SKILL.md`, `prompts/*.md`, `assets/*`), optional `README.md`, and a manifest digest file (`CHECKSUMS.sha256`).
3. **Signed package envelope**: Marketplace distributions pair `.vbxpkg` with an Ed25519 signature over `CHECKSUMS.sha256` + canonical manifest metadata (verified via `nsh_package` / `ed25519-dalek` against Vibex's trust store and revocation list).

### 3.2 Package Hard Ceilings

Enforced identically by local `plugin_check`, runtime installer, and marketplace ingestion:

| Limit | Value | Rationale |
| --- | --- | --- |
| Max archive download size | `16 MiB` (`32 MiB` for wallpaper theme packs) | Prevents bandwidth/storage abuse while supporting crisp WebP assets |
| Max extracted total bytes | `32 MiB` (`64 MiB` with media assets) | Bounds decompression bombs |
| Max file count | `400` files | Keeps hashing, diffing, and review tractable |
| Max single non-media file | `2 MiB` | Prevents oversized bundles or accidental binary blobs |
| Max icon file size | `1 MiB` (PNG / WebP / monochrome SVG) | Matches existing `MAX_MARKET_ICON_BYTES` |
| Disallowed archive entries | Symlinks, path traversal (`..`), absolute paths, control characters | Strict sandbox confinement |

### 3.3 Canonical Manifest Schema (`vibex-plugin.json`)

```json
{
  "schemaVersion": "vibex-plugin.v1",
  "apiVersion": "1",
  "id": "acme.api-workbench",
  "slug": "api-workbench",
  "name": "API Workbench",
  "version": "1.4.2",
  "minVibexVersion": "0.2.0",
  "publisher": "acme",
  "license": "MIT",
  "description": "Native HTTP, WebSocket, and GraphQL inspector with workspace env sync.",
  "descriptionLocales": {
    "zh-CN": "原生 HTTP / WebSocket / GraphQL 调试工作台，自动读取项目环境变量。"
  },
  "category": "development",
  "tags": ["http", "api", "graphql"],
  "icon": "assets/icon.svg",
  "homepage": "https://example.invalid/api-workbench",
  "repository": "https://github.com/acme/vibex-api-workbench",
  "contributes": {
    "views": [
      {
        "id": "inspector",
        "title": "API Workbench",
        "slot": "right_rail",
        "entry": "ui/bundle.js",
        "icon": "assets/panel.svg",
        "supportsCompactMobile": true
      }
    ],
    "customEditors": [
      {
        "id": "openapi-viewer",
        "title": "OpenAPI Preview",
        "entry": "ui/bundle.js",
        "filePatterns": ["*.openapi.yaml", "*.openapi.json"],
        "priority": "option"
      }
    ],
    "themes": [
      {
        "path": "themes/midnight.json",
        "wallpaper": {
          "light": "assets/bg-light.webp",
          "dark": "assets/bg-dark.webp",
          "fit": "cover",
          "defaultOpacity": 0.18
        }
      }
    ],
    "commands": [
      {
        "id": "new-request",
        "title": "New API Request",
        "shortcut": "mod+shift+k",
        "when": "workspaceOpen"
      }
    ],
    "menus": [
      {
        "location": "file_tree_context",
        "command": "new-request",
        "when": "resourceExtname == .http"
      }
    ],
    "mcpServers": [
      {
        "id": "api-runner",
        "displayName": "API Workbench Runner",
        "transport": "stdio",
        "command": "npx",
        "args": ["-y", "@acme/api-workbench-mcp@1.4.2"],
        "stdioSandbox": "auto",
        "exposeToAgentsByDefault": true
      }
    ],
    "oauth": {
      "providerName": "Acme Cloud",
      "grantFlow": "authorization_code",
      "redirectMode": "custom_scheme",
      "authorizeUrl": "https://auth.example.invalid/oauth/authorize",
      "tokenUrl": "https://auth.example.invalid/oauth/token",
      "scopes": ["read", "write"],
      "pkce": true
    },
    "webhooks": [
      {
        "id": "events",
        "description": "Acme Events",
        "authKind": "hmac_sha256",
        "secretSetting": "webhook_secret",
        "signatureHeader": "x-acme-signature-256",
        "deliveryIdHeader": "x-acme-delivery",
        "handlerTool": "handle_event"
      }
    ],
    "schedules": [
      {
        "id": "sync",
        "description": "Sync Workspace",
        "intervalSecs": 300,
        "toolName": "sync_now",
        "enabledByDefault": false
      }
    ],
    "imChannels": [],
    "skills": ["skills/api-debug/SKILL.md"],
    "prompts": ["prompts/generate-tests.md"],
    "hooks": [],
    "agentTools": [
      {
        "name": "format_curl",
        "description": "Convert a saved API request into a redacted curl snippet.",
        "inputSchema": { "type": "object", "properties": { "requestId": { "type": "string" } } }
      }
    ],
    "settingsSchema": {
      "type": "object",
      "properties": {
        "timeoutMs": {
          "type": "integer",
          "title": "Request timeout (ms)",
          "default": 15000,
          "minimum": 1000,
          "maximum": 120000
        },
        "bearerToken": {
          "type": "string",
          "format": "secret",
          "title": "Default Bearer Token",
          "description": "Stored in the OS keychain and never exposed to Agents."
        }
      }
    }
  },
  "capabilities": {
    "workspace": ["read"],
    "git": [],
    "agent": ["helper_ai"],
    "theme": [],
    "network": {
      "http": [
        { "host": "*.example.invalid", "methods": ["GET", "POST"], "pathPrefixes": ["/v1/"] }
      ],
      "privateHosts": ["jira.internal:8443", "${setting:enterprise_host}"],
      "allowInsecureHttp": false
    },
    "storage": true,
    "notifications": true,
    "clipboard": true,
    "windows": { "maxCount": 1 },
    "openUrl": { "schemes": ["https"] }
  }
}
```

### 3.4 Canonical Core DTOs (`crates/core/src/plugin.rs`)

All wire structs derive `Debug, Clone, Serialize, Deserialize, PartialEq, Eq` with `#[serde(rename_all = "camelCase")]`:

```rust
/// Globally unique plugin identifier: `<publisher>.<slug>` or `local.<slug>`.
/// Regex: `^[a-z0-9][a-z0-9-]{0,31}\.[a-z0-9][a-z0-9-]{0,47}$`
pub struct PluginId(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSourceKind {
    BuiltIn,
    Marketplace,
    GitRepository,
    LocalDirectory,
    AiAuthored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginTrustTier {
    Official,
    Verified,
    Community,
    LocalDev,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginCategory {
    All,
    NativeUi,
    Theme,
    McpBundle,
    BotExtension,
    Connector,
    Development,
    Data,
    Productivity,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginVisibility {
    Public,
    Private,
    Unlisted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginAutoUpdatePolicy {
    /// Follow Vibex default: auto-update Official/Verified marketplace releases
    /// only when no new permissions are added; manual for Community/Git.
    Default,
    Auto,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginLifecycleState {
    Enabled,
    Disabled,
    PendingApproval,
    DisabledByAdvisory,
    Incompatible,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSlotKind {
    RightRail,
    WorkbenchTab,
    CustomEditor,
    BotStage,
    BotInspector,
    SettingsPage,
    StatusBar,
    FloatingWindow,
}
```

---

## 4. Theme Plugin & Hot-Reloadable Theme Catalog Contract

### 4.1 Removing the Boot-Only `OnceLock` Bottleneck (`crates/vibex-ui/src/theme_catalog.rs`)

Currently, `crates/vibex-ui/src/theme_catalog.rs` stores user themes in `static CUSTOM: OnceLock<Vec<GpuiThemeDefinition>>`, refusing any installation after startup (`CustomThemeInstallError::AlreadyInstalled`). To enable zero-restart theme plugins:

1. **Replace `OnceLock` with an atomically swappable catalog snapshot**:
   - Store `static CATALOG: RwLock<Arc<ThemeCatalogSnapshot>>` (or lock-free `ArcSwap<ThemeCatalogSnapshot>`), where `ThemeCatalogSnapshot` holds:
     - `generation: u64` (monotonically incremented on every reload);
     - `entries: Vec<Arc<GpuiThemeDefinition>>` ordered with built-ins first in their immutable index slots, followed by loose user `~/.vibex/themes/*.json` entries, followed by enabled plugin themes;
     - `origin_by_id: HashMap<String, ThemeOrigin>` (`BuiltIn` | `UserFile(PathBuf)` | `Plugin { plugin_id: PluginId, version: String }`).
   - Built-in theme indices (`0..THEMES.len()`) remain immutable across reloads so renderer index caches never silently shift onto the wrong palette.
   - Expose:
     ```rust
     pub fn reload_dynamic_themes(
         user_files: Vec<GpuiThemeDefinition>,
         plugin_themes: Vec<PluginThemeRegistration>,
     ) -> ThemeCatalogReloadSummary;

     pub fn catalog_generation() -> u64;
     pub fn theme_snapshot() -> Arc<ThemeCatalogSnapshot>;
     ```
2. **Stable plugin theme namespace isolation**:
   - Every theme contributed by a plugin receives a canonical catalog ID: `<plugin-slug>--<theme-slug>` (double-hyphen delimiter, which loose user theme files cannot author, guaranteeing zero accidental collisions with built-ins or standalone theme files).
   - Disabling or uninstalling the active theme plugin triggers an immediate catalog reload; `resolve_selection` transparently falls back to the appearance's default theme (`vibex-light` / `vibex-dark`) without panicking or leaving stale colors.
3. **Single-pass propagation across GPUI, Code Editor, and all NSH surfaces**:
   - On `BackendEvent::ThemeCatalogChanged { generation }` or `ThemeSelectionChanged`:
     1. `apps/desktop/src/theme.rs` re-runs `theme::apply_appearance(...)` through `Theme::update(cx, |theme| ...)` and `vibex_ui::apply_component_palette(...)`, refreshing GPUI, `gpui-component`, `gpui-base`, and `HighlightTheme`.
     2. `NshHostEnv::sync` (`apps/desktop/src/nsh_host.rs`) detects changed `cssVars.theme` overrides and pushes updated palettes to all mounted desktop NSH surfaces (`vibex-settings-ui`, `vibex-management-ui`, `vibex-bot-ui`, `vibex-forge-ui`, `vibex-usage-ui`, `vibex-topbar-ui`, `bot_live_pill`) and every active `nsh(js)` plugin view on the next frame.
     3. Active theme semantic colors project over Remote v2 so `apps/mobile` (`nsh`) and `apps/tui` (24-bit color mapping) stay synchronized.

### 4.2 Four Progressive Tiers of User-Authored Theme Plugins

| Tier | Contents | Runtime Required | Safety & Validation Gate |
| --- | --- | --- | --- |
| **Tier 1 · Palette & Syntax Pack** | `vibex-theme-file.v1` JSON (single or paired Light/Dark family), partial or full `semanticColors`, Chart 1–10 tokens, right-rail file icon hues, Tree-sitter `syntaxHighlight` | None (Layer 1) | Compiles through `vibex_ui::theme_files`; auto-derives missing `*-foreground` roles and enforces ≥ 4.5:1 WCAG AA text contrast |
| **Tier 2 · Full Atmosphere Pack** | Tier 1 + bundled static/animated WebP/PNG wallpapers (imported via `appearance_background.rs` content-addressed pipeline), recommended backdrop opacity/blur/overlay scrim, radii/border presets, recommended UI/code font family names, monochrome SVG icon overrides | None (Layer 1) | Reuses `appearance_background.rs` decompression-bomb, 5K edge downscale, and animation pixel ceilings; contrast gate flags readable overlay scrim shortfalls |
| **Tier 3 · Interactive & Dynamic Theme Plugin** | Tier 1/2 + `nsh(js)` Settings panel (live hue sliders, palette generators, third-party color-scheme JSON converters) and optional time-of-day / workspace / Agent-state palette switches via `vibex.theme.applyPreview` / `vibex.theme.registerRuntimeVariant` | `nsh(js)` (Layer 2) | Requires explicit `capabilities.theme: ["provide", "control"]`; every dynamic mutation passes contrast validation and rate limiting (≤ 2 updates/sec) |
| **Tier 4 · Ambient GPU Shader Backdrop** | Tier 1/2 + WGSL background shader via `nsh-platform-gpui`'s existing `shader` feature | `nsh(js)` + `shader` | Strictly capped frame rate; automatically pauses when window unfocused, on low-power mode, or when `reduced_motion == true`; degrades cleanly to solid theme ground |

### 4.3 Temporary Live Try-On (`ThemePreviewSession`)

Before installing or committing a marketplace theme plugin, the desktop surface may request a bounded in-memory preview (`PluginBackend::preview_plugin_theme`):
- Loads only the validated Tier 1/2 palette (and optional preview thumbnail/wallpaper) into a transient preview slot without modifying persisted `ThemeSelection` in SQLite.
- Closing the marketplace, switching appearance mode, or clicking `Revert` restores the persisted theme atomically.

---

## 5. `nsh(js)` Execution Sandbox, `@vibex/api` HostChannel & Security Model

### 5.1 Isolated QuickJS Engine & Resource Quotas

Each mounted plugin view instance runs inside an `nsh_platform_gpui::AppView` backed by an isolated `nsh_engine` QuickJS thread (8 MiB OS thread stack):

| Parameter | Default Embedding Limit (`nsh_core::js::Limits`) | Enforcement Behavior |
| --- | --- | --- |
| `memory_bytes` | `64 MiB` per plugin instance | Stops the plugin VM cleanly and displays error boundary card |
| `stack_bytes` | `2 MiB` | Converts infinite recursion into catchable `RangeError` |
| `load_budget` | `2,000 ms` | Aborts hanging module initialization |
| `call_budget` | `250 ms` per UI event/timer turn | Prevents UI stalls on runaway loops |
| `max_nodes` | `4,000` retained view nodes | Bounds native GPUI backing memory outside JS heap |
| `max_op_values` | `32,768` per commit batch | Prevents commit queue memory spikes |
| `max_canvas_ops` | `16,384` per canvas frame | Prevents GPU draw-list exhaustion |

#### 5.1.1 Crash-Loop Boot Sentinel & Automatic Safe Mode (`apps/desktop/src/plugin_host/boot_sentinel.rs`)

Before desktop plugin themes, visual effects, or UI slots load on startup, `begin_boot_watch` atomically increments `<vibex_home>/plugins/boot-sentinel.json`. Once the workbench window runs stably for 5 seconds, `mark_boot_stable` removes the file.
- If **2 consecutive startups** terminate abnormally before clearing the sentinel, the next startup automatically activates Safe Mode (`--safe-mode` equivalent), skipping all third-party plugin themes, visuals, `nsh(js)` slots, and dev watchers so users are never locked out of Vibex.
- Config Center (`Plugins`) displays a Safe Mode recovery banner allowing the user to disable or uninstall suspect plugins and click **Exit Safe Mode & reload** (`ManagementCommand::ExitPluginSafeMode`) without restarting.

#### 5.1.2 Per-Plugin HostChannel Rate & Concurrency Ceilings (`apps/desktop/src/plugin_host/router.rs`)

To prevent misbehaving scripts from flooding notifications, exhausting file descriptors, or stalling the host backend, `PluginRpcRateLimiter` enforces per-plugin ceilings:
- `vibex.ui.toast`: token bucket (burst `3`, refill `1` every `2s`).
- `vibex.http.request`: max `4` concurrent in-flight requests and `60` requests/min.
- `vibex.storage.kv.set`: max `10` writes/sec.
- Total concurrent async `HostChannel` RPCs: max `16` per mounted plugin context.

### 5.2 Capability Intersection, Upgrade Compatibility & Policy Enforcement

Effective permissions for every plugin call are the strict intersection:

```text
EffectiveGrant = ManifestCapabilities ∩ UserApprovedGrants ∩ HostPolicyCeiling
```

- Everything not explicitly declared in `vibex-plugin.json` is denied closed.
- **Startup Compatibility Reconciliation (`reconcile_installed_compatibility`)**: on runtime startup (and lazy initialization), `PluginConfigService` re-checks every installed plugin against `CURRENT_VIBEX_VERSION` (`minVibexVersion`), `PLUGIN_API_VERSION` (`apiVersion`, default `"1"`), and optional `nshRuntimeVersion` (bare SemVer such as `"0.11.0"` acts as a minimum feature floor `current >= required` so JS source plugins survive routine `nsh` upgrades without false breakage; explicit upper-bounded SemVer ranges such as `">=0.11.0, <0.12.0"` remain strictly enforced). Incompatible `Enabled` plugins transition non-destructively to `PluginLifecycleState::Incompatible` (disabling Layer 1 projections and evicting pooled MCP workers while preserving settings, permissions, and Keychain secrets), and recover automatically if host compatibility is restored.
- **Host Virtual Module Shims & Local AOT Bytecode Cache**: every mounted UI or headless plugin bundle receives host-injected `@vibex/api` and `@vibex/ui` virtual ES module chunks (`Bundle::with_chunks`), insulating published plugins from upstream `nsh` module reorganizations and allowing dual-purpose UI + connector bundles to run on headless `vibex-server`. Verified UTF-8 `ui/bundle.js` bundles are AOT-compiled on the host via `nsh_js::compile_chunk_bytecode` into `<vibex_home>/cache/plugin-bytecode/<engine_tag>/<key>.vbxbc`, authenticated with constant-time HMAC-SHA256 using a host-private `0600` `.cache-key` bound to `(nsh_engine::BYTECODE_VERSION, profile_tag, shim_version, shims, entry_source)`. When Vibex upgrades `nsh`, stale engine cache directories are pruned automatically and bundles recompile transparently from `ui/bundle.js`, falling back cleanly to `Bundle::source` on any cache or compile failure.
- **Enterprise / Private Network Proxy**: `capabilities.network.privateHosts` permits explicitly user-approved enterprise/LAN targets (exact host, `host:port`, `*.corp.local`, IPv4 CIDR `10.0.0.0/8`, or `${setting:<key>}`). Wildcard `*` is rejected, plain `http://` requires explicit `allowInsecureHttp: true` approval, and cloud instance metadata endpoints (`169.254.169.254`, `100.100.100.200`, `fd00:ec2::254`, `metadata.google.internal`) are unconditionally blocked even if listed.
- Every `nsh/host` RPC method name is validated against the plugin's `capabilities` prefix allowlist before reaching `BackendFacade`, and `plugin_check` performs static JS/TS analysis warning on undeclared `host.call(...)` invocations.

### 5.3 `@vibex/api` v1 Frozen HostChannel Contract (`crates/core/src/plugin_api_v1.rs`)

All calls follow typed JSON-RPC over `nsh_engine::HostChannel` (`await host.call(method, params)` / `host.on(event, handler)`), projected through frozen versioned `*V1` DTO structs in `crates/core/src/plugin_api_v1.rs` (enforced by golden serialization tests) rather than leaking internal domain structs directly:

| Namespace | Methods / Events | Required Capability | Approval / Rate Gate |
| --- | --- | --- | --- |
| `vibex.app.*` | `capabilities` (`PluginApiCapabilitiesV1`), `locale`, `settings` | Zero-privilege (`vibex.app.*`) | `capabilities` reports `apiVersion`, `nshRuntimeVersion`, `surface` (`desktop`/`server`/`mobile`/`tui`), supported slots, granted capabilities, and feature flags for progressive enhancement |
| `vibex.workspace.*` | `listWorkspaces`, `activeWorkspace`, `listFiles`, `readFile`, `writeFile`, `openFileAt(path, line, col)`, event `workspace.changed` | `workspace.read` / `workspace.write` | Scoped strictly to active workspace root; `writeFile` enforces path confinement and atomic writes; projected via `PluginApiWorkspaceV1` / `FileEntryV1` / `FileReadV1` / `FileWriteV1` |
| `vibex.git.*` | `status` (`PluginApiGitStatusV1`), `diff`, `branches`, `log`, `stage`, `commit`, `forge.summary` | `git.read` / `git.write` / `forge.read` | Mutating Git/Forge calls traverse `PermissionRequest` approval & write ledger |
| `vibex.agent.*` & `vibex.bot.*` | `activeSession` (`PluginApiSessionV1`), `subscribeTimeline`, `sendMessage`, `postCard`, `usageSnapshot`, `helperAi.complete`, `tools.respond` | `agent.read` / `agent.send` / `agent.helper_ai` / `agent.tools` | `helperAi.complete` routes through Vibex's existing [Helper AI](helper-ai.md) service (zero raw API keys exposed); `sendMessage` rate-limited and attributed to plugin |
| `vibex.ui.*` | `toast`, `confirm`, `openSlot`, `closeSlot`, `openWindow`, `setStatusBadge`, `registerCommand` | `ui.notify` / `ui.windows` / `ui.commands` | Bounded window count (`windows.maxCount`); toast rate-limited; never alters core chrome outside declared slots |
| `vibex.theme.*` | `current` (`PluginApiThemeV1`), `onChange`, `applyPreview`, `clearPreview`, `registerRuntimeVariant` | `theme.read` / `theme.provide` / `theme.control` | Contrast validation + 2 Hz throttle |
| `vibex.storage.*`, `vibex.secrets.*` & `vibex.http.*` | `kv.get/set/delete/list`, `secrets.has/requestSet`, `http.request` (`PluginApiHttpResponseV1`) | `storage` / `secrets` / `network.*` | Strictly namespaced by `plugin_id`; host proxy injects `${secret:...}` and auto-refreshed `${oauth:access_token}` in Rust and scrubs secrets from errors |
| `vibex.auth.*` | `status` (`PluginApiOAuthStatusV1`), `connect`, `disconnect` | Declared `contributes.oauth` | Supports `authorization_code` (ephemeral loopback, fixed loopback `redirectPorts`, or `vibex://oauth/callback/<slug>` custom scheme registered across Linux/macOS/Windows), `client_credentials`, and RFC 8628 `device_code` |
| `vibex.mcp.*` | `callOwnTool`, `listOwnTools`, `status` | Declared `contributes.mcpServers` | Bound to plugin's own managed MCP server(s); backed by pooled, sandboxed `stdio` workers or host-signed HTTP/SSE proxy |

### 5.4 Plugin MCP Tool Bridging, Secret-Free Proxy & Hardened Stdio Pool

When a plugin declares either `contributes.mcpServers` or lightweight `contributes.agentTools`:
1. **Secret-Free Layer 1 Projection & Default Agent Matrix**: `DesktopRuntime` syncs plugin MCP entries tagged `plugin:<plugin_id>` / `plugin-mcp:<plugin_id>:<server_id>` into SQLite `mcp_servers`. Literal `${secret:...}` and `${oauth:...}` templates are **never expanded into plaintext in SQLite**; startup reconciliation also scrubs any legacy pre-upgrade plaintext rows back to literal templates while preserving user-customized `agent_matrix` overrides. Newly installed MCP servers with `exposeToAgentsByDefault: true` automatically populate enabled `agent_matrix` rows for MCP-capable Agents.
2. **Loopback HTTP/SSE MCP Authentication Proxy (`crates/desktop-runtime/src/plugin_mcp_proxy.rs`)**: `DesktopRuntime` spawns an authority-owned loopback proxy (`http://127.0.0.1:<ephemeral>/mcp/plugin/<plugin_id>/<server_id>`) guarded by a per-runtime random bearer token checked in constant time. `AgentManager` rewrites plugin HTTP/SSE MCP server URLs to this loopback endpoint so Agent CLIs never receive raw Keychain secrets or stale OAuth tokens. On every request, the proxy resolves fresh Keychain secrets / auto-refreshes OAuth access tokens in host memory, forwards with redirects disabled, supports chunked request bodies, and relays `text/event-stream` SSE responses incrementally via HTTP/1.1 chunked streaming without buffering.
3. **Hardened Persistent `stdio` MCP Session Pool (`crates/config-switch/src/plugin_mcp_pool.rs`)**: `vibex.mcp.callOwnTool` reuses initialized `stdio` MCP children per `(home_dir, plugin_id, server_id, config_fingerprint)` with 5-minute idle TTL eviction, crash backoff, and immediate teardown on disable/uninstall/config rotation. Every child launches with `env_clear()` (forwarding only a minimal non-credential host allowlist + explicitly declared `env`) and optional OS sandboxing (`stdioSandbox`: `auto` | `required` | `env_scrub_only`) via macOS `/usr/bin/sandbox-exec` (Seatbelt denying `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.kube`, `Keychains`, and `vibex.db`) or Linux `bwrap` (mounting system dirs plus resolved user toolchain paths such as nvm/fnm/volta/cargo/pyenv/nix read-only while hiding `$HOME` root, sensitive dot-dirs, and `vibex.db`, falling back to `env_scrub_only` under `Auto` if unprivileged user namespaces are unavailable).
4. **Lightweight `agentTools` & `hide_from_agents`**: `agentTools` are served over Vibex's internal tool bridge with names `<slug>_<tool>` (capped at 64 ASCII chars). Toggling `expose_to_agents = false` withdraws tools from Agents while keeping UI panels and settings active. Disabling or uninstalling immediately tears down pooled MCP processes and unregisters Layer 1 entries.

### 5.5 Outbound URL Phishing Guard

Any external link declared in a plugin manifest (`homepage`, `repository`, `settingsSchema.helpUrl`, `keysUrl`) or opened via `openUrl`:
- MUST use `https://` (or explicitly granted scheme), carry a valid host, and contain **no** embedded `username:password@` userinfo segment.
- Before invoking the OS URL opener, the host presents a confirmation prompt showing the parsed host (converting IDNs to ASCII punycode alongside display form) and full URL so plugins cannot spoof trusted domains.

### 5.6 Event-Driven Connector Runtime (`webhooks`, `schedules`, `hooks`, `imChannels`)

Owned by `crates/desktop-runtime/src/plugin_connectors.rs` and `crates/im-channel/src/plugin_bridge.rs` so connectors work identically across Desktop and headless `vibex-server`:
1. **Inbound Webhooks (`contributes.webhooks`)**: Mounted at `POST /webhooks/plugins/{slug}/{hook_id}` on `apps/server` (`--webhook-bind`). Enforces a `2 MiB` body cap, constant-time `HMAC-SHA256` / `Bearer` / `StaticHeader` signature verification against Keychain-held `secretSetting`, bounded delivery-ID idempotency deduplication, strips auth headers before forwarding a frozen `PluginApiWebhookEventV1` payload to `handlerTool`.
2. **Scheduled Polling (`contributes.schedules`)**: Ticked from `DesktopRuntime`'s `ScheduledTaskRunner` loop with a `60s` floor, honoring per-schedule enablement (`__schedule_enabled.<schedule_id>` setting overriding `enabledByDefault`), exponential failure backoff (capped at 15 min), and frozen `PluginApiScheduleTickV1` payloads.
3. **Authority-Side Lifecycle Hooks (`contributes.hooks`)**: `DesktopRuntime` dispatches declarative JSON hook rules on `agent.turn.completed` (via `AgentManager` notifications), `workspace.file.saved` (via `FileHandle::write`), and `git.committed` (via `GitHandle::commit`), invoking matched `toolName` handlers asynchronously.
4. **Plugin-Driven IM Channels (`contributes.imChannels` & `ImChannelKind::Plugin`)**: Connector plugins implement arbitrary chat platforms (Slack, Discord, WeCom, DingTalk) without modifying core `ImChannelKind`. `PluginImAdapter` delegates outbound `send_text` / `send_markdown` / `edit_text` / `answer_callback` / `probe` / `create_thread` calls through `RuntimePluginImTransport` to the plugin's declared `outboundTool` / `probeTool`, while normalized `"imInboundEvents"` returned by the plugin's verified webhook or scheduled poller route directly into `ImChannelService::ingest_plugin_inbound`.

---

## 6. Marketplace Discovery, Security Advisories, Updates & Publishing

### 6.1 Two-Stage Marketplace Architecture

All marketplace HTTP operations execute strictly inside `DesktopRuntime` (`crates/config-switch`), enforcing the network boundary from [mcp-and-skills.md](mcp-and-skills.md): credentials-free `https://` only, loopback/private/link-local addresses rejected at every redirect hop (max 5 hops), bounded response bodies (`16 MiB` catalog cap, `1 MiB` icon cap), and shared request deadlines.

#### Stage 1 — Zero-Server GitHub Registry & Static Mirror Distribution (`vibex-ai/vibex-plugins`)

Designed to operate at **zero dedicated server and object-storage cost** while delivering full public discovery, immutable package downloads, Ed25519 signing, advisory blocking, and one-click public/private publishing:

1. **Official Public Index Repository (`https://github.com/vibex-ai/vibex-plugins`)**:
   - Canonical repository layout:
     ```text
     vibex-ai/vibex-plugins
     ├── registry/                      # Official & PR-submitted plugin entry pointers (<slug>.json)
     ├── advisories.v1.json             # Security advisory kill-switch manifest (maintained in-repo)
     ├── blocklist.v1.json              # Official marketplace blocklist (plugins, publishers, repositories)
     ├── scripts/build-catalog.mjs      # Deterministic indexer, validator & Ed25519 signer
     ├── .github/workflows/
     │   ├── verify-pr.yml              # Runs identical plugin_check validation on every PR
     │   └── publish-catalog.yml        # Runs every 30 min & on main merge → pushes `dist` branch
     └── (branch: dist)
         ├── catalog.v1.signed.json     # Atomic single-file signed envelope (payload + Ed25519 signature; eliminates CDN cache skew)
         ├── catalog.v1.json            # Compact signed catalog index (legacy dual-file fallback)
         ├── catalog.v1.json.sig        # Ed25519 signature generated using GitHub Actions Secrets
         ├── advisories.v1.signed.json  # Atomic single-file signed advisory envelope
         ├── advisories.v1.json         # Published advisory feed
         ├── advisories.v1.json.sig     # Ed25519 signature over advisories.v1.json
         ├── blocklist.v1.signed.json   # Atomic single-file signed blocklist envelope
         ├── blocklist.v1.json          # Published official marketplace blocklist feed
         └── blocklist.v1.json.sig      # Ed25519 signature over blocklist.v1.json
     ```
2. **Automated Catalog Indexing & Popularity Signals (Zero Telemetry Server)**:
   - Every 30 minutes (and immediately upon PR merge), `publish-catalog.yml` aggregates:
     - Curated / PR-submitted entries under `registry/`;
     - Public GitHub repositories tagged with topic `vibex-plugin` (`archived:false fork:false`, queried via stars/created-date slices to stay below GitHub Search's 1,000-result ceiling).
   - For each candidate release tag (`v<semver>` or `<slug>@<semver>`), CI validates `vibex-plugin.json`, verifies that the GitHub Release attaches `<slug>-<version>.vbxpkg` and `CHECKSUMS.sha256` within hard ceilings (§3.2), records SHA-256 digests, excludes advisory-flagged releases and anything matching `blocklist.v1.json` (by plugin ID, publisher/GitHub owner, or repository), and harvests **GitHub Stars** and **aggregate GitHub Release Asset download counts** for sorting without requiring any Vibex analytics server.
   - CI signs `catalog.v1.json`, `advisories.v1.json`, and `blocklist.v1.json` using the Ed25519 private key stored in `vibex-ai/vibex-plugins` GitHub Actions Secrets; Vibex binaries embed the corresponding Ed25519 public key and refuse unsigned or tampered feeds.
3. **Resilient Multi-Endpoint Static Fetch**:
   - `DesktopRuntime` queries static endpoints in priority order (never calling GitHub Search API from end-user desktops), preferring the atomic single-file signed envelope (`*.signed.json`, falling back to legacy `.json` + `.sig` only on HTTP `404`):
     1. GitHub Raw primary (`https://raw.githubusercontent.com/vibex-ai/vibex-plugins/dist/catalog.v1.signed.json`, 5-minute TTL);
     2. jsDelivr CDN fallback (`https://cdn.jsdelivr.net/gh/vibex-ai/vibex-plugins@dist/catalog.v1.signed.json`);
     3. Optional future custom CDN domain (`https://plugins.vibex-ai.dev/v1/catalog.v1.signed.json`, once deployed).
   - **Staleness guard**: A catalog whose `generatedAt` timestamp is older than `48 hours` is flagged stale so clients surface a clear freshness diagnostic rather than serving silently frozen data; on transient network outage, `DesktopRuntime` retains the last verified ETag cache without fabricating entries.
   - **Local search & filtering**: Because `catalog.v1.json` is compact (hundreds of KiB gzipped even at 1,000+ plugins), keyword search, category filtering, and sorting execute locally in `DesktopRuntime` at zero server compute cost.
4. **Publisher-Hosted Package & Asset Distribution**:
   - Distributable `.vbxpkg` archives and `CHECKSUMS.sha256` reside as immutable **GitHub Release Assets** on each publisher's own repository (`github.com/<owner>/<repo>/releases/download/<tag>/...`). Vibex pays zero archive storage or download egress.
   - Plugin icons and screenshots are fetched once by `DesktopRuntime` (falling back to owner avatar `https://github.com/<owner>.png?size=96`), sniffed by magic bytes (never trusting extensions), capped at `1 MiB`, cached by `(plugin_id, digest)`, and served to Desktop/Mobile clients as bytes.
5. **Zero-Server One-Click Publishing via GitHub OAuth Device Flow**:
   - **No Vibex OAuth backend required**: `DesktopRuntime` authenticates publishers directly using GitHub's **OAuth 2.0 Device Authorization Grant** (`POST https://github.com/login/device/code` → displays 8-character user code + verification URL → polls `POST https://github.com/login/oauth/access_token`). The resulting token is persisted strictly inside OS keychain (`vibex.plugin_publisher.github`) and is **never** exposed to Agents, plugin scripts, logs, or remote clients.
   - **Browsing, installing, theme try-on, updating, and AI-assisted local plugin creation require zero account sign-in**; GitHub Device Flow authentication is requested only when the user publishes publicly or enables private cross-device sync.
   - **Public publish (`visibility = Public`)**: After `plugin_check` passes and the user confirms the native Publish Confirmation Card, `DesktopRuntime`:
     1. Creates or updates the user's public GitHub repository (default `vibex-plugin-<slug>`), pushes source files + `vibex-plugin.json` + `README.md`, and sets topic `vibex-plugin`;
     2. Creates an immutable Git tag and GitHub Release (`v<version>`) attaching `<slug>-<version>.vbxpkg` and `CHECKSUMS.sha256`;
     3. Optionally opens an automated PR against `vibex-ai/vibex-plugins/registry/<slug>.json` for immediate CI indexing (or awaits the next 30-minute topic crawl).
   - **Private cross-device sync (`visibility = Private`, "Only me") at zero cost**: Publishes to the user's own **GitHub Private Repository** (`private: true`, tagged `vibex-plugin-private`). Any Vibex instance signed into the same publisher account discovers and installs its private plugins directly through `DesktopRuntime` — Vibex never stores or touches private user plugin code.
   - **Unlist & Withdraw**: Unlisting removes topic `vibex-plugin` (and updates/removes the `registry/` pointer via PR) so the listing leaves public discovery while existing installations remain intact; withdrawing marks the release tag unavailable or adds a withdrawal note.

#### Stage 2 — Optional Managed Community Registry Service (Future Evolution)

- Drop-in backend replacement behind the **identical** `catalog.v1.json` / `.vbxpkg` / `PluginBackend` wire contract if Vibex later introduces non-GitHub publisher accounts, in-app ratings/abuse reports, server-side dynamic malware scanning, or dedicated object storage (e.g., Cloudflare R2). Clients and plugin packages require zero format migration.

### 6.2 Security Advisory Kill-Switch & Official Marketplace Blocklist

To protect users against compromised releases and malicious actors while keeping full official governance over public marketplace discovery:

1. **Advisory sources**: `DesktopRuntime` fetches the Ed25519-signed `advisories.v1.json` feed from `vibex-ai/vibex-plugins` (`dist` branch across CDN / jsDelivr / GitHub Raw mirrors) plus configured upstream vulnerability advisories using bounded timeouts and concurrent fallback (head-start failover if primary stalls > 3 s). Updating `advisories.v1.json` on `main` triggers immediate CI signing and publication to all clients with zero server maintenance.
2. **Pre-install & periodic advisory enforcement**:
   - Every install, upgrade, and version switch checks `(plugin_id, version, sha256)` against active advisories before unpacking. A flagged version is **refused across every install path** (marketplace, pasted URL, direct archive).
   - Periodic background checks evaluate already-installed plugins; any match immediately transitions the plugin to `PluginLifecycleState::DisabledByAdvisory`, unmounts its UI views, revokes its MCP tools, and displays the advisory ID, severity, and plain-text reason in Config Center.
3. **Official Marketplace Blocklist (`blocklist.v1.json` + optional inline `catalog.v1.json.blocklist`)**:
   - Schema: `schemaVersion: "vibex-plugin-blocklist.v1"` (`PluginBlocklistDocument`) supporting three rule dimensions (each accepting either a full structured rule `{ ..., reason, action, blockedAtMs, referenceUrl }` or a shorthand string):
     - `blockedPlugins`: exact plugin ID (`<publisher>.<slug>`) or publisher wildcard (`<publisher>.*`);
     - `blockedPublishers`: publisher handle / GitHub username (normalized case-insensitively with optional `@` stripped). Anti-spoofing checks match against `entry.publisher`, `manifest.publisher`, the `<publisher>` prefix of `pluginId`, **and** any GitHub owner parsed from `repositoryUrl`, `manifest.repository`, `readmeUrl`, or release `downloadUrl` (so a banned GitHub user cannot bypass moderation by forging an innocent `publisher` name in `vibex-plugin.json`);
     - `blockedRepositories`: exact `owner/repo` (or GitHub/raw/jsDelivr URL normalized to `owner/repo`) for blocking a single compromised repository.
   - **Enforcement modes (`PluginBlockAction`)**:
     - `hide_from_market` (default): hides matching plugins and all public plugins from blocked publishers across `Discover` search, detail view, icon proxy, theme live try-on, update candidates, and auto-updates; refuses marketplace installs, remote URL / uploaded archive installs, updates, version switches, and `Public` publishing (`permission/plugin_blocked_by_blocklist`).
     - `quarantine`: applies everything in `hide_from_market`, plus immediately quarantines any already-installed matching plugin into `PluginLifecycleState::DisabledByAdvisory` (`last_error_code = "plugin_blocked_by_blocklist"`), evicts pooled MCP workers, disables Layer 1 projections, and blocks local folder attachment / private publishing.
   - **Signature integrity & anti-downgrade caching**: `DesktopRuntime` fetches `blocklist.v1.json` + `blocklist.v1.json.sig` concurrently with `catalog.v1.json`, verifies the Ed25519 signature against `OFFICIAL_PLUGIN_CATALOG_PUBLIC_KEY_B64`, unions it with any inline `catalog.v1.json.blocklist`, and retains the last verified on-disk `blocklist.v1.json` cache if mirrors are temporarily unreachable.

### 6.3 Update Governance, Permission Delta Diff & Version Pinning

1. **Compatibility & withdrawal filtering**:
   - Update resolution selects the highest strictly newer SemVer version (`target > installed`) that satisfies `minVibexVersion <= current_vibex_version`, `apiVersion`, and optional `nshRuntimeVersion` compatibility, and is **not** marked `withdrawn` or flagged by an advisory.
   - The marketplace latest version is retained separately in UI projections so users see when a newer release exists that requires upgrading Vibex first.
2. **Per-plugin `AutoUpdatePolicy`**:
   - `Default`: automatically updates `Official` / `Verified` marketplace releases **only if the permission delta is empty**; `Community` and `GitRepository` plugins always wait for manual user action.
   - `Auto`: auto-updates whenever permission delta is empty (still pauses for approval if new permissions appear).
   - `Manual`: notifies with an update badge; never auto-updates.
   - `LocalDirectory` and `pinned_version.is_some()` plugins never auto-update.
3. **Mandatory Permission & Content Delta Diff**:
   - Before applying any update, `DesktopRuntime` computes `PluginUpdateDelta`:
     - Added / removed `capabilities` (network hosts, workspace write, Git write, Helper AI, MCP execution, windows, theme control);
     - Added / removed `mcpServers`, `agentTools`, `skills`, `views`, `themes`, `settingsSchema` keys;
     - Bounded text diff summary for declarative files (up to 40 files / 256 KiB).
   - If `has_escalated_permissions == true`, auto-update pauses and transitions the pending upgrade to explicit user review.
4. **Version History, Switching & Pinning**:
   - Users can inspect all non-withdrawn compatible versions, switch to a previous release (automatically setting `pinned_version = Some(v)` so it is not immediately overwritten on the next check), or click `Resume following updates` (`pinned_version = None`).
   - Switching to a version whose `settingsSchema` conflicts with persisted configuration refuses the switch with a diagnostic rather than silently wiping user settings.

### 6.4 AI-Assisted Authoring & Host-Held Publishing Pipeline

Vibex exposes a dedicated set of runtime-governed authoring tools to Agents inside a plugin creation session (guided by a built-in `vibex-plugin-dev` Skill and generated `@vibex/api` `.d.ts` definitions):

| Runtime Tool | Side Effect | Permission / Approval Policy |
| --- | --- | --- |
| `plugin_scaffold` | Creates starter folder (`native_ui`, `theme`, `connector`, or `mcp_bundle` template) inside workspace or plugin dev root | Standard workspace file write approval |
| `plugin_check` | Read-only validation executing the exact ruleset used by marketplace ingestion (manifest schema, SemVer, file/byte ceilings, symlink/traversal checks, icon validation, theme 4.5:1 contrast check, static JS bundle & `.nshc` prohibition check, permission inventory extraction) | Auto-allowed (read-only, zero network) |
| `plugin_preview_load` | Mounts/reloads local dev directory into sandboxed preview slots and registers hot theme preview | Requires user approval on first load and whenever `manifest_permissions_hash` or content digest changes after approval |
| `plugin_publish` | Prepares a publish draft (`slug`, `version`, `visibility`, `releaseNotes`, `checkedFiles`, `addsSummary`, `fileDiff`) and opens a **blocking native Publish Confirmation Card** | Auto-opens confirmation UI; actual upload runs **only** after explicit user click, using `DesktopRuntime`-held credentials |
| `plugin_mine` | Lists the signed-in user's published plugins, versions, visibility, and audit findings | Auto-allowed (read-only) |
| `plugin_unlist` / `plugin_withdraw` | Opens confirmation card to unlist a plugin or withdraw a specific version | Requires explicit user confirmation card |

**Re-approval on local AI edits**: When an AI-authored or local-dev plugin is modified on disk, `DesktopRuntime` recomputes its manifest permission fingerprint and file digest. If permissions expanded or an unapproved script changed, the plugin moves to `PendingApproval` until the user reviews the delta and clicks `Approve & Reload`.

---

## 7. Durable Persistence (`crates/db`, Schema v112+)

All plugin state lives in `DesktopRuntime`'s SQLite database (WAL mode, transactional boundaries per [database.md](database.md)):

```sql
CREATE TABLE plugins (
  plugin_id               TEXT PRIMARY KEY,
  slug                    TEXT NOT NULL,
  display_name            TEXT NOT NULL,
  source_kind             TEXT NOT NULL, -- built_in | marketplace | git_repository | local_directory | ai_authored
  trust_tier              TEXT NOT NULL, -- official | verified | community | local_dev
  category                TEXT NOT NULL,
  lifecycle_state         TEXT NOT NULL, -- enabled | disabled | pending_approval | disabled_by_advisory | incompatible | error
  installed_version       TEXT NOT NULL,
  pinned_version          TEXT,
  auto_update_policy      TEXT NOT NULL DEFAULT 'default', -- default | auto | manual
  expose_tools_to_agents  INTEGER NOT NULL DEFAULT 1,
  idle_keep_forever       INTEGER NOT NULL DEFAULT 0,
  source_uri              TEXT,          -- marketplace catalog ref, git repo, or local dev path
  created_by_session_id   TEXT,          -- non-null when authored in a Vibex AI session
  active_content_sha256   TEXT NOT NULL,
  manifest_json           TEXT NOT NULL,
  last_used_at_ms         INTEGER,
  last_error_code         TEXT,
  last_error_message      TEXT,
  installed_at_ms         INTEGER NOT NULL,
  updated_at_ms           INTEGER NOT NULL,
  deleted_at_ms           INTEGER
);

CREATE TABLE plugin_versions (
  plugin_id               TEXT NOT NULL,
  version                 TEXT NOT NULL,
  content_sha256          TEXT NOT NULL,
  install_dir             TEXT NOT NULL, -- content-addressed path under VIBEX_HOME/plugins/store/
  signature_verified      INTEGER NOT NULL DEFAULT 0,
  manifest_json           TEXT NOT NULL,
  installed_at_ms         INTEGER NOT NULL,
  PRIMARY KEY (plugin_id, version)
);

CREATE TABLE plugin_permissions (
  plugin_id               TEXT NOT NULL,
  capability_key          TEXT NOT NULL, -- e.g. "workspace.read", "network.http:api.github.com", "agent.helper_ai"
  granted                 INTEGER NOT NULL,
  granted_version         TEXT NOT NULL,
  granted_at_ms           INTEGER NOT NULL,
  PRIMARY KEY (plugin_id, capability_key)
);

CREATE TABLE plugin_settings (
  plugin_id               TEXT NOT NULL,
  setting_key             TEXT NOT NULL,
  value_json              TEXT NOT NULL, -- non-secret settings only
  updated_at_ms           INTEGER NOT NULL,
  PRIMARY KEY (plugin_id, setting_key)
);

CREATE TABLE plugin_secret_refs (
  secret_ref_id           TEXT PRIMARY KEY,
  plugin_id               TEXT NOT NULL,
  setting_key             TEXT NOT NULL,
  backend                 TEXT NOT NULL, -- os_keychain
  setup_state             TEXT NOT NULL, -- configured | missing
  lookup_key              TEXT NOT NULL,
  redacted_hint           TEXT NOT NULL,
  updated_at_ms           INTEGER NOT NULL,
  UNIQUE (plugin_id, setting_key)
);

CREATE TABLE plugin_advisories (
  advisory_id             TEXT PRIMARY KEY,
  plugin_id               TEXT NOT NULL,
  affected_version_range  TEXT NOT NULL,
  severity                TEXT NOT NULL, -- critical | high | moderate
  reason                  TEXT NOT NULL,
  reference_url           TEXT,
  fetched_at_ms           INTEGER NOT NULL
);

CREATE TABLE plugin_action_ledger (
  idempotency_key         TEXT PRIMARY KEY,
  plugin_id               TEXT NOT NULL,
  action_kind             TEXT NOT NULL, -- install | update | switch_version | uninstall | publish | unlist | withdraw
  status                  TEXT NOT NULL, -- claimed | succeeded | failed
  error_code              TEXT,
  created_at_ms           INTEGER NOT NULL,
  updated_at_ms           INTEGER NOT NULL
);

CREATE TABLE plugin_published_drafts (
  draft_id                TEXT PRIMARY KEY,
  slug                    TEXT NOT NULL,
  source_dir              TEXT NOT NULL,
  version                 TEXT NOT NULL,
  visibility              TEXT NOT NULL, -- public | private
  release_notes           TEXT NOT NULL,
  last_check_json         TEXT NOT NULL,
  updated_at_ms           INTEGER NOT NULL
);
```

---

## 8. `PluginBackend` Trait & Remote Protocol v2 Surface

Added to `crates/vibex-backend/src/plugin.rs` and mirrored in `crates/core/src/remote.rs` + `crates/remote`:

```rust
#[async_trait]
pub trait PluginBackend: Send + Sync {
    // Installed & lifecycle
    async fn list_installed_plugins(&self) -> VibexResult<PluginInstalledListResponse>;
    async fn get_plugin_detail(&self, req: PluginDetailRequest) -> VibexResult<PluginDetailResponse>;
    async fn set_plugin_enabled(&self, req: MutationRequest<PluginSetEnabledRequest>) -> VibexResult<InstalledPlugin>;
    async fn set_plugin_settings(&self, req: MutationRequest<PluginSettingsUpdateRequest>) -> VibexResult<InstalledPlugin>;
    async fn set_plugin_secret(&self, req: MutationRequest<PluginSecretSetRequest>) -> VibexResult<PluginSecretStatus>;
    async fn set_plugin_permissions(&self, req: MutationRequest<PluginPermissionsUpdateRequest>) -> VibexResult<InstalledPlugin>;
    async fn set_plugin_auto_update(&self, req: MutationRequest<PluginAutoUpdateRequest>) -> VibexResult<InstalledPlugin>;
    async fn set_plugin_tools_exposed(&self, req: MutationRequest<PluginToolsExposedRequest>) -> VibexResult<InstalledPlugin>;
    async fn mark_plugins_kept(&self, req: MutationRequest<PluginBatchIdsRequest>) -> VibexResult<()>;
    async fn batch_disable_plugins(&self, req: MutationRequest<PluginBatchIdsRequest>) -> VibexResult<PluginBatchResult>;
    async fn batch_uninstall_plugins(&self, req: MutationRequest<PluginBatchIdsRequest>) -> VibexResult<PluginBatchResult>;

    // Marketplace & updates
    async fn search_plugin_market(&self, req: PluginMarketSearchRequest) -> VibexResult<PluginMarketSearchResponse>;
    async fn get_plugin_market_detail(&self, req: PluginMarketDetailRequest) -> VibexResult<PluginMarketDetail>;
    async fn get_plugin_market_icon(&self, plugin_id: &PluginId) -> VibexResult<MarketIcon>;
    async fn inspect_plugin_install(&self, req: PluginInstallInspectRequest) -> VibexResult<PluginInstallPlan>;
    async fn install_plugin(&self, req: MutationRequest<PluginInstallRequest>) -> VibexResult<InstalledPlugin>;
    async fn check_plugin_updates(&self) -> VibexResult<PluginUpdateCheckResponse>;
    async fn update_plugin(&self, req: MutationRequest<PluginUpdateRequest>) -> VibexResult<InstalledPlugin>;
    async fn switch_plugin_version(&self, req: MutationRequest<PluginSwitchVersionRequest>) -> VibexResult<InstalledPlugin>;
    async fn pin_plugin_version(&self, req: MutationRequest<PluginPinVersionRequest>) -> VibexResult<InstalledPlugin>;
    async fn uninstall_plugin(&self, req: MutationRequest<PluginUninstallRequest>) -> VibexResult<()>;

    // Local dev, theme preview, publisher Device Flow auth & publishing
    async fn check_local_plugin(&self, req: PluginLocalCheckRequest) -> VibexResult<PluginCheckReport>;
    async fn attach_local_plugin(&self, req: MutationRequest<PluginLocalAttachRequest>) -> VibexResult<InstalledPlugin>;
    async fn preview_plugin_theme(&self, req: PluginThemePreviewRequest) -> VibexResult<PluginThemePreviewPayload>;
    async fn get_publisher_account(&self) -> VibexResult<Option<PluginPublisherAccount>>;
    async fn start_publisher_device_auth(&self) -> VibexResult<PluginPublisherDeviceAuthChallenge>;
    async fn poll_publisher_device_auth(&self, req: PluginPublisherDeviceAuthPollRequest) -> VibexResult<PluginPublisherDeviceAuthStatus>;
    async fn sign_out_publisher(&self, req: MutationRequest<()>) -> VibexResult<()>;
    async fn list_my_published_plugins(&self) -> VibexResult<PublishedPluginsResponse>;
    async fn publish_plugin(&self, req: MutationRequest<PluginPublishRequest>) -> VibexResult<PublishedPluginVersion>;
    async fn set_published_visibility(&self, req: MutationRequest<PluginVisibilityRequest>) -> VibexResult<PublishedPluginSummary>;
    async fn withdraw_published_version(&self, req: MutationRequest<PluginWithdrawVersionRequest>) -> VibexResult<()>;

    // Remote client UI bundle hydration (verified by SHA-256) & theme sync
    async fn fetch_plugin_ui_bundle(&self, req: PluginUiBundleRequest) -> VibexResult<PluginUiBundleBytes>;
    async fn list_enabled_plugin_themes(&self) -> VibexResult<Vec<PluginEnabledThemePayload>>;

    // Plugin-level OAuth 2.0 (authorization_code, client_credentials, RFC 8628 device_code)
    async fn get_plugin_oauth_status(&self, plugin_id: PluginId) -> VibexResult<PluginOAuthStatus>;
    async fn prepare_plugin_oauth_connect(&self, plugin_id: PluginId) -> VibexResult<PluginOAuthConnectParams>;
    async fn exchange_plugin_oauth_code(&self, req: MutationRequest<PluginOAuthCodeExchangeRequest>) -> VibexResult<PluginOAuthStatus>;
    async fn connect_plugin_oauth_client_credentials(&self, req: MutationRequest<PluginId>) -> VibexResult<PluginOAuthStatus>;
    async fn start_plugin_oauth_device_flow(&self, plugin_id: PluginId) -> VibexResult<PluginOAuthDeviceAuthStart>;
    async fn poll_plugin_oauth_device_flow(&self, device_code_id: String) -> VibexResult<PluginPublisherDeviceAuthStatus>;
    async fn clear_plugin_oauth_tokens(&self, req: MutationRequest<PluginId>) -> VibexResult<()>;

    // Authority-hosted secret-injected HTTP proxy, KV storage & pooled own-MCP calls
    async fn proxy_plugin_http_request(&self, req: PluginProxyHttpRequest) -> VibexResult<PluginProxyHttpResponse>;
    async fn plugin_kv_get(&self, req: PluginKvGetRequest) -> VibexResult<Value>;
    async fn plugin_kv_set(&self, req: MutationRequest<PluginKvSetRequest>) -> VibexResult<()>;
    async fn plugin_kv_delete(&self, req: MutationRequest<PluginKvDeleteRequest>) -> VibexResult<bool>;
    async fn plugin_kv_list(&self, req: PluginKvListRequest) -> VibexResult<PluginKvListResponse>;
    async fn call_plugin_own_mcp_tool(&self, req: PluginCallOwnMcpToolRequest) -> VibexResult<Value>;
}
```

### Bounded Payload Invariant (Remote v2)

- `search_plugin_market` and `list_installed_plugins` return compact header summaries only (`limit <= 50`, opaque `next_cursor`, never embedding full README bodies, icon bytes, or file diffs).
- Full README Markdown, version history, and update diffs are fetched lazily via `get_plugin_market_detail` / `inspect_plugin_install`.
- `fetch_plugin_ui_bundle` returns a content-addressed UTF-8 JS bundle (`ui/bundle.js`) verified against `active_content_sha256`; the host compiles and caches engine-matched QuickJS bytecode locally per `BYTECODE_VERSION`.

---

## 9. Validation, Error Matrix & Security Invariants

| Condition | Error Category & Stable Code | Required Behavior |
| --- | --- | --- |
| Invalid `plugin_id` / `slug` / SemVer | `validation/plugin_manifest_invalid` | Reject before unpack or persistence; report exact JSON field path |
| Unknown `schemaVersion` or incompatible `minVibexVersion` | `capability/plugin_incompatible` | List as `Incompatible` with required Vibex version; never execute code |
| Archive exceeds file count, byte limit, or contains symlink/`..` | `validation/plugin_archive_unsafe` | Abort staging; delete temporary directory; report offending entry |
| SHA-256 digest or Ed25519 signature mismatch | `permission/plugin_integrity_failed` | Refuse install/load; record audit entry |
| Catalog or advisory Ed25519 signature invalid or stale (> 48 h) | `permission/plugin_catalog_untrusted` | Refuse untrusted catalog; keep last verified cache and surface diagnostic |
| Publish requested without signed-in publisher GitHub account | `provider/plugin_publisher_auth_required` | Prompt GitHub OAuth Device Flow dialog before upload |
| GitHub OAuth Device Flow challenge expired or denied | `provider/plugin_publisher_device_expired` | Clear pending challenge and offer one-click retry |
| Package matches active security advisory | `permission/plugin_blocked_by_advisory` | Refuse install across all paths; auto-disable if already installed |
| Plugin, publisher, or repository matches official marketplace blocklist | `permission/plugin_blocked_by_blocklist` | Hide from Discover/Detail/Icon/Preview/Updates; refuse installs & public publishing; auto-quarantine if `action == quarantine` |
| Upgrade introduces new capabilities without user consent | `permission/plugin_permission_escalation_required` | Block silent auto-update; return `PluginUpdateDelta` for interactive review |
| Plugin requests undeclared `HostChannel` RPC or host | `permission/plugin_capability_denied` | Deny closed; log redacted diagnostic to plugin Diagnostics stream |
| QuickJS hits `memory_bytes` / `call_budget` / `max_nodes` | `process/plugin_resource_limit_exceeded` | Terminate offending plugin VM only; host workbench keeps 120fps stability |
| Theme entry fails JSON/color parse or 4.5:1 contrast floor | `validation/plugin_theme_invalid` | Skip malformed entry with actionable diagnostic; keep valid sibling themes |
| Non-HTTPS, private/loopback, or userinfo URL in manifest | `validation/plugin_url_rejected` | Reject at manifest validation & runtime open-link guard |
| Concurrent duplicate install/update/publish mutation | `conflict/plugin_action_in_flight` | Resolve idempotently via `plugin_action_ledger` |

### Wrong vs Correct Patterns

#### Wrong (Boot-only theme cache & silent upgrade)

```rust
// Wrong: fails on second call and forces app restart after installing a theme plugin.
static CUSTOM: OnceLock<Vec<GpuiThemeDefinition>> = OnceLock::new();
CUSTOM.set(themes)?;

// Wrong: auto-updating a plugin that newly requests `workspace.write`.
if remote.version > installed.version {
    download_and_replace_in_place(&remote).await?;
}
```

#### Correct (Hot-reloadable snapshot & permission-diff gated atomic swap)

```rust
// Correct: atomically swap theme snapshot while keeping built-in index positions fixed.
let summary = vibex_ui::reload_dynamic_themes(user_files, enabled_plugin_themes);
runtime.emit(BackendEvent::ThemeCatalogChanged { generation: summary.generation });

// Correct: verify advisory + compute permission delta + stage verified archive before flip.
advisory_service.assert_clean(&candidate).await?;
let delta = compute_update_delta(&installed.manifest, &candidate.manifest);
if delta.has_escalated_permissions && !req.approved_new_permissions {
    return Err(VibexError::permission(
        "plugin_permission_escalation_required",
        "New permissions require explicit user approval before updating",
    ));
}
let staged = stage_and_verify_sha256(&candidate).await?;
repo.atomic_switch_active_version(&installed.plugin_id, &staged)?;
```

---

## 10. Phased Implementation Plan & Verification Gates

### Phase 0 — Theme Hot-Reload Foundation & Core Contracts
- Replace `OnceLock` in `crates/vibex-ui/src/theme_catalog.rs` with `ThemeCatalogSnapshot` + `reload_dynamic_themes` + `<plugin-slug>--<theme-slug>` namespace tests.
- Add `crates/core/src/plugin.rs`, `PluginId`, `ManagementSection::Plugins`, SQLite migration v112+, and `PluginBackend` trait stubs.
- **Gate**: `cargo test -p vibex-ui theme` + `cargo test -p vibex-db plugin` + `pnpm check:rust`.

### Phase 1 — Config Center `Plugins` Tab, Theme Plugins (Tier 1–2) & Zero-Server Registry
- Bootstrap `vibex-ai/vibex-plugins` CI pipeline (`verify-pr.yml`, 30-min `publish-catalog.yml` with topic slicing, Ed25519 signing via Actions Secrets, `advisories.v1.json`, and jsDelivr / Pages mirror endpoints).
- Implement `PluginConfigService`, `plugin_check`, local directory/archive install, signed static catalog + mirror fetcher, icon proxy, advisory checker, update delta calculator, and version pinning.
- Support zero-restart Tier 1–2 Theme Plugins (with temporary live preview) and Layer 1 MCP/Skill/Prompt/Hook bundles.
- **Gate**: `cargo test -p vibex-config-switch plugin` + desktop theme hot-reload tests + `pnpm check:licenses`.

### Phase 2 — `nsh(js)` Native UI Runtime & `@vibex/api` HostChannel
- Enable `features = ["js"]` (keeping `webview` disabled) on `nsh-platform-gpui = "0.11.0"`.
- Build `PluginHost` (`apps/desktop/src/plugin_host.rs`), `HostChannel` ↔ `BackendFacade` capability router, `Limits` enforcement, local dev file watcher + hot reload, and generated `@vibex/api` `.d.ts` SDK.
- Mount initial slots (`RightRail`, `WorkbenchTab`, `BotStage`, `BotInspector`, `SettingsPage`, `FloatingWindow`).
- **Gate**: `pnpm check:licenses`, `pnpm check:rust`, automated sandbox tests (OOM, infinite loop, unauthorized host RPC, path traversal, Linux `gtk` graph verification).

### Phase 3 — AI Authoring, Custom Editors, Dynamic Themes (Tier 3–4) & Zero-Server One-Click Publishing
- Ship `vibex-plugin-dev` Skill + runtime authoring tools (`plugin_scaffold`, `plugin_check`, `plugin_preview_load`, `plugin_publish`, `plugin_mine`, `plugin_unlist`).
- Implement GitHub OAuth 2.0 Device Flow publisher sign-in (`os-keychain`), one-click Public publish (create/push repo + `vibex-plugin` topic + immutable Release Asset `.vbxpkg` + optional `vibex-ai/vibex-plugins` PR) and zero-cost Private ("Only me") sync via user-owned GitHub Private Repositories.
- Add `customEditors` file association, lightweight `agentTools` MCP bridge with `hide_from_agents` toggle, Tier 3–4 dynamic/shader themes, Mobile `nsh` UI plugin hydration, and optional Stage 2 managed registry swap support.
- **Gate**: Full `pnpm check`, `pnpm check:mobile-native`, remote v2 payload/resync tests, and end-to-end install → permission-diff upgrade → rollback → Device Flow publish confirmation tests.
