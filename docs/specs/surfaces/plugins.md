# Vibex Plugin System, Marketplace & Theme Surface Specification

- **Status**: Proposal / Engineering Contract (ready for phased implementation)
- **Supported Surfaces**:
  - **Desktop (`apps/desktop`, `crates/vibex-management-ui`, `crates/vibex-nsh-ui`, `crates/vibex-settings-ui`)**: Full Config Center `Plugins` tab, 5-Tab detail workbench, live theme try-on & hot-reload, `nsh(js)` native UI extension slots, local dev hot reload, AI authoring, and publishing confirmation flow.
  - **Mobile (`apps/mobile`, `crates/vibex-mobile-ui`)**: Compact Config Center plugin browsing, install/enable/update/uninstall management, synced theme application, and compact-compatible `nsh(js)` UI plugins (`supportsCompactMobile: true`). Local folder watching and desktop-only floating windows remain desktop-only.
  - **TUI (`apps/tui`, `crates/vibex-tui`)**: Installed plugin list, enable/disable, update check, bundle resource management (MCP/Skills/Prompts/Hooks), and mapped 24-bit theme colors. Interactive `nsh(js)` visual panels remain out of scope for TUI.
- **Related specs**:
  - [Plugin System, Marketplace & Theme Hot-Reload Runtime Specification](../runtime/plugins.md)
  - [Architecture Baseline](../../architecture/baseline.md)
  - [UI Architecture Boundary](../../architecture/ui-boundary.md)
  - [Desktop Styling & Themes](desktop-styling-themes.md)
  - [Desktop Components](desktop-components.md)
  - [Desktop Surfaces](desktop-surfaces.md)
  - [Auth & Management State](auth-and-management-state.md)
  - [Workspace, Editor & Git](workspace-editor-git.md)
  - [Vibex Bot Live Stage Surface](bot-live-stage.md)
  - [Mobile Native](mobile-native.md)

---

## 1. Design Thesis, Visual Contract & Copy Rules

Plugin management lives inside Vibex's existing **Config Center** (`crates/vibex-management-ui`) rather than introducing a separate standalone store window. Users move naturally between discovering public plugins, managing installed plugins, previewing themes, creating plugins with AI, and publishing their own packages within one calm, borderless, three-tier tonal workbench (`1120 px` centered stage).

### 1.1 Mandatory GPUI Kit & Vibex Surface Invariants

