//! One-time first-start zero-config Agent auto-discovery and default selection.
//!
//! On a fresh Vibex installation (where no legacy user configuration exists and
//! `first_start_agent_discovery_v1` has not completed), discovers locally
//! installed built-in Agent CLIs, auto-registers them with
//! `AgentProgramPreference::PreferUser`, runs zero-process Tier 0 local
//! credential discovery, and seeds `default_runtime_selection` when unset so
//! users can chat immediately without manual setup.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast;
use vibex_config_switch::{LocalBuiltinAgentCandidate, ProviderConfigService};
use vibex_core::{
    AgentAuthContextStatus, AgentId, SessionRuntimeSelection, ShellEnvSource, VibexResult,
};
use vibex_db::{AgentConfigRepository, RuntimeBootstrapStateRepository, open_database};
use vibex_desktop_model::UiStateStore;
use vibex_remote::RemoteGateway;

use crate::agent_auth_context::AgentAuthContextService;
use crate::events::{DesktopEvent, ProviderConfigChangePhase, ProviderConfigChangedEvent};
use crate::shell_env::{self, HostShellEnvSnapshot};

const SHELL_ENV_BOOTSTRAP_WAIT_TIMEOUT: Duration = Duration::from_secs(4);

/// Priority order used when selecting the initial default Agent on a fresh
/// zero-config launch. Locally authenticated Agents always outrank unverified
/// Agents; within each tier, this order breaks ties deterministically.
const DEFAULT_AGENT_PRIORITY: &[&str] = &[
    "claude",
    "codex",
    "gemini",
    "opencode",
    "antigravity",
    "cursor",
    "copilot",
    "kimi",
    "qwen-code",
    "qwen",
    "cline",
    "devin",
    "grok",
    "codebuddy-code",
    "zcode",
    "pi",
    "deepseek-harness",
    "kiro",
    "trae",
    "goose",
    "junie",
    "factory-droid",
    "auggie",
    "amp-acp",
    "kilo",
    "mistral-vibe",
    "qoder",
    "qoder-cn",
    "omp",
    "openhands",
    "gitlab-duo",
    "muse-code",
    "minimax-code",
    "bob",
    "cortex-code",
    "cagent",
    "crush",
    "aider",
    "jcode",
    "hermes",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FirstStartDiscoveryOutcome {
    AlreadyCompleted,
    DeferredFallbackEnv,
    Completed {
        registered_agent_ids: Vec<AgentId>,
        default_selection: Option<SessionRuntimeSelection>,
    },
}

/// Executes one-time first-start zero-config Agent auto-discovery using the
/// real host shell environment snapshot and local binary scanner.
pub(crate) async fn run_first_start_agent_discovery(
    db_path: PathBuf,
    ui_state_path: PathBuf,
    provider_config: ProviderConfigService,
    auth_contexts: Arc<AgentAuthContextService>,
    events: broadcast::Sender<DesktopEvent>,
    remote_gateway: RemoteGateway,
) -> VibexResult<FirstStartDiscoveryOutcome> {
    let current_home =
        crate::agent_local_account::resolve_user_home(&shell_env::host_shell_env_snapshot());
    if is_first_start_completed_or_legacy(&db_path, current_home.as_deref())? {
        return Ok(FirstStartDiscoveryOutcome::AlreadyCompleted);
    }

    let host_env =
        shell_env::wait_for_host_shell_env_snapshot(SHELL_ENV_BOOTSTRAP_WAIT_TIMEOUT).await;
    let scanner_config = provider_config.clone();
    let candidates =
        tokio::task::spawn_blocking(move || scanner_config.scan_local_builtin_agent_candidates())
            .await
            .map_err(|error| {
                vibex_core::VibexError::process(
                    "first_start_scan_join_failed",
                    format!("first-start local Agent candidate scan panicked: {error}"),
                )
            })??;

    let home = crate::agent_local_account::resolve_user_home(&host_env);
    let outcome = execute_first_start_discovery(
        &db_path,
        &ui_state_path,
        &provider_config,
        &auth_contexts,
        &host_env,
        home.as_deref(),
        &candidates,
    )?;

    if let FirstStartDiscoveryOutcome::Completed {
        ref registered_agent_ids,
        ref default_selection,
    } = outcome
        && (!registered_agent_ids.is_empty() || default_selection.is_some())
    {
        let _ = events.send(DesktopEvent::ProviderConfigChanged(
            ProviderConfigChangedEvent {
                provider_profile_ids: Vec::new(),
                phase: ProviderConfigChangePhase::ProfilesChanged,
            },
        ));
        let _ = events.send(DesktopEvent::ProviderConfigChanged(
            ProviderConfigChangedEvent {
                provider_profile_ids: Vec::new(),
                phase: ProviderConfigChangePhase::RuntimeOptionsChanged,
            },
        ));
        let _ = remote_gateway.publish_provider_invalidation();
    }

    Ok(outcome)
}

pub const DEV_FAKE_AGENT_ENV: &str = "VIBEX_FAKE_AGENT";
pub const DEV_FAKE_AGENT_ID: &str = "fake-agent";
const DEV_FAKE_AGENT_FLAG: &str = "--fake-acp-agent";

pub(crate) fn dev_fake_agent_requested() -> bool {
    matches!(
        std::env::var(DEV_FAKE_AGENT_ENV)
            .ok()
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("1" | "true" | "on" | "yes")
    )
}

/// Registers or refreshes the offline scripted `fake-agent` custom ACP Agent
/// when `VIBEX_FAKE_AGENT=1` is set so UI scenarios can be replayed offline
/// without manual configuration.
pub(crate) fn ensure_dev_fake_agent_if_requested(
    provider_config: &ProviderConfigService,
    sidecar_command: Option<PathBuf>,
    events: &broadcast::Sender<DesktopEvent>,
    remote_gateway: &RemoteGateway,
) -> VibexResult<bool> {
    if !dev_fake_agent_requested() {
        return Ok(false);
    }
    let Some(exe) = sidecar_command.or_else(|| std::env::current_exe().ok()) else {
        return Ok(false);
    };
    let agent_id = AgentId::parse(DEV_FAKE_AGENT_ID)?;
    let command = vibex_core::AgentCommandConfig {
        command: exe.to_string_lossy().into_owned(),
        args: vec![DEV_FAKE_AGENT_FLAG.to_string()],
    };
    let label = "Fake Agent (Dev)".to_string();
    let description = Some(
        "Offline scripted ACP UI scenario runner (/help, /stream, /reasoning, /tools, /approval, /elicitation, /plan, /office-proposal, /error)"
            .to_string(),
    );

    let exists = provider_config
        .list_agent_catalog()?
        .agents
        .iter()
        .any(|entry| entry.id == agent_id);
    if exists {
        provider_config.update_agent_config(vibex_core::AgentUpdateConfigRequest {
            agent_id,
            added: Some(true),
            enabled: Some(true),
            label_override: Some(label),
            description_override: description,
            order_index: None,
            command: Some(command),
            env: None,
            params: None,
            program_preference: Some(vibex_core::AgentProgramPreference::CustomCommand),
        })?;
    } else {
        provider_config.create_custom_agent(vibex_core::CustomAgentCreateRequest {
            agent_id,
            label,
            description,
            command,
            env: std::collections::BTreeMap::new(),
        })?;
    }

    let _ = events.send(DesktopEvent::ProviderConfigChanged(
        ProviderConfigChangedEvent {
            provider_profile_ids: Vec::new(),
            phase: ProviderConfigChangePhase::ProfilesChanged,
        },
    ));
    let _ = events.send(DesktopEvent::ProviderConfigChanged(
        ProviderConfigChangedEvent {
            provider_profile_ids: Vec::new(),
            phase: ProviderConfigChangePhase::RuntimeOptionsChanged,
        },
    ));
    let _ = remote_gateway.publish_provider_invalidation();
    Ok(true)
}

const FIRST_START_HOST_FINGERPRINT_KEY: &str = "first_start_host_fingerprint_v1";

pub(crate) fn compute_host_fingerprint(home: Option<&Path>) -> String {
    // Deterministic FNV-1a 64-bit hash over OS, CPU arch, and user home path so
    // the stored fingerprint stays opaque (no raw path/username in SQLite).
    let mut hash: u64 = 0xcbf29ce484222325;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &byte in bytes {
            *h ^= u64::from(byte);
            *h = h.wrapping_mul(0x00000100000001b3);
        }
        *h ^= 0xff;
        *h = h.wrapping_mul(0x00000100000001b3);
    };
    feed(&mut hash, std::env::consts::OS.as_bytes());
    feed(&mut hash, std::env::consts::ARCH.as_bytes());
    if let Some(home_dir) = home {
        feed(&mut hash, home_dir.to_string_lossy().as_bytes());
    }
    format!(
        "{}-{}-{hash:016x}",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

fn is_first_start_completed_or_legacy(db_path: &Path, home: Option<&Path>) -> VibexResult<bool> {
    let conn = open_database(db_path)?;
    if let Some(marker) = RuntimeBootstrapStateRepository::get(
        &conn,
        RuntimeBootstrapStateRepository::FIRST_START_AGENT_DISCOVERY_KEY,
    )? {
        // If a completed zero-config database was restored from another machine
        // (host fingerprint mismatch), allow local CLI discovery to run again on
        // the new host while preserving existing AgentProgramPreference rows.
        if marker == "completed" {
            let current_fp = compute_host_fingerprint(home);
            match RuntimeBootstrapStateRepository::get(&conn, FIRST_START_HOST_FINGERPRINT_KEY)? {
                Some(stored_fp) if stored_fp != current_fp => {
                    return Ok(false);
                }
                None => {
                    let _ = RuntimeBootstrapStateRepository::set(
                        &conn,
                        FIRST_START_HOST_FINGERPRINT_KEY,
                        &current_fp,
                    );
                }
                Some(_) => {}
            }
        }
        return Ok(true);
    }
    // Defense-in-depth legacy check: if the user already configured or removed
    // any Agent, created a session, or saved a Provider Profile before first
    // start ran, never alter their roster or default selection.
    let has_user_state = !AgentConfigRepository::list(&conn)?.is_empty()
        || conn
            .query_row(
                "SELECT CASE WHEN EXISTS(SELECT 1 FROM agent_sessions)
                    OR EXISTS(SELECT 1 FROM provider_profiles)
                 THEN 1 ELSE 0 END",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0)
            != 0;
    if has_user_state {
        let _ = RuntimeBootstrapStateRepository::set_if_absent(
            &conn,
            RuntimeBootstrapStateRepository::FIRST_START_AGENT_DISCOVERY_KEY,
            "legacy_upgrade",
        );
        return Ok(true);
    }
    Ok(false)
}

/// Pure, deterministic core of first-start auto-discovery (directly testable
/// with synthetic candidate lists and temporary home directories).
pub(crate) fn execute_first_start_discovery(
    db_path: &Path,
    ui_state_path: &Path,
    provider_config: &ProviderConfigService,
    auth_contexts: &AgentAuthContextService,
    host_env: &HostShellEnvSnapshot,
    home: Option<&Path>,
    candidates: &[LocalBuiltinAgentCandidate],
) -> VibexResult<FirstStartDiscoveryOutcome> {
    if is_first_start_completed_or_legacy(db_path, home)? {
        return Ok(FirstStartDiscoveryOutcome::AlreadyCompleted);
    }

    // If login shell capture fell back to the minimal GUI process environment
    // and found zero local CLIs, defer without marking first_start completed so
    // the next launch retries once the login shell PATH is available.
    if host_env.source == ShellEnvSource::FallbackProcessEnv && candidates.is_empty() {
        return Ok(FirstStartDiscoveryOutcome::DeferredFallbackEnv);
    }

    let mut registered_agent_ids = Vec::new();
    let mut ranked_candidates: Vec<(AgentId, vibex_core::AgentAuthContextId, bool)> = Vec::new();

    for candidate in candidates {
        if candidate.eligible_for_auto_add
            && provider_config
                .auto_register_discovered_builtin_agent(&candidate.agent_id)?
                .is_some()
        {
            registered_agent_ids.push(candidate.agent_id.clone());
        }

        if auth_contexts.supports_agent_account(&candidate.agent_id) {
            let context = match home {
                Some(home_dir) => auth_contexts
                    .apply_tier0_local_discovery_with_home(&candidate.agent_id, home_dir, host_env)
                    .ok()
                    .flatten()
                    .or_else(|| auth_contexts.ensure_default(&candidate.agent_id).ok()),
                None => auth_contexts.ensure_default(&candidate.agent_id).ok(),
            };
            if let Some(context) = context {
                let is_authenticated = context.status == AgentAuthContextStatus::Authenticated;
                ranked_candidates.push((candidate.agent_id.clone(), context.id, is_authenticated));
            }
        }
    }

    let chosen_default = select_best_default_runtime(&ranked_candidates);
    let mut written_default = None;
    if let Some(selection) = chosen_default {
        let store = UiStateStore::new(ui_state_path);
        let mut loaded = store
            .load_or_default(vibex_core::unix_timestamp_ms())
            .map(|load| load.state)
            .unwrap_or_default();
        if loaded.composer.default_runtime_selection.is_none() {
            loaded.composer.default_runtime_selection = Some(selection.clone());
            if store.save(&loaded).is_ok() {
                written_default = Some(selection);
            }
        }
    }

    let conn = open_database(db_path)?;
    RuntimeBootstrapStateRepository::set(
        &conn,
        RuntimeBootstrapStateRepository::FIRST_START_AGENT_DISCOVERY_KEY,
        "completed",
    )?;
    RuntimeBootstrapStateRepository::set(
        &conn,
        FIRST_START_HOST_FINGERPRINT_KEY,
        &compute_host_fingerprint(home),
    )?;

    Ok(FirstStartDiscoveryOutcome::Completed {
        registered_agent_ids,
        default_selection: written_default,
    })
}

fn select_best_default_runtime(
    candidates: &[(AgentId, vibex_core::AgentAuthContextId, bool)],
) -> Option<SessionRuntimeSelection> {
    if candidates.is_empty() {
        return None;
    }
    let priority_rank = |agent_id: &AgentId| -> usize {
        DEFAULT_AGENT_PRIORITY
            .iter()
            .position(|candidate| *candidate == agent_id.as_str())
            .unwrap_or(DEFAULT_AGENT_PRIORITY.len())
    };
    candidates
        .iter()
        .min_by_key(|(agent_id, _, authenticated)| {
            (!*authenticated, priority_rank(agent_id), agent_id.as_str())
        })
        .map(|(agent_id, auth_context_id, _)| {
            SessionRuntimeSelection::agent_default(agent_id.clone(), auth_context_id.clone())
        })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;

    use vibex_agent::AgentManager;
    use vibex_agent_acp::{AcpRuntimeClient, DisabledAcpTerminalHost};
    use vibex_core::{
        AgentAccountKind, AgentAuthVerificationSource, AgentListRequest, AgentProgramPreference,
        CliInstallMethod,
    };
    use vibex_db::{AgentAuthContextRepository, AgentAuthModelCatalogRepository, apply_migrations};

    use super::*;
    use crate::AgentAuthCatalogService;

    fn test_services(
        dir: &Path,
    ) -> (
        PathBuf,
        PathBuf,
        ProviderConfigService,
        Arc<AgentAuthContextService>,
    ) {
        let db_path = dir.join("vibex.db");
        let ui_state_path = dir.join("desktop-ui-state.json");
        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        drop(conn);

        let provider_config = ProviderConfigService::new(&db_path);
        let acp_runtime = Arc::new(AcpRuntimeClient::new(provider_config.clone()));
        let manager = Arc::new(AgentManager::new(&db_path).unwrap());
        let auth_catalog = Arc::new(AgentAuthCatalogService::new(
            manager.clone(),
            provider_config.clone(),
        ));
        let auth_contexts = Arc::new(
            AgentAuthContextService::new(
                db_path.clone(),
                manager,
                acp_runtime,
                Arc::new(DisabledAcpTerminalHost),
                auth_catalog,
                provider_config.clone(),
            )
            .unwrap(),
        );
        (db_path, ui_state_path, provider_config, auth_contexts)
    }

    fn candidate(id: &str) -> LocalBuiltinAgentCandidate {
        LocalBuiltinAgentCandidate {
            agent_id: AgentId::parse(id).unwrap(),
            binary_path: format!("/opt/homebrew/bin/{id}"),
            install_method: CliInstallMethod::Homebrew,
            already_added: false,
            eligible_for_auto_add: true,
        }
    }

    #[test]
    fn first_start_auto_registers_prioritizes_authenticated_and_seeds_default() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(home.join(".codex")).unwrap();
        // Codex has valid API key auth; Claude has binary installed but no local auth.
        fs::write(
            home.join(".codex").join("auth.json"),
            r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-test-local"}"#,
        )
        .unwrap();

        let (db_path, ui_state_path, provider_config, auth_contexts) = test_services(dir.path());
        let host_env = HostShellEnvSnapshot {
            source: ShellEnvSource::LoginShell,
            search_paths: vec![PathBuf::from("/opt/homebrew/bin")],
            vars: BTreeMap::new(),
        };

        let outcome = execute_first_start_discovery(
            &db_path,
            &ui_state_path,
            &provider_config,
            &auth_contexts,
            &host_env,
            Some(&home),
            &[candidate("claude"), candidate("codex")],
        )
        .unwrap();

        match outcome {
            FirstStartDiscoveryOutcome::Completed {
                registered_agent_ids,
                default_selection,
            } => {
                assert_eq!(registered_agent_ids.len(), 2);
                let selection = default_selection.expect("best default selection should be set");
                // Codex is Tier-0 authenticated so it beats unverified Claude.
                assert_eq!(selection.agent_id.as_str(), "codex");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }

        // Verify persisted Agent configs have PreferUser and added=true.
        // Use cached listing with `include_disabled: true` so the assertion
        // inspects persisted SQLite config without requiring synthetic
        // candidates to be installed on the host test runner.
        let listed = provider_config
            .list_agents_cached(AgentListRequest {
                include_disabled: true,
            })
            .unwrap();
        for expected_id in ["claude", "codex"] {
            let entry = listed
                .agents
                .iter()
                .find(|a| a.id.as_str() == expected_id)
                .unwrap_or_else(|| panic!("expected persisted agent config for {expected_id}"));
            assert!(entry.added);
            assert!(entry.enabled);
            assert_eq!(entry.program_preference, AgentProgramPreference::PreferUser);
        }

        // Verify Codex auth context was fast-path promoted with provisional AgentDefaultOnly catalog.
        let conn = open_database(&db_path).unwrap();
        let codex_ctx =
            AgentAuthContextRepository::get_by_agent(&conn, &AgentId::parse("codex").unwrap())
                .unwrap()
                .unwrap();
        assert_eq!(codex_ctx.status, AgentAuthContextStatus::Authenticated);
        assert_eq!(codex_ctx.account_kind, Some(AgentAccountKind::ApiKey));
        assert_eq!(
            codex_ctx.verification_source,
            Some(AgentAuthVerificationSource::LocalConfigFastPath)
        );
        let catalogs =
            AgentAuthModelCatalogRepository::list_current(&conn, std::slice::from_ref(&codex_ctx))
                .unwrap();
        let catalog = catalogs
            .first()
            .expect("provisional AgentDefaultOnly snapshot should exist");
        assert_eq!(
            catalog.status,
            vibex_core::AgentAuthModelCatalogStatus::AgentDefaultOnly
        );
        assert!(!catalog.runtime_options_complete);

        // Verify UI state received default_runtime_selection.
        let ui_state = UiStateStore::new(&ui_state_path)
            .load_read_only()
            .unwrap()
            .state;
        assert_eq!(
            ui_state
                .composer
                .default_runtime_selection
                .as_ref()
                .map(|s| s.agent_id.as_str()),
            Some("codex")
        );

        // Second run is a no-op (AlreadyCompleted).
        let second = execute_first_start_discovery(
            &db_path,
            &ui_state_path,
            &provider_config,
            &auth_contexts,
            &host_env,
            Some(&home),
            &[candidate("gemini")],
        )
        .unwrap();
        assert_eq!(second, FirstStartDiscoveryOutcome::AlreadyCompleted);
    }

    #[test]
    fn first_start_defers_when_fallback_env_finds_zero_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let (db_path, ui_state_path, provider_config, auth_contexts) = test_services(dir.path());
        let fallback_env = HostShellEnvSnapshot {
            source: ShellEnvSource::FallbackProcessEnv,
            search_paths: Vec::new(),
            vars: BTreeMap::new(),
        };

        let deferred = execute_first_start_discovery(
            &db_path,
            &ui_state_path,
            &provider_config,
            &auth_contexts,
            &fallback_env,
            Some(dir.path()),
            &[],
        )
        .unwrap();
        assert_eq!(deferred, FirstStartDiscoveryOutcome::DeferredFallbackEnv);

        // Key must remain unset so next launch retries when LoginShell succeeds.
        let conn = open_database(&db_path).unwrap();
        assert_eq!(
            RuntimeBootstrapStateRepository::get(
                &conn,
                RuntimeBootstrapStateRepository::FIRST_START_AGENT_DISCOVERY_KEY,
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn first_start_rediscovers_when_host_fingerprint_changes_after_backup_restore() {
        let dir = tempfile::tempdir().unwrap();
        let (db_path, ui_state_path, provider_config, auth_contexts) = test_services(dir.path());
        let home_a = dir.path().join("host-a-home");
        let home_b = dir.path().join("host-b-home");
        fs::create_dir_all(&home_a).unwrap();
        fs::create_dir_all(&home_b).unwrap();
        let env = HostShellEnvSnapshot {
            source: ShellEnvSource::LoginShell,
            search_paths: Vec::new(),
            vars: BTreeMap::new(),
        };

        let first = execute_first_start_discovery(
            &db_path,
            &ui_state_path,
            &provider_config,
            &auth_contexts,
            &env,
            Some(&home_a),
            &[candidate("claude")],
        )
        .unwrap();
        assert!(matches!(
            first,
            FirstStartDiscoveryOutcome::Completed { .. }
        ));

        // Same host stays completed.
        let same_host = execute_first_start_discovery(
            &db_path,
            &ui_state_path,
            &provider_config,
            &auth_contexts,
            &env,
            Some(&home_a),
            &[candidate("codex")],
        )
        .unwrap();
        assert_eq!(same_host, FirstStartDiscoveryOutcome::AlreadyCompleted);

        // Restored onto a different machine (different home path -> different
        // host fingerprint): newly present local CLI is discovered cleanly.
        let migrated = execute_first_start_discovery(
            &db_path,
            &ui_state_path,
            &provider_config,
            &auth_contexts,
            &env,
            Some(&home_b),
            &[candidate("codex")],
        )
        .unwrap();
        assert!(matches!(
            migrated,
            FirstStartDiscoveryOutcome::Completed {
                ref registered_agent_ids,
                ..
            } if registered_agent_ids.contains(&AgentId::parse("codex").unwrap())
        ));
    }
}
