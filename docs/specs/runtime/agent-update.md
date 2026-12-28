# Managed Agent Update Checks, Notifications, and Auto-Update

## 1. Scope and Product Boundaries

This specification defines desktop-only update checking, aggregated notifications,
and idle-safe automatic updates for **Vibex-managed Agent installations**.

- **Desktop-only surface**: Implemented for `apps/desktop` backed by local
  `DesktopRuntime` (`crates/desktop-runtime`). Native mobile (`apps/mobile`) and
  TUI (`apps/tui`) do not render Agent update prompts or expose these settings.
- **Managed-only scope**: Only Agents with a usable Vibex-managed installation
  record (`AgentManagedInstallationRepository::list`) are checked and updated.
  User-installed external binaries on `PATH` are never overwritten or probed by
  the background monitor.
- **Honest defaults**: New installations default to automatic checks enabled
  (`Daily`), title-bar update prompts enabled, OS background notifications
  disabled, and automatic updates set to `Off` (notify-only).

## 2. Core Data Contracts (`crates/core/src/agent_update.rs`)

### 2.1 Settings (`AgentUpdateSettings`)

Persisted inside `DesktopBehaviorUiState` (`crates/desktop-model/src/ui_state.rs`)
beside `auto_update` and `show_update_prompts`:

| Field | Type | Default | Semantics |
| --- | --- | --- | --- |
| `auto_check_enabled` | `bool` | `true` | Enables startup-delayed and periodic background checks. Manual checks remain available when `false`. |
| `check_interval` | `AgentUpdateCheckInterval` | `Daily` | `Every6Hours` (`6h`), `Every12Hours` (`12h`), `Daily` (`24h`), `Weekly` (`7d`). |
| `show_update_prompts` | `bool` | `true` | Controls title-bar update trigger/panel and sidebar badge visibility for managed Agent updates. |
| `notify_os_enabled` | `bool` | `false` | Enables aggregated native OS notifications when the desktop window is unfocused and newly discovered versions exist (gated by global `notifications_enabled`). |
| `auto_update_mode` | `AgentAutoUpdateMode` | `Off` | `Off` (notify-only), `VerifiedOnly` (upgrade only when target `<= Vibex verified pin`), `Latest` (upgrade to upstream latest; one-click rollback to verified pin remains available). |
| `agent_overrides` | `BTreeMap<String, AgentPerAgentUpdatePolicy>` | `{}` | Per-Agent `mode_override`, `pinned` (suppresses checks and prompts), and `ignored_version` (skips notifications and auto-update until a strictly newer release appears). |

### 2.2 Snapshot & Item Lifecycle (`AgentUpdateSummarySnapshot`)

Published over a `tokio::sync::watch` channel by `AgentUpdateMonitor`:

- `seq: u64`: Monotonically increasing snapshot sequence number.
- `checking: bool`: `true` while a batch check is running.
- `last_checked_at_ms: Option<i64>`: Epoch milliseconds of the last completed batch check.
- `items: Vec<AgentUpdateItem>`: Sorted list of managed Agents with actionable or recent update state:
  - `agent_id: AgentId`, `label: String`
  - `installed_version: String`, `available_version: String`, `verified_version: Option<String>`
  - `is_verified_target: bool`: `true` when `available_version` matches or does not exceed the Vibex verified pin (so `VerifiedOnly` may apply it).
  - `requires_node_24: bool`: `true` when installing the target requires the Node 24+ runtime floor (e.g. `zcode`, `kimi`, `openclaw`).
  - `lifecycle: AgentUpdateItemLifecycle`:
    - `UpdateAvailable`
    - `PendingIdle { active_sessions: u32 }`
    - `Updating`
    - `Updated { previous_version: String }`
    - `Failed { code: String, message: String }`

## 3. Runtime Monitor (`crates/desktop-runtime/src/agent_update.rs`)

`AgentUpdateMonitor` is owned by `DesktopRuntime` (`runtime.agent_updates()`):

1. **Scheduling & Deduplication**
   - Startup check waits **45 seconds** so it never contends with `AppUpdateService` (30s) or initial workspace recovery.
   - Periodic loop sleeps until `last_checked + check_interval`, waking immediately on `Notify` (settings change or manual check).
   - Batch checks share one forced ACP Registry cache refresh (`AgentInstallService::refresh_registry_cache`) and bound per-Agent network checks with `Semaphore(3)` plus per-Agent `20s` timeout.
   - Failed batch checks back off `15m -> 30m -> 60m` before the next automatic retry.
2. **Version Target & Policy Resolution**
   - `acp_agent_verified_version` resolves verified compatibility pins for both first-party built-in managed adapters (`claude`, `codex`, `zcode`) and catalog-managed Agents so `VerifiedOnly` auto-updates and verified-pin rollbacks work consistently across all pinned Agents.
   - For each managed Agent whose policy is not `pinned`:
     - Effective target is `ManagedInstallTarget::Verified` when effective mode is `VerifiedOnly`, and `ManagedInstallTarget::Latest` otherwise.
     - If `ignored_version` equals `available_version`, the item is suppressed until a newer version is published.
