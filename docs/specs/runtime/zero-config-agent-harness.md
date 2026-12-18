# Zero-Config Agent Harness

This specification defines how Vibex discovers, resolves, authenticates, monitors,
bounds, and reclaims local AI coding Agents with zero mandatory upfront setup.
Users who already run local Agent CLIs in their terminal can open Vibex and
start working immediately while retaining full control over their local
installations, credentials, and package managers.

Related specifications:
- Architecture baseline: [baseline.md](../../architecture/baseline.md)
- ACP runtime architecture: [acp-runtime.md](../../architecture/acp-runtime.md)
- ACP Agent registry & process lifecycle: [acp-agent-registry.md](./acp-agent-registry.md)
- ACP authentication & terminal tools: [acp-auth-and-terminal.md](./acp-auth-and-terminal.md)
- ACP runtime options & per-Agent compatibility: [acp-options-and-quirks.md](./acp-options-and-quirks.md)
- Agent session protocol: [agent-session-protocol.md](./agent-session-protocol.md)
- Utility / Helper AI: [helper-ai.md](./helper-ai.md)

---

## 1. Core Architectural Invariants

1. **User-installed CLI first (`PreferUser`).** Built-in Agents default to
   `AgentProgramPreference::PreferUser`. When a compatible user-installed CLI is
   available on the host, Vibex reuses it (and its native account/settings)
   rather than forcing a duplicate managed download. Managed copies remain the
   automatic fallback when no usable user CLI exists, or when the user selects
   `PreferManaged`.
2. **Never mutate user package managers or native CLI configs silently.** Vibex
   never runs `brew upgrade`, `npm install -g`, `uv tool upgrade`, or similar
   commands behind the user's back, and never overwrites native CLI configuration
   files during discovery. For user-managed CLIs, Vibex surfaces a copyable
   upgrade hint (`CliInstallMethod::upgrade_command`) instead of self-updating.
3. **Sole runtime authority.** `DesktopRuntime` (`crates/desktop-runtime`) is
   the single owner of host-environment snapshots, readiness reconciliation,
   subscription quota polling, and proactive limit notices. Desktop, TUI, and
   Native Mobile project shared DTOs from `crates/vibex-ui::readiness` and never
   probe host CLIs independently.
4. **Zero blocking subprocesses on the startup critical path.** First-paint
   readiness uses Tier-0 filesystem and environment inspection only. Subprocess
   probes and network quota fetches run asynchronously in bounded background
   tasks or on demand.
5. **Inherit host ergonomics, never host over-privileging.** Interactive sessions
   started directly by a user may opt into the host CLI's full-access posture,
   whereas unattended or cross-boundary callers (Cross-Project Delegation, Bot,
   IM Channel, Scheduler, Automation Graph) are hard-capped below `FullAccess`
   both at session creation and after ACP `session/new` negotiation.

---

## 2. Program Resolution, Launch Classes & Compatibility Policy

Owner: `crates/core/src/agent_config.rs`, `crates/config-switch/src/program_resolution.rs`,
`crates/desktop-runtime/src/shell_env.rs`.

### 2.1 Launch Classes

Built-in Agents are classified by `AgentLaunchClass` (`builtin_agent_launch_class`):

| Class | Meaning | Resolution Order under `PreferUser` |
| --- | --- | --- |
| `NativeAcp` | CLI natively speaks ACP (`gemini`, `opencode`, `kimi`, `copilot`, `cursor`, `hermes`, `pi`, etc.) | User CLI on host `PATH` → Vibex `ManagedCopy` → `Unavailable` |
| `AdapterBridgedCli` | CLI requires an ACP bridge adapter (`claude`, `codex`) | User CLI + Vibex-managed ACP adapter (`UserCliWithManagedAdapter`) → User CLI + user adapter → User adapter → `ManagedCopy` → `Unavailable` |
| `CompanionAcpServer` | Standalone ACP companion server distinct from an interactive CLI | User companion ACP server → `ManagedCopy` → `Unavailable` |

