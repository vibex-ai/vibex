//! Proactive Tier-0 credential/expiry self-check and sleep-wake recovery
//! helpers for zero-config Agent readiness.
//!
//! Strictly adheres to the Tier-0 safety contract: zero subprocess spawning,
//! zero OS keychain access, zero network calls. Pure local credential file
//! inspection plus SQLite state reconciliation.

use std::path::Path;

use vibex_config_switch::ProviderConfigService;
use vibex_core::{AgentAuthContext, AgentAuthContextStatus, AgentId, VibexResult};
use vibex_db::{AgentAuthContextRepository, open_database};

use crate::agent_auth_context::AgentAuthContextService;
use crate::agent_local_account::detect_local_agent_account;
use crate::shell_env::HostShellEnvSnapshot;

/// Elapsed wall-clock threshold (10 minutes, 2x the normal 5-minute refresh
/// tick) that indicates host sleep/hibernate or a forward system clock jump.
pub(crate) const WAKE_CLOCK_JUMP_THRESHOLD_MS: i64 = 10 * 60 * 1_000;

/// Returns `true` when wall-clock elapsed time since the previous tick
/// indicates the host slept/hibernated or jumped forward in time.
pub(crate) fn is_wake_clock_jump(previous_wall_ms: i64, now_wall_ms: i64) -> bool {
    now_wall_ms.saturating_sub(previous_wall_ms) >= WAKE_CLOCK_JUMP_THRESHOLD_MS
}

/// Summary of state changes applied during a Tier-0 readiness self-check pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentReadinessSelfCheckReport {
    /// Agents promoted from `Unverified` or `Unavailable` to `Authenticated` via fresh local credentials.
    pub promoted_agents: Vec<AgentId>,
    /// Already-authenticated Agents whose local account metadata (email, plan, expiry) changed.
    pub metadata_updated_agents: Vec<AgentId>,
    /// Authenticated Agents whose persisted `sign_in_expires_at_ms` passed without a fresh local token.
    pub expired_agents: Vec<AgentId>,
}

impl AgentReadinessSelfCheckReport {
    pub fn has_changes(&self) -> bool {
        !self.promoted_agents.is_empty()
            || !self.metadata_updated_agents.is_empty()
            || !self.expired_agents.is_empty()
    }
}