1. **Semantic tokens only**: All surfaces, strokes, badges, typography, and preview swatches resolve through `NshTheme` / `cx.theme()` derived from `crates/vibex-ui/theme/tokens.json`. Never hardcode hex literals for UI chrome (only theme preview swatches paint the candidate theme's own compiled colors).
2. **Right-rail surface harmony**: Any plugin view mounted inside Project mode's right rail MUST paint the shared `right-rail-surface` ground (`docs/specs/surfaces/desktop-styling-themes.md`) via host theme overrides so plugin panels blend seamlessly with Files, Git, and Child Agents.
3. **State never relies on color alone**: Lifecycle states (`Enabled`, `Disabled`, `Update available`, `Needs approval`, `Blocked by security advisory`, `Incompatible`, `Error`) always combine an icon or indicator dot with explicit localized text.
4. **Vibex copy discipline**:
   - **No trailing ellipses (`…` / `...`)** on buttons, menu items, or triggers (`Import local folder`, `Create with AI`, `Publish plugin`, `Review & update`, `Open panel`).
   - Use concrete verb + object labels (`Install plugin`, `Apply theme`, `Approve & update`, `Pin v1.4.2`, `Uninstall plugin`) rather than vague `OK` / `Confirm`.
   - Use `icons/vibex/trash-2.svg` (never `IconName::Delete`) for destructive uninstall/delete actions in GPUI surfaces.
   - Respect `reduced_motion` across card grid reveals, theme preview banners, and Tier 4 shader backdrops.
5. **Canonical Localization Vocabulary**:

| Concept | English (`en`) | Simplified Chinese (`zh-CN`) | Traditional Chinese (`zh-TW`) |
| --- | --- | --- | --- |
| Config Center top tab | `Plugins` | `插件` | `外掛` |
| Sub-view 1 | `Discover` | `发现市场` | `探索市集` |
| Sub-view 2 | `Installed` | `已安装` | `已安裝` |
| Sub-view 3 | `Published` | `我的发布` | `我的發佈` |
| Primary AI creation CTA | `Create with AI` | `用 AI 创建插件` | `用 AI 建立外掛` |
| Local / link import action | `Import` | `导入插件` | `匯入外掛` |
| Trust badges | `Official` / `Verified` / `Community` / `Local dev` | `官方` / `认证` / `社区` / `本地开发` | `官方` / `認證` / `社群` / `本機開發` |
| Visibility labels | `Public` / `Only me` / `Unlisted` | `公开` / `仅自己可见` / `已下架` | `公開` / `僅自己可見` / `已下架` |
| Theme live try-on CTA | `Try theme` / `Keep theme` / `Revert` | `试穿主题` / `保留主题` / `恢复原主题` | `試套主題` / `保留主題` / `還原主題` |
| Security advisory block | `Blocked for safety` | `已因安全通告停用` | `已因安全通告停用` |

---

## 2. Config Center `Plugins` Tab (`crates/vibex-management-ui`)

### 2.1 Top Navigation Integration (`nav.rs`)

Add `ManagementSection::Plugins` as the 6th entry in the recessed 52 px Config Center top pill strip alongside `Agents`, `Providers`, `MCP`, `Skills`, and `Prompts`:
- Icon: `icons::blocks()` (or `icons::puzzle()`).
- Count pill: number of enabled installed plugins; when pending updates or advisory warnings exist, display a subtle semantic status dot beside the count.

### 2.2 Stage Toolbar (Persistent Across Sub-Views)

Directly below the top nav inside the `1120 px` centered stage:
- **Leading**: 3-segment switcher (`Discover` | `Installed (N)` | `Published (M)`).
- **Trailing**:
  - `Import` dropdown button (`Load local folder`, `Install from archive (.vbxpkg)`, `Paste repository or link`);
  - Primary accent CTA `Create with AI`.

### 2.3 Sub-View 1: `Discover` (Public Marketplace Catalog)

Mirrors the visual rhythm of `crates/vibex-management-ui/src/mcp/market.rs` and `skills/market.rs`:
- **Filter bar**: search input (`Search plugins, themes, and tools`), category filter chips (`All`, `Native Panels`, `Themes`, `MCP Bundles`, `Bot Extensions`, `Connectors`, `Development`, `Data`, `Productivity`, `Other`), trust filter (`All`, `Official & Verified`), and sort dropdown (`Popular`, `Recently updated`, `Newest`).
- **1–3 column responsive `card_grid`** (`card_grid_columns`, 16 px gap):
  - **Standard plugin card**: verified icon tile (proxied from `DesktopRuntime`), display name, trust badge, 2-line clamped summary, asset summary chips (e.g., `Panel · MCP · 2 Skills`), popularity footer (GitHub Stars & aggregate Release downloads synced in `catalog.v1.json`), version + publisher handle, and trailing state/action (`Install` / `Installed` / `Update`).
  - **Theme plugin card**: includes a crisp miniature Light/Dark dual palette swatch bar (background, card surface, primary accent, plus wallpaper indicator when bundled) and two compact actions: quiet `Try theme` + `Install`.
- **Loading, empty & outage states**:
  - Loading: 6 `catalog_card_skeleton` tiles.
  - Empty search vs catalog outage: distinguished clearly — outage shows a `callout_banner` naming whether mirror fallback failed and offering `Retry`, while preserving cached entries when revalidation fails.
- **In-flow pagination**: `pagination_bar` below the grid with optional `Load more` cursor button.

### 2.4 Sub-View 2: `Installed` (Lifecycle, Updates & Hygiene)

Designed to stay scannable even when a user has dozens of plugins installed:
- **Top action bar**:
  - `Check updates` button; when updates are available, swaps/adds primary `Review & update (N)` CTA opening the batch update review dialog.
  - Inline filter input + source filter (`All`, `Marketplace`, `Built-in`, `Local dev`, `Created with AI`).
- **Conditional 30-Day Idle Cleanup Banner**:
  - Shown only when one or more non-essential plugins have zero recorded invocations over the past 30 days and have not been marked `Keep` (`idle_keep_forever == false`).
  - Quiet `callout_banner` listing count (`3 plugins haven't been used in 30 days`) with actions `Review unused` (opens per-plugin checklist modal with `Disable selected`, `Uninstall selected`, and `Keep` so kept plugins are never flagged again).
- **Safe Mode Recovery Banner** (shown at the top of the Plugins stage whenever `--safe-mode` or automatic crash-loop recovery is active):
  - Warning-toned `callout_banner` explaining whether Safe Mode was triggered automatically after consecutive startup crashes or launched manually via `--safe-mode`, reminding the user that third-party plugins, themes, and slots are paused while Config Center remains available for recovery.
  - Inline `Exit Safe Mode & reload` CTA clears `boot-sentinel.json`, exits Safe Mode in-session, and reloads enabled plugins/themes without requiring an app restart.
- **Security Advisory Alert Banner** (when any installed plugin is in `DisabledByAdvisory`):
  - Danger-toned `callout_banner` naming the affected plugin, version, advisory ID, and plain-text reason, with `View advisory` (phishing-guarded external link) and `Uninstall plugin`.
- **Two-tier list grouping**:
  1. **Active / Attention-required plugins** at the top (Enabled, PendingApproval, Error, DisabledByAdvisory, Incompatible). Incompatible plugins remain non-destructive (settings, permissions, and Keychain secrets preserved) with an explicit `Incompatible` badge and required Vibex/`nsh` version diagnostic.
  2. **Collapsible `Turned off (N)` section** at the bottom: collapsed by default (expanded state persisted locally per client), omitted when zero plugins are off or when every filtered result is off. Toggling a plugin moves it smoothly between groups without shifting scroll anchor above the divider.
- **Per-row controls**:
  - Icon, name, version badge, provenance pill (`Official` / `Local dev` / `Created with AI` — AI-authored plugins include a quiet `Open authoring session` jump link), and quick status badge (`Update to v1.5.0`, `Needs approval`, `Needs config`, `Hot-reload active`).
  - For plugins with MCP tools: compact toggle/pill showing `Tools for Agents` vs `Tools hidden from Agents` (`set_plugin_tools_exposed`).
  - Trailing `Configure` / `Details` button + master `toggle_switch`.

### 2.5 Sub-View 3: `Published` (Creator Console — Zero-Server GitHub Publishing)

Dedicated management surface for plugins and themes published by the user (browsing, installing, and local AI creation never require sign-in; publisher sign-in is only needed here):
- **Header**:
  - When signed out: calm empty-state CTA `Connect GitHub to publish` (launches 1-step GitHub OAuth Device Flow dialog) + note explaining that public plugins publish to the user's own GitHub repository and index into `vibex-ai/vibex-plugins`, while `Only me` plugins sync via the user's own GitHub Private Repository at zero cost.
  - When signed in: GitHub handle (`@handle`), `Sign out`, and `+ Publish plugin` primary CTA.
- **GitHub OAuth Device Flow Dialog** (`start_publisher_device_auth` / `poll_publisher_device_auth`):
  - Displays the 8-character one-time code in large monospace typography (`XXXX-XXXX`), a primary `Copy code & open GitHub` button, live polling progress indicator, expiry countdown, and security reassurance (`Token stays in your OS keychain; Agents and plugins never read it`).
- **Published list rows**: plugin title, kind badge (`Plugin` / `Theme`), visibility pill (`Public` — public GitHub repo + `vibex-plugin` topic / `Only me` — user's GitHub Private Repo / `Unlisted`), latest release version, GitHub Stars & Release download count, indexing status (`Indexed` / `Awaiting 30-min sync` / `PR open`), and quick actions: `Publish new version`, `Open repository`, `Change visibility`, `Unlist`, `Withdraw version`.
- **Local draft recovery strip**: lists unfinished publish drafts persisted in `plugin_published_drafts` so closing a confirmation dialog never loses release notes or metadata.

---

## 3. Sticky-Breadcrumb 5-Tab Detail Workbench

Clicking any Discover, Installed, or Published plugin card transitions smoothly into a focused detail workbench (`DETAIL_STAGE_MAX_WIDTH`, sticky `workbench_breadcrumb_bar`: `Plugins / <Plugin Name>`).

### 3.1 Identity Header (`detail_identity_plate`)

- **Leading**: 48 px icon tile, plugin display name, clickable publisher handle (filters Discover to that publisher's catalog), trust tier badge, installed vs latest SemVer, and compatibility pill (e.g., `Requires Vibex >= 0.3.0` when incompatible).
- **Trailing**:
  - Primary CTA determined by state: `Install plugin` (not installed), `Review & update to vX.Y.Z` (update pending), `Apply theme` / `Open panel` (installed & active), or `Approve permissions` (`PendingApproval`);
  - Secondary overflow menu (`...` icon button): `Disable` / `Enable`, `Pin current version`, `Reveal local folder` (local/dev), `Reload now` (dev), `Uninstall plugin` (destructive confirmation), `Report listing` (marketplace).

### 3.2 Five Dynamic Detail Tabs

Only tabs relevant to the plugin's state and contributions are displayed:

1. **Overview (`概览`)**:
   - **Theme preview banner** (Theme plugins only): interactive Light/Dark miniature Vibex workbench preview card (`appearance_theme.rs` style) with `Try theme` toggle and contrast check summary (`All semantic pairs >= 4.5:1`).
   - **Included assets strip**: concise structured tiles listing exact counts & names (`2 UI Views`, `1 Custom Editor`, `1 Theme Family`, `1 MCP Server`, `3 Skills`, `2 Commands`).
   - **README body**: rendered via `markdown_view`.
   - **Metadata sidebar/section**: license, version, size, SHA-256 digest snippet, Ed25519 catalog signature status, GitHub Stars & Release download counts, homepage, source repository & Issues feedback links (clicking any external URL opens the **External Link Confirmation Dialog** naming the parsed host / punycode and full URL before launching the OS browser).
2. **Settings (`配置`)** *(shown when installed and plugin declares `settingsSchema`, MCP servers, or auto-update controls)*:
   - **Auto-generated schema form** using `vibex-nsh-ui` controls (`text_field`, `multiline_field`, `toggle_switch`, `select_dropdown`, `number_stepper`, `slider_control`) with inline validation errors and reset-to-default control.
   - **Secret fields** (`format: "secret"`): rendered with `secret_field`; displays `Configured in OS Keychain` hint without ever echoing stored plaintext back into forms (matching [auth-and-management-state.md](auth-and-management-state.md)).
   - **OAuth connection row** (when declared): adapts copy and action flow to `grantFlow` & `redirectMode` — `authorization_code` (ephemeral loopback, fixed loopback `redirectPorts`, or `vibex://oauth/callback/<slug>` custom scheme), `client_credentials` (direct host-side token exchange), and RFC 8628 `device_code` (reusing the one-time code verification dialog with live polling). Always states that tokens stay in the host Keychain and never enter JS or Agents.
   - **Scheduled triggers card** (when `contributes.schedules` is non-empty): lists each polling schedule, interval (`>= 60s`), and target tool with an inline `toggle_switch` persisting `__schedule_enabled.<schedule_id>`.
   - **Inbound webhooks card** (when `contributes.webhooks` is non-empty): lists each webhook's route (`POST /webhooks/plugins/<slug>/<hook_id>`), auth scheme (`HMAC-SHA256` / `Bearer` / `Header`), required secret key, and `Secret ready` / `Secret required` status pill.
   - **Agent enablement matrix** (when plugin contributes MCP servers or Skills): reuses `agent_enablement_matrix_card` alongside the `Expose tools to Agents` switch.
   - **Update policy row**: 3-way selector (`Default` | `Auto-update` | `Manual only`), disabled with explanation when the plugin is pinned or loaded from a local folder.
3. **Permissions (`权限`)**:
   - Displays dedicated warning `callout_banner` disclosures whenever a plugin declares local `stdio` MCP subprocesses (explaining env scrubbing & OS Seatbelt/`bwrap` sandboxing) or `capabilities.network.privateHosts` (explaining private/LAN access and unconditional cloud metadata blocking).
   - Lists every declared capability in plain localized sentences grouped into three risk tiers: **Read** (`只读`), **Modify** (`可修改`), and **Operate** (`可操作`), plus exact allowed network host/path rules and external commands.
   - Installed plugins display per-capability grant status and allow revoking optional capabilities (clearly stating which feature degrades when revoked).
   - **Upgrade Permission Delta Modal**: whenever an upgrade or local dev reload adds permissions, MCP servers, tools, or settings keys, clicking `Review & update` opens a focused diff dialog highlighting **Added (`新增`)** and **Removed (`移除`)** items side by side; clicking `Approve & update` commits the transaction.
4. **Versions (`版本`)** *(marketplace & multi-version plugins)*:
   - Chronological list of releases showing SemVer, release date, changelog summary, compatibility badge (`Compatible` / `Requires Vibex X.Y.Z`), and status badges (`Current`, `Latest`, `Pinned`, `Withdrawn`, `Blocked by advisory`).
   - Row actions: `Switch to version` (installs historical version and pins it), `Pin current version` / `Resume following updates`.
5. **Diagnostics (`诊断`)** *(installed plugins only)*:
   - Live metrics strip: plugin lifecycle state, active mounted slots, QuickJS heap bytes vs `64 MiB` ceiling, last call duration vs `250 ms` budget, MCP subprocess status.
   - Bounded scrollable log stream (`console.log/warn/error` + `HostChannel` RPC request/response/denial trace, redacted) with `Copy diagnostics` and `Clear` buttons.

---

## 4. Desktop UI Extension Slots & `nsh(js)` Host Mounting

All `nsh(js)` plugin UIs mount through `PluginHost` (`apps/desktop/src/plugin_host.rs`), reusing `apps/desktop/src/nsh_host.rs` (`NshHostEnv` theme/scale/locale/reduced-motion synchronization):

| Slot (`PluginSlotKind`) | Desktop Host Integration | Lifecycle & Layout Rules |
| --- | --- | --- |
| `RightRail` | Dynamic entries appended after built-in `RightRailActivity` items in `apps/desktop/src/app/timeline_model.rs` (order persisted by stable `plugin:<id>:<view>` key) | Paints `right-rail-surface`; hidden panel pauses visibility-bound JS timers without destroying state |
| `WorkbenchTab` | Openable tab inside `CodeWorkbench` (`apps/desktop/src/code_workbench.rs`) | Supports tab close, dirty-close prompt, and split pane coexistence |
| `CustomEditor` | Associated with matching `filePatterns` in `CodeWorkbench`; users can toggle between default code editor and plugin custom editor | Receives scoped read/write handle for the opened file only |
| `BotStage` / `BotInspector` | Mounts as a dedicated slot inside `BotStageManager` (`apps/desktop/src/bot_stage.rs`) or collapsible card in Bot Inspector (`crates/vibex-bot-ui`) | Never opens Project `CodeWorkbench` while in Bot mode |
| `SettingsPage` | Registered sub-page inside Settings (`crates/vibex-settings-ui`) or Detail Workbench `Settings` tab | Follows Settings form density and keyboard navigation |
| `StatusBar` | Compact read-only/clickable badge (max 1 item per plugin, clamped label length) | Cannot inject arbitrary unconstrained DOM/height into chrome |
| `FloatingWindow` | Standalone bounded GPUI window hosting one `AppView` (`windows.maxCount` enforced, default max 2) | Respects OS window bounds, Escape/close cleanup, and VM disposal on close |

### 4.1 Isolation, Error Boundary & Reverse Embedding

- **Per-slot error boundary**: If a plugin throws during render, exceeds QuickJS `Limits`, or fails to load, the mounted slot replaces **only that slot** with a calm recovery card (`This plugin stopped working`, concise redacted error text, `Reload plugin`, `Open diagnostics`, `Disable plugin`). Other slots and the main workbench stay completely unaffected.
- **Hidden equals low cost**: Switching away from a plugin tab or collapsing the right rail sends `visibility: "hidden"` over `HostChannel` and pauses frame callbacks / shader animation ticks; closing or disabling disposes the `AppView` (`view.stop()`) and reclaims GPU textures.
- **Reverse native embedding**: Plugins may embed host-provided `NativeComponent` primitives (such as Vibex's shared Markdown/code viewer or sandboxed preview) without breaking focus or theme cohesion.
- **Settings → Connections → IM Channels (`crates/vibex-settings-ui`)**: The `Add channel` creation form offers a `Telegram` | `Plugin connector` mode switcher listing all enabled plugins declaring `contributes.imChannels`, allowing users to mount, enable, probe, pair (`/pair <code>`), bind sessions, and delete plugin-backed Slack/Discord/WeCom/DingTalk channels directly alongside built-in IM adapters.

---

## 5. Theme Plugin Authoring, Live Try-On & Hot-Reload UX

### 5.1 Zero-Restart Appearance Integration (`appearance_theme.rs` & `settings_nsh_host.rs`)

- Installing, enabling, editing, or uninstalling a Theme Plugin emits `BackendEvent::ThemeCatalogChanged { generation }`.
- Appearance Settings (`Settings → Appearance`) immediately updates its Light/Dark paired family grid and standalone theme cards without restarting Vibex, tagging plugin-sourced cards with a subtle plugin badge and link back to Config Center `Plugins`.
- Uninstalling an active theme plugin smoothly transitions the window back to the appearance's default palette (`vibex-light` / `vibex-dark`) with a quiet toast (`Theme plugin removed; restored Vibex Dark`).

### 5.2 Live Try-On Strip (Before Installing)

Clicking `Try theme` on any Discover card or Theme Detail page activates a transient `ThemePreviewSession`:
- Immediately paints the entire Vibex desktop (GPUI chrome, Code Workbench syntax, and all mounted NSH views) in the candidate theme.
- Docks a compact floating pill at the bottom of Config Center: `Previewing "Ink Mountain" · Dark` with `Install & apply` (primary) and `Revert` (secondary, also triggered by `Esc` or leaving Config Center).

### 5.3 Wallpaper Contrast Helper & Interactive Theme Studio

- When a Tier 2 Theme Plugin bundles a wallpaper whose backdrop drops foreground contrast below 4.5:1 on any text surface, Appearance Settings displays a quiet inline warning with a one-click `Darken overlay` adjustment (`Increase overlay scrim opacity to restore readable text contrast`).
- Tier 3 Theme Plugins may open a live Settings/Studio panel (`nsh(js)`) for adjusting palette tokens, previewing changes in real time, or importing third-party JSON color palettes into `vibex-theme-file.v1`.
- Tier 4 Shader backdrops expose an explicit `Ambient backdrop` toggle in Appearance Settings and automatically freeze/hide whenever OS or Vibex `reduced_motion` is enabled.

---

## 6. AI-Assisted Plugin Creation, Local Dev & Publishing Confirmation UX

### 6.1 `Create with AI` Flow

Clicking `Create with AI` opens a compact starter dialog with four cards:
1. **Native Panel Plugin** (`nsh(js)` panel + optional Host APIs)
2. **Theme Plugin** (Light/Dark palette + syntax + optional wallpaper)
3. **Connector Plugin** (External API proxy + `${secret:...}` / OAuth + Webhooks + Scheduled sync + Agent tools)
4. **AI Workflow Bundle** (MCP Server + Skills + Prompts + Commands)

Confirming launches a dedicated Agent session pre-seeded with the built-in `vibex-plugin-dev` Skill, starter scaffold, and generated `@vibex/api` `.d.ts` definitions:
- The session attaches the new folder in `LocalDev` mode (`Created with AI` badge in `Installed`).
- As the Agent edits TSX or `themes/*.json`, Vibex watches the directory and hot-reloads the mounted preview slot in milliseconds without restarting the app.
- If an edit changes declared permissions or adds an executable MCP command, the preview slot pauses behind an inline `Permissions changed — review & approve` banner until the user approves the delta.

### 6.2 Native Publish Confirmation Card (Host-Held Credentials)

Triggered either from `Published → + Publish plugin` / `Installed → Publish` or when an Agent invokes `plugin_publish`:
- Runs `plugin_check` first; if any hard check fails (schema error, file ceiling exceeded, contrast failure, symlink, compilation error), displays actionable line-level findings and blocks submission.
- When checks pass, presents a focused native **Publish Confirmation Card** showing:
  1. Plugin icon, name, target repository (`@handle/vibex-plugin-<slug>`), SemVer version, and visibility selector:
     - `Public` (`公开`): publishes to a public GitHub repository tagged `vibex-plugin` with an immutable `.vbxpkg` Release Asset and indexes into `vibex-ai/vibex-plugins`;
     - `Only me` (`仅自己可见`): publishes to the user's own GitHub Private Repository (`vibex-plugin-private`) for free cross-device sync across signed-in Vibex instances;
  2. Editable concise release notes (`<= 4,000` chars) and optional checkbox `Submit fast-track PR to vibex-ai/vibex-plugins` (for immediate indexing instead of waiting for the 30-minute crawl);
  3. **What installs add** summary (`Views`, `Themes`, `MCP servers`, `Skills`, `Declared permissions`);
  4. File inventory & bounded line diff against the previously published version;
  5. Explicit primary commit button (`Publish v1.0.0 to GitHub` / `Upload private v1.0.0`) and `Cancel` (saves local draft).
- If the user has not yet connected GitHub, clicking Publish prompts the inline 1-step **GitHub OAuth Device Flow** dialog first, then returns directly to the confirmation card. All upload/release API calls execute inside `DesktopRuntime` using the OS-keychain token; Agents never observe credentials.

---

## 7. Cross-Surface Parity & Acceptance Gates

| Capability | Desktop (`apps/desktop`) | Mobile (`apps/mobile`) | TUI (`apps/tui`) |
| --- | --- | --- | --- |
| Discover & Search Marketplace | Full (1–3 col grid + Detail Workbench) | Compact list + Detail Sheet | Search & list commands |
| Install / Update / Permission Diff / Pin / Uninstall | Full | Full (via Remote v2) | Full (via `BackendFacade`) |
| Configure Settings & `SecretRef` | Full | Full (masked secrets) | Non-secret settings + status |
| Theme Plugins (Tier 1–2) | Full + live try-on + wallpaper | Synced semantic colors (`nsh` theme) | Mapped 24-bit palette |
| `nsh(js)` Interactive UI Plugins | Full (all 8 slots) | Compact slots (`supportsCompactMobile: true`) | Out of scope |
| `Create with AI` & Local Dev Hot Reload | Full | Session chat only (no local folder watch) | Session chat only |
| Publish & Manage `Published` Tab | Full | View status / unlist / withdraw | CLI / status only |

### Verification Gates

1. **Config Center UI**: `cargo test -p vibex-management-ui --locked` covers `Discover`, `Installed` (Turned-off collapse + 30-day idle banner), `Published`, 5-Tab Detail Workbench, and Permission Delta Diff modal states.
2. **Theme Hot-Reload**: Desktop integration test installs a Tier 1–2 Theme Plugin at runtime, asserts zero-restart GPUI + NSH palette update and `catalog_generation` increment, verifies temporary `Try theme` revert, and confirms graceful fallback on uninstall.
3. **Sandbox & Surface Hygiene**: Automated `PluginHost` tests verify QuickJS OOM/timeout containment renders the slot error boundary without freezing GPUI frames, external links show the host-confirmation dialog, and `nsh-platform-gpui/webview` stays absent from `Cargo.lock`.
4. **Cross-surface checks**: `pnpm check:rust`, `pnpm check:mobile-native`, `pnpm check:licenses`.