Key platform resolution rules:
- **Login-shell `PATH` capture (`shell_env.rs`).** GUI desktop launches often
  inherit a minimal system `PATH`. `DesktopRuntime` captures the user's login
  shell search paths once and registers them via
  `set_host_shell_search_paths(...)` alongside standard toolchain locations
  (Homebrew, nvm/fnm/Volta/pnpm, Cargo, uv, Scoop, Winget, vendor scripts).
- **macOS GUI bundle exclusion.** `is_macos_gui_app_binary` rejects binaries
  whose path or symlink target lies inside `.app/Contents/MacOS/` so GUI bundles
  are never mistaken for CLI executables.
- **Direct native binary unwrap for npm Codex.** When `codex` resolves to an npm
  `bin/codex.js` wrapper, `resolve_codex_native_binary` resolves the sibling
  platform-native binary under `vendor/<target-triple>/codex/` to eliminate an
  extra Node.js hop.
- **Install method classification & upgrade hints.** `classify_cli_install_method`
  derives `CliInstallMethod` (`Homebrew`, `NpmGlobal`, `PnpmGlobal`, `UvTool`,
  `Cargo`, `Scoop`, `Winget`, `VendorScript`, `SystemPath`, `VibexManaged`,
  `Unknown`). `CliInstallMethod::upgrade_command(agent_id)` produces an
  advisory terminal command for user-managed installs and `None` for managed or
  unknown origins.

### 2.2 User CLI Version Compatibility Gate

```text
UserCliCompatibilityPolicy {
  min_user_version: Option<&'static str>,
  broken_user_versions: &'static [&'static str],
}
check_user_cli_version_compatibility(agent_id, detected_version) -> Result<(), String>
apply_user_cli_compatibility_policy(definition, resolved, detected_version, managed_record)
  -> ResolvedAgentProgram
```

- When a probed user CLI version falls below `min_user_version` or matches
  `broken_user_versions`:
  - If a usable Vibex-managed copy exists, resolution transparently falls back
    to `ResolvedAgentProgramOrigin::ManagedCopy`.
  - Otherwise resolution returns `ResolvedAgentProgramOrigin::Unavailable` with
    an actionable diagnostic including `CliInstallMethod::upgrade_command` when
    known.
- **Graceful ACP config degradation.** When an upgraded CLI introduces an
  adapter version without an exact entry in
  `config_option_aliases_for_runtime`, `AcpRuntimeClient` logs a diagnostic and
  falls back to generic ACP config-option pass-through. If a persisted `mode` or
  `reasoning_effort` value is no longer supported, clients present a localized
  `config-notice` formatted by
  `vibex_ui::readiness::format_runtime_config_degradation_notice`.

---

## 3. Tiered Zero-Config Discovery & Readiness Pipeline

Owners: `crates/desktop-runtime/src/first_start.rs`,
`crates/desktop-runtime/src/agent_local_account.rs`,
`crates/desktop-runtime/src/lightweight_models.rs`,
`crates/desktop-runtime/src/agent_auth_context.rs`.

| Tier | Trigger | Budget / I/O Rules | Outputs |
| --- | --- | --- | --- |
| **Tier 0** | Startup, wake self-check, config-file watcher | Zero subprocesses, zero network; pure local filesystem/env reads | Installed CLI presence & origin, local credential fingerprint & account/plan hints, lightweight local model lists |
| **Tier 1** | Post-boot background warmup | Bounded concurrency, no modal blocking | Provisional `AgentAuthContext` promotion, initial subscription quota snapshots for signed-in Agents |
| **Tier 2** | Explicit refresh or first session open | Full ACP `initialize` + `session/new` probe (tracked by anti-pollution ledger) | Complete model catalog, per-model modes, reasoning efforts, and runtime config options |

### 3.1 Zero-Subprocess Lightweight Model Discovery

`lightweight_models::discover_lightweight_models_with_env(agent_id, home_dir, host_env)` reads
configured models directly from local CLI config files without spawning an ACP
session:
- OpenCode: `${XDG_CONFIG_HOME:-~/.config}/opencode/opencode.json` & `~/.opencode/opencode.json`
  (`model`, `small_model`, `provider.*.models`)