/// Runs a zero-subprocess, zero-keychain Tier-0 self-check across all added &
/// enabled Agents that support agent-account authentication.
///
/// 1. Detects newly valid local CLI logins (e.g. after running `claude login`
///    or `codex login` in an external terminal) and promotes `Unverified` or
///    transiently `Unavailable` contexts to `Authenticated`.
/// 2. Refreshes changed metadata (plan tier, account email, renewed expiry) on
///    already-authenticated contexts.
/// 3. Detects expired `sign_in_expires_at_ms` tokens when local credentials no
///    longer carry a valid non-expired token, transitioning the context to
///    `AuthenticationRequired` so all clients surface the sign-in affordance
///    proactively.
/// 4. Never overrides an explicit `AuthenticationRequired` (user logout) or
///    in-progress `Verifying` context.
pub(crate) fn reconcile_agent_readiness_with_home(
    db_path: &Path,
    provider_config: &ProviderConfigService,
    auth_contexts: &AgentAuthContextService,
    home: &Path,
    host_env: &HostShellEnvSnapshot,
    now_ms: i64,
) -> VibexResult<AgentReadinessSelfCheckReport> {
    let mut report = AgentReadinessSelfCheckReport::default();
    // Use cached listing with `include_disabled: true` so this Tier-0 pass
    // stays pure SQLite + local credential file inspection (no host PATH
    // probing) and still reconciles added & enabled Agents even when the host
    // process PATH does not resolve their CLI binary.
    let agents = provider_config
        .list_agents_cached(vibex_core::AgentListRequest {
            include_disabled: true,
        })?
        .agents;
    let existing_contexts = auth_contexts.list()?;

    for agent in agents {
        if !agent.added || !agent.enabled || !auth_contexts.supports_agent_account(&agent.id) {
            continue;
        }
        let existing = existing_contexts
            .iter()
            .find(|ctx| ctx.agent_id == agent.id)
            .cloned();

        // Never override explicit logout or an in-flight interactive verification.
        if existing.as_ref().is_some_and(|ctx| {
            matches!(
                ctx.status,
                AgentAuthContextStatus::AuthenticationRequired | AgentAuthContextStatus::Verifying
            )
        }) {
            continue;
        }

        let detection = detect_local_agent_account(&agent.id, home, host_env);
        let local_token_valid = detection.authenticated
            && !detection
                .sign_in_expires_at_ms
                .is_some_and(|exp| exp <= now_ms);

        if local_token_valid {
            let needs_promotion = existing.as_ref().is_none_or(|ctx| {
                matches!(
                    ctx.status,
                    AgentAuthContextStatus::Unverified | AgentAuthContextStatus::Unavailable
                )
            });
            let metadata_changed = existing
                .as_ref()
                .is_some_and(|ctx| metadata_differs(ctx, &detection));
            if (needs_promotion || metadata_changed)
                && let Some(updated) = auth_contexts
                    .apply_tier0_local_discovery_with_home(&agent.id, home, host_env)?
            {
                if needs_promotion && updated.status == AgentAuthContextStatus::Authenticated {
                    report.promoted_agents.push(agent.id.clone());
                } else if metadata_changed {
                    report.metadata_updated_agents.push(agent.id.clone());
                }
            }
            continue;
        }

        // Check whether an already-authenticated context's known expiration
        // timestamp has passed without a refreshed local credential replacing it.
        if let Some(ctx) = existing
            && ctx.status == AgentAuthContextStatus::Authenticated
            && ctx.sign_in_expires_at_ms.is_some_and(|exp| exp <= now_ms)
        {
            let conn = open_database(db_path)?;
            if AgentAuthContextRepository::compare_and_set(
                &conn,
                &ctx.id,
                ctx.revision,
                AgentAuthContextStatus::AuthenticationRequired,
                None,
                None,
                None,
                false,
            )
            .is_ok()
            {
                report.expired_agents.push(agent.id.clone());
            }
        }
    }

    Ok(report)
}