3. **Active-Session Guard (Idle-Safe Auto-Update)**
   - Before auto-updating an Agent, `AgentUpdateMonitor` counts active sessions for that `agent_id` (sessions in `Initializing | Running | NeedsInput`, or terminal-mode sessions whose PTY process is still running).
   - If `active_sessions > 0`: the item transitions to `PendingIdle { active_sessions }`; the background loop re-checks every 10 seconds and applies the update once `active_sessions == 0` (with a 5-second settle window). Active sessions are never killed.
   - If `active_sessions == 0`: `AgentInstallService::install_with_target` installs into a fresh versioned directory `<agents>/<id>/<version>/` and atomically swaps the active pointer. Any failure leaves the existing installation intact and records `Failed`.
4. **Notification Anti-Fatigue State**
   - `AgentUpdateMonitor` persists `last_notified_versions: BTreeMap<String, String>` under `<vibex_home>/agent-update-state.json` (0600 on Unix).
   - A batch check emits an OS notification trigger only for items whose `(agent_id, available_version)` has not already been notified, aggregated into a **single** OS notification per check cycle.

## 4. Desktop Presentation & Interaction (`apps/desktop`, `crates/vibex-settings-ui`)

1. **Unified Title-Bar Update Entry (`apps/desktop/src/app/session_archive_and_theme.rs`, `types_and_constants.rs` & `agent_updates.rs`)**
   - Reuses the existing title-bar green `ArrowDown` trigger (`open-update`) and deferred floating panel (`UPDATE_PANEL_PRIORITY`, always below modal dialogs; never auto-opens on background checks; `Escape` or clicking outside dismisses).
   - Hidden when neither Vibex nor any managed Agent has an actionable update (or when both prompt switches are disabled). Completed `Updated` items remain visible while the panel stays open so rollback is immediately reachable, and are automatically cleared when the panel is dismissed.
   - Hydrates pending local SQLite `UpdateAvailable` records and `managed_installed_count` on desktop startup without issuing network calls, and automatically refreshes the workbench Agent overview and Management → Agents view after updates complete.
   - When driving a remote runtime that advertises `agent_updates`, Settings → General / About and the managed-Agent update flow hydrate and execute `check_agent_updates`, `apply_agent_update`, `apply_all_agent_updates`, `skip_agent_update`, `cancel_agent_update`, `rollback_agent_update`, and `set_agent_update_settings` against the remote authority via `ManagementBackend` over Remote v2; when connected to an older remote runtime without `agent_updates`, controls stay disabled without falling back to local managed Agents.
   - Shows a compact numeric count beside the arrow when managed Agent updates are pending.
   - Inside the floating panel:
     - Header includes a quick `Check updates` refresh button beside the close control so users can trigger a manual re-check (for both eligible Vibex releases and local managed Agents) without opening Settings.
     - Renders the existing **Software update** section when Vibex itself has a release.
     - Renders the **Managed Agent updates** section when managed Agent items exist: header + `Update all` button (when `>= 2` items are `UpdateAvailable`), scrollable item rows with brand icon, name, `Verified` / `Latest` / `Waiting for idle` / `Failed` badge, `old -> new` monospace version delta, and explicit state-driven action buttons (`Update` + `Skip`, progress bar, `Cancel`, `Retry`, or `Rollback`).
     - Footer actions: `Manage Agents` (opens Management → Agents), `Update settings` (opens Settings → About / Updates), plus `Release notes` when an app release is present.
2. **In-App Toasts (`hint_layer::push`)**
   - Never fired on silent background update discovery.
   - Fired only for manual check results, completed automatic updates (aggregated per batch), and update failures.
3. **Optional OS Notifications (`cx.show_system_notification`)**
   - Disabled by default (`notify_os_enabled = false`); fires at most one aggregated notification per cycle only when the window is unfocused and `notifications_enabled && notify_os_enabled`.
4. **Settings Surface (`crates/vibex-settings-ui/src/sections_system.rs`)**
   - Adds an **Agent updates** card immediately beneath **Software update** with:
     - `Automatic update checks` toggle
     - `Check frequency` selector (`Every 6 hours` / `Every 12 hours` / `Daily` / `Weekly`)
     - `Update prompts` toggle
     - `System notifications` toggle
     - `Automatic updates` segmented control (`Notify only` / `Verified releases` / `Latest releases`)
     - Status summary row (`Last checked … · Vibex-managed Agents only`) with `Check now` action.
5. **Per-Agent Overrides in Management → Agents (`crates/vibex-management-ui/src/agents/install.rs`)**
   - For installed Vibex-managed Agents, the top Agent identity card renders a compact **Update policy** block with:
     - Per-Agent mode override segmented control (`Follow global` / `Notify only` / `Verified` / `Latest`, disabled while pinned),
     - `Pin current version` toggle (pauses background checks, prompts, and auto-updates and surfaces a `Pinned` status badge in the card header),
     - Conditional `Skipped version` strip showing the muted version pill and a `Restore` action that clears `ignored_version` and immediately reconciles the Agent back into the title-bar update panel when an update is still available.
6. **Contextual Model Picker Update Row (`apps/desktop/src/app/new_session_render.rs` & `agent_updates.rs`)**
   - When the local desktop authority has an actionable managed adapter update (`UpdateAvailable`, `PendingIdle`, `Updating`, or `Failed`) for the Agent selected in the composer or new-session model picker (outside the cross-Agent Favorites view), the model picker footer shows a compact inline update row (`Newer models may be available`, version delta, and a one-click `Update` / `Retry` / `Cancel` button) directly above `Configure Agent`. Completing the update automatically refreshes the Agent's model catalog in place.