- Hermes: `${HERMES_HOME:-~/.hermes}/{config.yaml, settings.json}`
- Pi: `${PI_CODING_AGENT_DIR:-~/.pi/agent}/settings.json`
- Cursor: `~/.cursor/cli-config.json`
- DeepSeek Harness: `${DSH_HOME:-~/.dsh}/{acp-standalone-model.json, settings.yaml}`
- Cline: `~/.cline/data/globalState.json` (`actModeApiModelId`, `planModeApiModelId`)
- CodeBuddy Code: `~/.codebuddy/settings.json`
- Gemini CLI: `~/.gemini/settings.json` (`model.name` or `model`)

When Tier-0 promotion creates a provisional `AgentAuthModelCatalogSnapshot` for
an authenticated Agent and no cached catalog exists yet, these discovered models
seed the snapshot immediately (`AgentAuthModelCatalogStatus::Available`) until a
full Tier-2 probe enriches per-model options.

### 3.2 First-Start Scan & Zero-Agent Onboarding

- `first_start.rs` discovers locally installed Agents, selects a sensible
  default runnable Agent when one is ready, and records completion so onboarding
  never blocks returning users.
- When zero Agents are installed, `vibex_ui::readiness::recommended_zero_agent_install_offers()`
  supplies starter install cards for the four primary CLIs (`claude`, `codex`,
  `gemini`, `opencode`) across Desktop, TUI, and Mobile.

---

## 4. Live Readiness Reconciliation & Native Config Hot-Watching

Owners: `crates/desktop-runtime/src/agent_self_check.rs`,
`crates/desktop-runtime/src/native_config_watch.rs`,
`crates/desktop-runtime/src/lib.rs`.

### 4.1 Native Config Watcher (`notify`)

`spawn_native_config_watcher` monitors the parent directories of native CLI
config and credential files non-recursively with a strict filename allowlist and
a **500 ms trailing debounce** (`NATIVE_CONFIG_DEBOUNCE`):

- `$HOME/.claude.json` (strictly filtered to `.claude.json` only)
- `${CLAUDE_CONFIG_DIR:-$HOME/.claude}/{settings.json, settings.local.json, .credentials.json}`
- `${CODEX_HOME:-$HOME/.codex}/{config.toml, auth.json}`
- `$HOME/.gemini/{settings.json, oauth_creds.json, google_accounts.json, antigravity_accounts.json}`
- `$HOME/.gemini/antigravity-acp/{acp_token.json, acp_business_token.json, settings.json}` & `$HOME/.gemini/antigravity/auth.json` & `${XDG_CONFIG_HOME:-$HOME/.config}/antigravity/credential-user-scope`
- `${XDG_CONFIG_HOME:-$HOME/.config}/opencode/opencode.json`, `$HOME/.opencode/opencode.json`, `${XDG_DATA_HOME:-$HOME/.local/share}/opencode/auth.json`
- `${HERMES_HOME:-$HOME/.hermes}/{config.yaml, settings.json, auth.json}`
- `${PI_CODING_AGENT_DIR:-$HOME/.pi/agent}/{settings.json, auth.json}`
- `$HOME/.cursor/{cli-config.json, auth.json}`
- `$HOME/.zcode/v2/{credentials.json, coding-plan-cache.json, config.json}`
- `${DSH_HOME:-$HOME/.dsh}/{.credentials.yaml, settings.yaml, acp-standalone-model.json}`
- `${KIMI_CODE_HOME:-${KIMI_HOME:-$HOME/.kimi}}/{credentials.json, config.toml, credentials/kimi-code.json}`
- `$HOME/.cline/data/{secrets.json, globalState.json}`
- `${GH_CONFIG_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/gh}/hosts.yml`
- `$HOME/.grok/{user-settings.json, config.json}`
- `$HOME/.devin/{auth.json, config.json}` & `${XDG_CONFIG_HOME:-$HOME/.config}/devin/{auth.json, config.json}`
- `$HOME/.codebuddy/{user-state.json, settings.json}`
- `$HOME/.qwen/oauth_creds.json`