fn metadata_differs(
    existing: &AgentAuthContext,
    detection: &crate::agent_local_account::LocalAgentAccountDetection,
) -> bool {
    let update = detection.to_metadata_update();
    (update.account_hint.is_some() && update.account_hint != existing.account_hint)
        || (update.account_kind.is_some() && update.account_kind != existing.account_kind)
        || (update.plan_label.is_some() && update.plan_label != existing.plan_label)
        || (update.plan_tier.is_some() && update.plan_tier != existing.plan_tier)
        || (update.account_email.is_some() && update.account_email != existing.account_email)
        || (update.sign_in_expires_at_ms.is_some()
            && update.sign_in_expires_at_ms != existing.sign_in_expires_at_ms)
        || (update.clear_sign_in_expires_at && existing.sign_in_expires_at_ms.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;
    use std::sync::Arc;
    use vibex_agent::AgentManager;
    use vibex_agent_acp::{AcpRuntimeClient, DisabledAcpTerminalHost};
    use vibex_core::ShellEnvSource;
    use vibex_db::apply_migrations;

    use crate::AgentAuthCatalogService;

    fn test_host_env() -> HostShellEnvSnapshot {
        HostShellEnvSnapshot {
            source: ShellEnvSource::LoginShell,
            search_paths: Vec::new(),
            vars: BTreeMap::new(),
        }
    }

    #[test]
    fn detects_wake_clock_jump_threshold() {
        assert!(!is_wake_clock_jump(1_000, 1_000 + 5 * 60 * 1_000));
        assert!(!is_wake_clock_jump(
            1_000,
            1_000 + WAKE_CLOCK_JUMP_THRESHOLD_MS - 1
        ));
        assert!(is_wake_clock_jump(
            1_000,
            1_000 + WAKE_CLOCK_JUMP_THRESHOLD_MS
        ));
        assert!(is_wake_clock_jump(1_000, 1_000 + 60 * 60 * 1_000));
    }

    #[test]
    fn promotes_external_login_updates_metadata_and_flags_expired_tokens() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("vibex.db");
        let mut conn = open_database(&db_path).expect("open db");
        apply_migrations(&mut conn).expect("migrations");
        drop(conn);

        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");

        let provider_config = ProviderConfigService::new(&db_path);
        let acp_runtime = Arc::new(AcpRuntimeClient::new(provider_config.clone()));
        let manager = Arc::new(AgentManager::new(&db_path).expect("manager"));
        let auth_catalog = Arc::new(AgentAuthCatalogService::new(
            manager.clone(),
            provider_config.clone(),
        ));
        let auth_contexts = AgentAuthContextService::new(
            db_path.clone(),
            manager,
            acp_runtime,
            Arc::new(DisabledAcpTerminalHost),
            auth_catalog,
            provider_config.clone(),
        )
        .expect("auth_contexts");

        let claude = AgentId::parse("claude").expect("claude");
        provider_config
            .auto_register_discovered_builtin_agent(&claude)
            .expect("register claude");
        let env = test_host_env();

        // 1. Before any local credential exists, self-check is a clean no-op.
        let initial = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            1_700_000_000_000,
        )
        .expect("initial self-check");
        assert!(!initial.has_changes());

        // 2. User runs `claude login` externally; Tier-0 self-check promotes it.
        let claude_dir = home.join(".claude");
        fs::create_dir_all(&claude_dir).expect("claude dir");
        fs::write(
            claude_dir.join(".credentials.json"),
            r#"{
                "claudeAiOauth": {
                    "accessToken": "sk-ant-oat01-fresh-token",
                    "expiresAt": 1700010000000,
                    "subscriptionType": "max",
                    "rateLimitTier": "default_claude_max_20x"
                }
            }"#,
        )
        .expect("write credentials");

        let promoted = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            1_700_000_000_000,
        )
        .expect("promote self-check");
        assert_eq!(promoted.promoted_agents, vec![claude.clone()]);
        assert!(promoted.expired_agents.is_empty());

        // 3. Re-running with unchanged credentials is an idempotent no-op.
        let steady = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            1_700_000_000_000,
        )
        .expect("steady self-check");
        assert!(!steady.has_changes());

        // 4. After expiry passes without a refreshed token, self-check marks
        // AuthenticationRequired so clients show the sign-in CTA proactively.
        let expired = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            1_700_020_000_000,
        )
        .expect("expiry self-check");
        assert_eq!(expired.expired_agents, vec![claude.clone()]);
        let ctx = auth_contexts
            .list()
            .expect("list")
            .into_iter()
            .find(|ctx| ctx.agent_id == claude)
            .expect("claude context");
        assert_eq!(ctx.status, AgentAuthContextStatus::AuthenticationRequired);
    }

    #[test]
    fn reconciles_added_enabled_agent_even_when_binary_is_not_on_host_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("vibex.db");
        let mut conn = open_database(&db_path).expect("open db");
        apply_migrations(&mut conn).expect("migrations");
        drop(conn);

        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");

        let provider_config = ProviderConfigService::new(&db_path);
        let acp_runtime = Arc::new(AcpRuntimeClient::new(provider_config.clone()));
        let manager = Arc::new(AgentManager::new(&db_path).expect("manager"));
        let auth_catalog = Arc::new(AgentAuthCatalogService::new(
            manager.clone(),
            provider_config.clone(),
        ));
        let auth_contexts = AgentAuthContextService::new(
            db_path.clone(),
            manager,
            acp_runtime,
            Arc::new(DisabledAcpTerminalHost),
            auth_catalog,
            provider_config.clone(),
        )
        .expect("auth_contexts");

        let claude = AgentId::parse("claude").expect("claude");
        // Point Claude at a deliberately missing custom command so `installed`
        // is guaranteed `false` even on developer machines with `/usr/bin/claude`.
        provider_config
            .update_agent_config(vibex_core::AgentUpdateConfigRequest {
                agent_id: claude.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: Some(vibex_core::AgentCommandConfig {
                    command: dir
                        .path()
                        .join("missing-claude-binary")
                        .to_string_lossy()
                        .into_owned(),
                    args: Vec::new(),
                }),
                env: None,
                params: None,
                program_preference: Some(vibex_core::AgentProgramPreference::CustomCommand),
            })
            .expect("register claude with missing binary");

        let claude_dir = home.join(".claude");
        fs::create_dir_all(&claude_dir).expect("claude dir");
        fs::write(
            claude_dir.join(".credentials.json"),
            r#"{
                "claudeAiOauth": {
                    "accessToken": "sk-ant-oat01-ci-clean-runner",
                    "expiresAt": 1700010000000
                }
            }"#,
        )
        .expect("write credentials");

        let env = test_host_env();
        let promoted = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            1_700_000_000_000,
        )
        .expect("promote self-check without installed binary");
        assert_eq!(promoted.promoted_agents, vec![claude.clone()]);

        let expired = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            1_700_020_000_000,
        )
        .expect("expiry self-check without installed binary");
        assert_eq!(expired.expired_agents, vec![claude]);
    }

    #[test]
    fn refreshes_metadata_when_account_hint_changes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("vibex.db");
        let mut conn = open_database(&db_path).expect("open db");
        apply_migrations(&mut conn).expect("migrations");
        drop(conn);

        let home = dir.path().join("home");
        let codex_dir = home.join(".codex");
        fs::create_dir_all(&codex_dir).expect("codex dir");

        let provider_config = ProviderConfigService::new(&db_path);
        let acp_runtime = Arc::new(AcpRuntimeClient::new(provider_config.clone()));
        let manager = Arc::new(AgentManager::new(&db_path).expect("manager"));
        let auth_catalog = Arc::new(AgentAuthCatalogService::new(
            manager.clone(),
            provider_config.clone(),
        ));
        let auth_contexts = AgentAuthContextService::new(
            db_path.clone(),
            manager,
            acp_runtime,
            Arc::new(DisabledAcpTerminalHost),
            auth_catalog,
            provider_config.clone(),
        )
        .expect("auth_contexts");

        let codex = AgentId::parse("codex").expect("codex");
        provider_config
            .auto_register_discovered_builtin_agent(&codex)
            .expect("register codex");
        let env = test_host_env();

        fs::write(
            codex_dir.join("config.toml"),
            r#"
model_provider = "magpie"
[model_providers.magpie]
base_url = "http://127.0.0.1:4000/v1"
experimental_bearer_token = "tok-1"
"#,
        )
        .expect("write initial config");

        let promoted = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            1_700_000_000_000,
        )
        .expect("promote codex");
        assert_eq!(promoted.promoted_agents, vec![codex.clone()]);

        // Change gateway host while keeping plan_label ("magpie") and account_kind identical.
        fs::write(
            codex_dir.join("config.toml"),
            r#"
model_provider = "magpie"
[model_providers.magpie]
base_url = "https://magpie.corp.internal/v1"
experimental_bearer_token = "tok-1"
"#,
        )
        .expect("write updated config");

        let refreshed = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            1_700_000_001_000,
        )
        .expect("refresh codex hint");
        assert_eq!(refreshed.metadata_updated_agents, vec![codex.clone()]);
        let ctx = auth_contexts
            .list()
            .expect("list")
            .into_iter()
            .find(|ctx| ctx.agent_id == codex)
            .expect("codex context");
        assert_eq!(
            ctx.account_hint.as_deref(),
            Some("magpie (magpie.corp.internal)")
        );
    }

    #[test]
    fn recovers_unavailable_context_via_local_credentials_without_overriding_logout() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("vibex.db");
        let mut conn = open_database(&db_path).expect("open db");
        apply_migrations(&mut conn).expect("migrations");
        drop(conn);

        let home = dir.path().join("home");
        let opencode_data = home.join(".local").join("share").join("opencode");
        let opencode_cfg = home.join(".config").join("opencode");
        let claude_dir = home.join(".claude");
        fs::create_dir_all(&opencode_data).expect("opencode data");
        fs::create_dir_all(&opencode_cfg).expect("opencode cfg");
        fs::create_dir_all(&claude_dir).expect("claude dir");

        fs::write(
            opencode_data.join("auth.json"),
            r#"{"bai":{"type":"api","key":"sk-local-opencode"}}"#,
        )
        .expect("write opencode auth");
        fs::write(
            opencode_cfg.join("opencode.json"),
            r#"{"model":"bai/deepseek-v4.1-flash"}"#,
        )
        .expect("write opencode config");
        fs::write(
            claude_dir.join(".credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-valid","expiresAt":1700010000000}}"#,
        )
        .expect("write claude creds");

        let provider_config = ProviderConfigService::new(&db_path);
        let acp_runtime = Arc::new(AcpRuntimeClient::new(provider_config.clone()));
        let manager = Arc::new(AgentManager::new(&db_path).expect("manager"));
        let auth_catalog = Arc::new(AgentAuthCatalogService::new(
            manager.clone(),
            provider_config.clone(),
        ));
        let auth_contexts = AgentAuthContextService::new(
            db_path.clone(),
            manager,
            acp_runtime,
            Arc::new(DisabledAcpTerminalHost),
            auth_catalog,
            provider_config.clone(),
        )
        .expect("auth_contexts");

        let opencode = AgentId::parse("opencode").expect("opencode");
        let claude = AgentId::parse("claude").expect("claude");
        provider_config
            .auto_register_discovered_builtin_agent(&opencode)
            .expect("register opencode");
        provider_config
            .auto_register_discovered_builtin_agent(&claude)
            .expect("register claude");

        // Simulate a stale transient failure (`Unavailable`) on OpenCode and an
        // explicit logout (`AuthenticationRequired`) on Claude.
        let opencode_ctx = auth_contexts
            .ensure_default(&opencode)
            .expect("opencode default");
        let claude_ctx = auth_contexts
            .ensure_default(&claude)
            .expect("claude default");
        let conn = open_database(&db_path).expect("open db");
        let unavailable = AgentAuthContextRepository::compare_and_set(
            &conn,
            &opencode_ctx.id,
            opencode_ctx.revision,
            AgentAuthContextStatus::Unavailable,
            Some("OpenCode (bai)"),
            Some("local_opencode_auth"),
            None,
            true,
        )
        .expect("mark opencode unavailable");
        AgentAuthContextRepository::compare_and_set(
            &conn,
            &claude_ctx.id,
            claude_ctx.revision,
            AgentAuthContextStatus::AuthenticationRequired,
            None,
            None,
            None,
            true,
        )
        .expect("mark claude logged out");
        drop(conn);

        let env = test_host_env();
        let report = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            1_700_000_000_000,
        )
        .expect("reconcile readiness");

        assert_eq!(report.promoted_agents, vec![opencode.clone()]);
        let contexts = auth_contexts.list().expect("list contexts");
        let recovered = contexts
            .iter()
            .find(|ctx| ctx.agent_id == opencode)
            .expect("opencode ctx");
        assert_eq!(recovered.status, AgentAuthContextStatus::Authenticated);
        assert_eq!(recovered.revision, unavailable.revision);

        let claude_after = contexts
            .iter()
            .find(|ctx| ctx.agent_id == claude)
            .expect("claude ctx");
        assert_eq!(
            claude_after.status,
            AgentAuthContextStatus::AuthenticationRequired
        );

        let conn = open_database(&db_path).expect("open db");
        let snapshots = vibex_db::AgentAuthModelCatalogRepository::list_current(
            &conn,
            std::slice::from_ref(recovered),
        )
        .expect("query catalog");
        let catalog = snapshots
            .first()
            .expect("recovered opencode context should have a seeded model catalog");
        assert!(
            catalog
                .models
                .iter()
                .any(|model| model.model_id == "bai/deepseek-v4.1-flash")
        );
    }

    fn fake_jwt(payload_json: &str) -> String {
        use base64::Engine as _;
        let header = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"alg":"RS256","typ":"JWT"}"#);
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload_json);
        format!("{header}.{payload}.signature")
    }

    #[test]
    fn keeps_refreshable_codex_claude_and_gemini_authenticated_past_short_lived_exp_and_clears_stale_db_expiry()
     {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("vibex.db");
        let mut conn = open_database(&db_path).expect("open db");
        apply_migrations(&mut conn).expect("migrations");
        drop(conn);

        let home = dir.path().join("home");
        let codex_dir = home.join(".codex");
        let claude_dir = home.join(".claude");
        let gemini_dir = home.join(".gemini");
        fs::create_dir_all(&codex_dir).expect("codex dir");
        fs::create_dir_all(&claude_dir).expect("claude dir");
        fs::create_dir_all(&gemini_dir).expect("gemini dir");

        // All three have short-lived tokens whose exp (1_700_010_000_000) is
        // already in the past relative to `now_ms`, PLUS a non-empty refresh token.
        let expired_jwt = fake_jwt(
            r#"{"email":"codex@example.com","exp":1700010000,"https://api.openai.com/auth":{"chatgpt_plan_type":"pro"}}"#,
        );
        fs::write(
            codex_dir.join("auth.json"),
            format!(
                r#"{{"auth_mode":"chatgpt","tokens":{{"id_token":"{expired_jwt}","access_token":"at-expired","refresh_token":"rt-codex-valid"}}}}"#
            ),
        )
        .expect("write codex auth");
        fs::write(
            claude_dir.join(".credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"at-expired","refreshToken":"rt-claude-valid","expiresAt":1700010000000,"subscriptionType":"max"}}"#,
        )
        .expect("write claude creds");
        fs::write(
            gemini_dir.join("google_accounts.json"),
            r#"{"active":"guser@gmail.com"}"#,
        )
        .expect("write gemini accounts");
        fs::write(
            gemini_dir.join("oauth_creds.json"),
            r#"{"access_token":"at-expired","refresh_token":"rt-gemini-valid","expiry_date":1700010000000}"#,
        )
        .expect("write gemini oauth");

        let provider_config = ProviderConfigService::new(&db_path);
        let acp_runtime = Arc::new(AcpRuntimeClient::new(provider_config.clone()));
        let manager = Arc::new(AgentManager::new(&db_path).expect("manager"));
        let auth_catalog = Arc::new(AgentAuthCatalogService::new(
            manager.clone(),
            provider_config.clone(),
        ));
        let auth_contexts = AgentAuthContextService::new(
            db_path.clone(),
            manager,
            acp_runtime,
            Arc::new(DisabledAcpTerminalHost),
            auth_catalog,
            provider_config.clone(),
        )
        .expect("auth_contexts");

        let codex = AgentId::parse("codex").expect("codex");
        let claude = AgentId::parse("claude").expect("claude");
        let gemini = AgentId::parse("gemini").expect("gemini");
        for agent_id in [&codex, &claude, &gemini] {
            provider_config
                .auto_register_discovered_builtin_agent(agent_id)
                .expect("register agent");
        }

        // Simulate existing v0.2.0 SQLite rows that ALREADY persisted the
        // short-lived `sign_in_expires_at_ms = 1_700_010_000_000` while Authenticated.
        let conn = open_database(&db_path).expect("open db");
        for (agent_id, method, plan) in [
            (&codex, "local_chatgpt_oauth", "ChatGPT Pro"),
            (&claude, "local_oauth", "Claude Max"),
            (&gemini, "local_google_oauth", "Google Account"),
        ] {
            let ctx = AgentAuthContextRepository::ensure_default(&conn, agent_id).expect("ctx");
            let seeded = AgentAuthContextRepository::apply_local_discovery(
                &conn,
                &ctx.id,
                ctx.revision,
                true,
                &vibex_db::AgentAuthContextMetadataUpdate {
                    account_kind: Some(vibex_core::AgentAccountKind::Subscription),
                    plan_label: Some(plan.to_string()),
                    sign_in_expires_at_ms: Some(1_700_010_000_000),
                    authenticated_via_method: Some(method.to_string()),
                    ..Default::default()
                },
            )
            .expect("seed v0.2.0 row")
            .expect("seeded row");
            assert_eq!(seeded.status, AgentAuthContextStatus::Authenticated);
            assert_eq!(seeded.sign_in_expires_at_ms, Some(1_700_010_000_000));
        }
        drop(conn);

        let env = test_host_env();
        let after_exp_ms = 1_700_020_000_000;
        let report = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            after_exp_ms,
        )
        .expect("reconcile past short-lived exp");

        assert!(
            report.expired_agents.is_empty(),
            "refreshable OAuth logins must not be demoted past short-lived token exp: {:?}",
            report.expired_agents
        );
        for agent_id in [&codex, &claude, &gemini] {
            assert!(
                report.metadata_updated_agents.contains(agent_id),
                "stale v0.2.0 sign_in_expires_at_ms should be cleared for {agent_id}"
            );
        }

        let contexts = auth_contexts.list().expect("list contexts");
        for agent_id in [&codex, &claude, &gemini] {
            let ctx = contexts
                .iter()
                .find(|ctx| ctx.agent_id == *agent_id)
                .expect("agent context");
            assert_eq!(ctx.status, AgentAuthContextStatus::Authenticated);
            assert_eq!(
                ctx.sign_in_expires_at_ms, None,
                "stale expiry should be cleared in SQLite for {agent_id}"
            );
        }

        // Subsequent self-check passes remain an idempotent no-op.
        let steady = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            after_exp_ms + 3_600_000,
        )
        .expect("steady reconcile");
        assert!(!steady.has_changes());
    }

    #[test]
    fn expires_non_refreshable_codex_id_token_without_refresh_token() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("vibex.db");
        let mut conn = open_database(&db_path).expect("open db");
        apply_migrations(&mut conn).expect("migrations");
        drop(conn);

        let home = dir.path().join("home");
        let codex_dir = home.join(".codex");
        fs::create_dir_all(&codex_dir).expect("codex dir");

        let jwt = fake_jwt(
            r#"{"email":"codex@example.com","exp":1700010000,"https://api.openai.com/auth":{"chatgpt_plan_type":"pro"}}"#,
        );
        fs::write(
            codex_dir.join("auth.json"),
            format!(r#"{{"auth_mode":"chatgpt","tokens":{{"id_token":"{jwt}"}}}}"#),
        )
        .expect("write non-refreshable codex auth");

        let provider_config = ProviderConfigService::new(&db_path);
        let acp_runtime = Arc::new(AcpRuntimeClient::new(provider_config.clone()));
        let manager = Arc::new(AgentManager::new(&db_path).expect("manager"));
        let auth_catalog = Arc::new(AgentAuthCatalogService::new(
            manager.clone(),
            provider_config.clone(),
        ));
        let auth_contexts = AgentAuthContextService::new(
            db_path.clone(),
            manager,
            acp_runtime,
            Arc::new(DisabledAcpTerminalHost),
            auth_catalog,
            provider_config.clone(),
        )
        .expect("auth_contexts");

        let codex = AgentId::parse("codex").expect("codex");
        provider_config
            .auto_register_discovered_builtin_agent(&codex)
            .expect("register codex");
        let env = test_host_env();

        let promoted = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            1_700_000_000_000,
        )
        .expect("promote codex");
        assert_eq!(promoted.promoted_agents, vec![codex.clone()]);
        assert!(promoted.expired_agents.is_empty());

        let expired = reconcile_agent_readiness_with_home(
            &db_path,
            &provider_config,
            &auth_contexts,
            &home,
            &env,
            1_700_020_000_000,
        )
        .expect("expire codex");
        assert_eq!(expired.expired_agents, vec![codex.clone()]);
        let ctx = auth_contexts
            .list()
            .expect("list")
            .into_iter()
            .find(|ctx| ctx.agent_id == codex)
            .expect("codex context");
        assert_eq!(ctx.status, AgentAuthContextStatus::AuthenticationRequired);
    }
}