When an external terminal completes `claude login`, `codex login`, or edits CLI
settings, the debounced event triggers `DesktopRuntime::reconcile_agent_readiness()`.
Watcher initialization failures degrade silently to periodic reconciliation and
never fail runtime startup.

### 4.2 Sleep/Wake Self-Check

- The background quota loop tracks wall-clock deltas between ticks. When
  `agent_self_check::is_wake_clock_jump(last_tick_ms, now_ms)` detects a system
  suspend/resume gap, `DesktopRuntime`:
  1. Clears transient quota backoffs (`agent_quota.reset_transient_backoffs()`).
  2. Runs zero-subprocess `reconcile_agent_readiness()` so newly authenticated
     or expired credentials propagate immediately.
  3. Re-checks cached quota Agents so reset windows refresh promptly on all
     connected surfaces.

---

## 5. Subscription Quota Push, Limit Notices & Billing Errors

Owners: `crates/core/src/agent_quota.rs`,
`crates/desktop-runtime/src/agent_quota.rs`,
`crates/desktop-runtime/src/agent_limit_notices.rs`,
`crates/vibex-ui/src/error_copy.rs`, `crates/vibex-ui/src/readiness.rs`.

- **Active-session-scoped polling.** The 5-minute background quota loop queries
  quotas only for Agents with active or recently active sessions (15-minute
  lookback) or after wake recovery; idle instances perform zero network work.
- **Proactive threshold notices (`AgentQuotaLimitNotice`).** Crossing 90% usage
  (`Warning90`), 100% exhaustion (`Exhausted`), or window reset (`Recovered`)
  emits deduplicated `AgentQuotaLimitNotice` events fanned out over
  `DesktopRuntime` events and Remote RPC to Desktop, TUI, and Mobile.
- **Billing / quota failure classification.** HTTP 402 and quota/rate-limit ACP
  failures map to dedicated user-facing diagnostics with clear actionable copy
  (and never get conflated with generic transport crashes).
- **Exit diagnostics (`crates/agent-acp/src/exit_diagnostics.rs`).** Unexpected
  adapter/CLI exits classify missing executables, broken shims, auth errors, and
  signal terminations into structured diagnostics before surfacing to timelines.

---

## 6. Cross-Harness Mode-Rank Permission Ceiling

Owners: `crates/core/src/mode_ceiling.rs`,
`crates/agent/src/manager/delegation_creation.rs`,
`crates/agent/src/scheduler.rs`, `crates/agent/src/automation.rs`,
`crates/desktop-runtime/src/im_channel.rs`, `crates/agent-acp/src/runtime.rs`.

### 6.1 Rank Ordering & Caller Ceilings

```text
AgentModeRank: ReadOnly (0) < Ask (1) < AutoEdit (2) < FullAccess (3)
```

`classify_mode_rank(mode_id)` normalizes vendor mode vocabularies (e.g. `plan` /
`read-only` → `ReadOnly`; `default` / `on-request` → `Ask`; `acceptEdits` /
`workspace-write` / `code` → `AutoEdit`; `bypassPermissions` /
`danger-full-access` / `yolo` / `dontAsk` / `full-access` → `FullAccess`).

| `AgentSessionCallerOrigin` | Maximum Allowed Rank |
| --- | --- |
| `InteractiveUser` | `FullAccess` |
| `SameProjectDelegation { parent_allows_full_access: true }` | `FullAccess` |
| `SameProjectDelegation { parent_allows_full_access: false }` | `AutoEdit` |
| `CrossProjectDelegation` | `AutoEdit` |
| `Bot` | `AutoEdit` |
| `ImChannel` | `AutoEdit` |
| `Scheduler` | `AutoEdit` |
| `AutomationGraph` | `AutoEdit` |

### 6.2 Two-Layer Enforcement

1. **Session creation layer.** Unattended and cross-project session creators
   apply `clamp_safety_for_caller` (clearing `bypass_all_permissions` and
   downgrading `PermissionMode::BypassAll` to `WorkspaceWrite` + `ask_on_risk`)
   and `clamp_runtime_selection_for_ceiling` (stripping requested `mode_id` when
   its rank exceeds the ceiling).
2. **ACP `session/new` negotiation layer.** Immediately after opening a new ACP
   attachment, `AcpRuntimeClient::apply_mode_ceiling_to_attachment` compares the
   session's persisted `AgentModeRank::from_safety(&session.safety)` against the
   CLI's negotiated `current_mode`. If the host CLI profile defaulted to an
   unrestricted mode exceeding the ceiling, `clamp_negotiated_mode_for_ceiling`
   selects the safest compatible advertised mode and downgrades the live session
   via `session/set_mode` / config mutation before any prompt runs.

---

## 7. Anti-Pollution Prepared-Session Ledger

Owners: `crates/agent-acp/src/prepared_sessions.rs`,
`crates/agent-acp/src/runtime.rs`, `crates/desktop-runtime/src/lib.rs`.

Ephemeral ACP `session/new` calls opened solely for model or option discovery
can leave empty transcript files in native CLI history (`claude --resume`,
`codex resume`). Vibex prevents history pollution with an atomic ledger
`<vibex_home>/prepared-sessions.json` (`PreparedSessionLedger`):

1. **Register on `session/new`.** Hidden probe flows
   (`probe_runtime_session_configs_with_config`,
   `probe_copilot_runtime_session_once`) record `(native_session_id, agent_id,
   created_at_ms)` as soon as `session/new` returns a session ID.
2. **Immediate cleanup on probe shutdown.** Once the probe process shuts down,
   `finish_and_cleanup` removes the ledger entry and deletes the empty native
   probe transcript if one was created.
3. **Startup orphan sweep.** On `DesktopRuntime` startup,
   `sweep_stale_default` cleans entries older than
   `DEFAULT_STALE_PREPARED_SESSION_AGE_MS` (10 minutes) left behind by crashes.
4. **Strict deletion safety guard.** `is_safe_native_session_transcript_path`
   rejects any path containing `..`, non-`.json`/`.jsonl` extensions, or paths
   outside known native Agent session directories (`/.claude/projects/`,
   `/.codex/sessions/`, `/.gemini/tmp/`, `/.opencode/`, `/.kimi/`,
   `/.pi/agent/sessions/`, `/.cursor/`, `/.hermes/sessions/`). User workspace
   files can never be deleted.

---

## 8. Memory-Pressure & Prompt-Cache-Aware Process Reaping

Owners: `crates/agent-acp/src/memory_pressure.rs`,
`crates/agent-acp/src/runtime.rs`.

### 8.1 Cross-Platform Pressure Sampling

`current_memory_pressure()` classifies host memory availability into
`MemoryPressureLevel::{Normal, Elevated, Tight}` with zero external process
spawns where possible:
- **Linux:** parses `/proc/meminfo` (`MemAvailable / MemTotal`: `< 12%` →
  `Tight`, `< 25%` → `Elevated`, else `Normal`).
- **macOS:** inspects `vm.memory_pressure` / VM statistics.
- **Windows:** invokes Win32 `GlobalMemoryStatusEx` via direct FFI
  (`dwMemoryLoad >= 88%` → `Tight`, `>= 75%` → `Elevated`, else `Normal`).

### 8.2 Prompt-Cache Heat Protection

LLM prompt caches typically remain warm for ~5 minutes
(`PROMPT_CACHE_HOT_WINDOW = 300s`). In `AcpRuntimeClient::sweep_idle`:
- Each idle process is checked with `is_prompt_cache_hot(last_used_at_ms, now_ms)`
  and scored with `effective_process_idle_timeout_with_cache(base, pressure, hot)`.
- Under `MemoryPressureLevel::Tight`, `process_candidates` are sorted with
  **cold-cache processes evicted strictly before hot-cache processes** (tie-broken
  by LRU `last_used_at_ms`), preserving warm prompt caches when memory tightens
  while reclaiming stale idle workers aggressively.

---

## 9. Zero-Config Helper AI (`HelperTarget::AgentAccount`)

Owners: `crates/core/src/helper_ai.rs`,
`crates/desktop-runtime/src/helper_ai.rs`.

In addition to `HelperTarget::Gateway` and `HelperTarget::Provider` (see
[helper-ai.md](./helper-ai.md)), `HelperTarget::AgentAccount { agent_id, model }`
enables zero-config one-shot helper calls (title generation, commit messages,
rephrasing) using a signed-in local Agent CLI without configuring a Provider
Profile or starting Model Gateway:

- `model` is optional (`None` uses the CLI's default fast model).
- `build_agent_account_helper_command` constructs non-interactive,
  zero-session-persistence invocations without shell interpolation:
  - `claude`: `-p --no-session-persistence --output-format text [--model <m>] <prompt>`
  - `codex`: `exec [--model <m>] <prompt>`
  - `gemini`: `-p <prompt> [--model <m>]`
  - `opencode`: `run [--model <m>] <prompt>`
- Execution is bounded by `request.timeout`, uses `kill_on_drop(true)`, and maps
  failures to standard `HELPER_NOT_CONFIGURED` / `HELPER_TIMEOUT` /
  `HELPER_UPSTREAM` / `HELPER_EMPTY_REPLY` codes.

---

## 10. Cross-Surface Readiness Projection

Owner: `crates/vibex-ui/src/readiness.rs` (`default-features = false` compatible
across Desktop GPUI, TUI `ratatui`, and Native Mobile `nsh`).

```text
AgentReadinessSummary {
  agent_id: AgentId,
  origin_badge: AgentOriginBadge,        // UserCli | UserCliWithManagedAdapter | ManagedCopy | Custom | Unavailable
  account_kind: Option<AgentAccountKind>,
  plan_capsule: Option<String>,
  account_label: Option<String>,
  tightest_window_label: Option<String>,
  tightest_remaining_percent: Option<f64>,
  tightest_resets_at_ms: Option<i64>,
  quota_tone: AgentQuotaTone,            // Unknown | Healthy | Warning (<=25%) | Critical (<=10%)
  needs_sign_in: bool,
  is_ready: bool,
  upgrade_command: Option<String>,
}
```

- Desktop, TUI, and Mobile all project readiness through
  `project_agent_readiness_summary`, keeping origin labels, plan capsules,
  remaining-quota pills, relative reset hints, and upgrade hints consistent
  across every surface.
- Unverified Tier-0 state remains optimistic (`is_ready = true` while
  `needs_sign_in = false`) so users are never blocked by background verification;
  confirmed `AuthenticationRequired` flips `needs_sign_in = true` with a direct
  sign-in action.

---

## 11. Security, Privacy & Verification

### 11.1 Security & Privacy Rules
- Credential files read during Tier-0 inspection (`~/.claude/.credentials.json`,
  `$CODEX_HOME/auth.json`, `~/.gemini/oauth_creds.json`) are inspected strictly
  in memory to extract non-secret metadata (account email/hint, plan tier,
  expiry, or one-way SHA-256 fingerprint). Raw tokens and API keys are never
  logged, serialized into DTOs, persisted to SQLite, or sent over Remote RPC.
- `prepared-sessions.json` stores only opaque native session IDs, Agent IDs,
  timestamps, and optional native transcript paths validated against the
  native-directory allowlist.

### 11.2 Verification Commands

```bash
cargo test --locked -p vibex-core --lib -- mode_ceiling:: helper_ai:: agent_config:: agent_quota::
cargo test --locked -p vibex-config-switch --lib -- program_resolution::
cargo test --locked -p vibex-agent-acp --lib -- memory_pressure:: prepared_sessions:: exit_diagnostics::
cargo test --locked -p vibex-ui --lib -- readiness:: error_copy::
cargo test --locked -p vibex-desktop-runtime --lib -- first_start:: agent_local_account:: agent_self_check:: agent_quota:: agent_limit_notices:: lightweight_models:: native_config_watch:: helper_ai::
cargo test --locked -p vibex-tui --test config_center
```
