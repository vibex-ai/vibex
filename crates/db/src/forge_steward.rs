//! Persistence for Bot repository access grants (L2), unique repository steward
//! bindings (L3), incremental event polling cursors, and automation run audit logs
//! (schema migration 102).

use crate::CachedConnectionExt as _;
use rusqlite::{Connection, OptionalExtension, Row, params};
use vibex_core::{
    AutomationRuleMode, BotForgeRepoGrant, BotId, BotItemId, ForgeAutomationPolicyDecision,
    ForgeAutomationRun, ForgeAutomationRunStatus, ForgeEventCursor, ForgeGitHubAppProfile,
    ForgeKind, ForgePrReviewCacheEntry, ForgeRepoAccessLevel, ForgeRepoRef, ForgeStewardWorkflow,
    ProjectId, ProviderSecretBackend, RepoActorTrust, RepoAutomationPolicy, RepoEventStreamKind,
    RepoStewardBinding, ReviewStrictness, StewardAuthIdentity, StewardRevokeAction,
    StewardWorkflowStage, VibexError, VibexResult, VibexSessionId, WorkspaceId, unix_timestamp_ms,
};

use crate::{AppliedMigrations, enum_from_db_sql, enum_to_db, parse_id_sql, storage_err};

const FORGE_STEWARD_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS forge_bot_repo_grants (
    bot_id TEXT NOT NULL,
    repo_key TEXT NOT NULL,
    access_level TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (bot_id, repo_key)
);

CREATE INDEX IF NOT EXISTS idx_forge_bot_repo_grants_repo
    ON forge_bot_repo_grants(repo_key);

CREATE TABLE IF NOT EXISTS forge_repo_steward_bindings (
    repo_key TEXT PRIMARY KEY,
    forge_kind TEXT NOT NULL DEFAULT 'github',
    host TEXT NOT NULL,
    owner TEXT NOT NULL,
    repo_name TEXT NOT NULL,
    remote_name TEXT NOT NULL DEFAULT 'origin',
    primary_project_id TEXT NULL,
    primary_workspace_id TEXT NULL,
    account_login TEXT NULL,
    bot_id TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    policy_json TEXT NOT NULL,
    poll_interval_secs INTEGER NOT NULL DEFAULT 120,
    daily_budget_micro_usd INTEGER NULL,
    max_concurrent_workers INTEGER NOT NULL DEFAULT 2,
    webhook_secret_ref TEXT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_forge_repo_steward_bot
    ON forge_repo_steward_bindings(bot_id, enabled);

CREATE TABLE IF NOT EXISTS forge_event_cursors (
    repo_key TEXT NOT NULL,
    stream_kind TEXT NOT NULL,
    last_updated_at_ms INTEGER NOT NULL,
    last_etag TEXT NULL,
    last_seen_ids_json TEXT NOT NULL DEFAULT '[]',
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (repo_key, stream_kind)
);

CREATE TABLE IF NOT EXISTS forge_automation_runs (
    id TEXT PRIMARY KEY,
    repo_key TEXT NOT NULL,
    bot_id TEXT NOT NULL,
    event_kind TEXT NOT NULL,
    entity_kind TEXT NOT NULL,
    entity_ref TEXT NOT NULL,
    dedup_digest TEXT NOT NULL UNIQUE,
    actor_login TEXT NULL,
    actor_trust TEXT NOT NULL,
    policy_decision TEXT NOT NULL,
    status TEXT NOT NULL,
    summary TEXT NULL,
    linked_bot_item_id TEXT NULL,
    linked_session_id TEXT NULL,
    linked_offer_id TEXT NULL,
    tokens_used INTEGER NOT NULL DEFAULT 0,
    estimated_cost_micro_usd INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_forge_automation_runs_repo_time
    ON forge_automation_runs(repo_key, created_at_ms DESC);
"#;

const FORGE_STEWARD_WORKFLOWS_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS forge_pr_review_cache (
    repo_key TEXT NOT NULL,
    pr_number INTEGER NOT NULL,
    head_sha TEXT NOT NULL,
    strictness TEXT NOT NULL,
    summary TEXT NOT NULL,
    findings_count INTEGER NOT NULL DEFAULT 0,
    used_model TEXT NULL,
    publish_mode TEXT NOT NULL,
    changed_files_json TEXT NOT NULL DEFAULT '[]',
    reviewed_at_ms INTEGER NOT NULL,
    PRIMARY KEY (repo_key, pr_number, head_sha, strictness)
);

CREATE TABLE IF NOT EXISTS forge_steward_workflows (
    id TEXT PRIMARY KEY,
    repo_key TEXT NOT NULL,
    bot_id TEXT NOT NULL,
    issue_number INTEGER NULL,
    pr_number INTEGER NULL,
    branch_name TEXT NULL,
    head_sha TEXT NULL,
    worker_session_id TEXT NULL,
    worktree_path TEXT NULL,
    bot_item_id TEXT NULL,
    stage TEXT NOT NULL,
    ci_retry_count INTEGER NOT NULL DEFAULT 0,
    review_retry_count INTEGER NOT NULL DEFAULT 0,
    conflict_retry_count INTEGER NOT NULL DEFAULT 0,
    last_feedback_digest TEXT NULL,
    approval_offer_id TEXT NULL,
    last_summary TEXT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_forge_steward_workflows_repo_issue
    ON forge_steward_workflows(repo_key, issue_number);

CREATE INDEX IF NOT EXISTS idx_forge_steward_workflows_repo_pr
    ON forge_steward_workflows(repo_key, pr_number);

CREATE INDEX IF NOT EXISTS idx_forge_steward_workflows_repo_stage
    ON forge_steward_workflows(repo_key, stage, updated_at_ms DESC);
"#;

pub(crate) fn apply_forge_repo_steward(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 102;
    const NAME: &str = "forge_repo_steward";

    if migrations.contains(VERSION) {
        return Ok(());
    }

    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start forge repo steward migration transaction",
    ))?;

    tx.execute_batch(FORGE_STEWARD_SCHEMA_SQL)
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to create forge repo steward tables",
        ))?;

    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record forge repo steward migration",
    ))?;

    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit forge repo steward migration",
    ))?;

    migrations.record(VERSION, NAME);
    Ok(())
}

pub(crate) fn apply_forge_steward_workflows_and_review_cache(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 104;
    const NAME: &str = "forge_steward_workflows_and_review_cache";

    if migrations.contains(VERSION) {
        return Ok(());
    }

    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start forge steward workflows migration transaction",
    ))?;

    tx.execute_batch(FORGE_STEWARD_WORKFLOWS_SCHEMA_SQL)
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to create forge steward workflow and review cache tables",
        ))?;

    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record forge steward workflows migration",
    ))?;

    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit forge steward workflows migration",
    ))?;

    migrations.record(VERSION, NAME);
    Ok(())
}

const FORGE_GITHUB_APP_IDENTITY_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS forge_github_app_profiles (
    id TEXT PRIMARY KEY,
    host TEXT NOT NULL,
    app_id INTEGER NOT NULL,
    app_slug TEXT NOT NULL,
    bot_login TEXT NOT NULL,
    bot_user_id INTEGER NULL,
    private_key_secret_ref TEXT NOT NULL,
    secret_backend TEXT NOT NULL DEFAULT 'os_keychain',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE (host, app_id)
);

CREATE INDEX IF NOT EXISTS idx_forge_github_app_profiles_host
    ON forge_github_app_profiles(host, updated_at_ms DESC);
"#;

pub(crate) fn apply_forge_github_app_identity(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 113;
    const NAME: &str = "forge_github_app_identity";

    if migrations.contains(VERSION) {
        return Ok(());
    }

    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start forge github app identity migration transaction",
    ))?;

    tx.execute_batch(FORGE_GITHUB_APP_IDENTITY_SCHEMA_SQL)
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to create forge github app profiles table",
        ))?;

    let col_exists: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('forge_repo_steward_bindings') WHERE name = 'auth_identity_json'",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if col_exists == 0 {
        tx.execute_batch(
            "ALTER TABLE forge_repo_steward_bindings ADD COLUMN auth_identity_json TEXT NULL;",
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add auth_identity_json column to forge_repo_steward_bindings",
        ))?;
    }

    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record forge github app identity migration",
    ))?;

    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit forge github app identity migration",
    ))?;

    migrations.record(VERSION, NAME);
    Ok(())
}

/// Repository for Bot repository grants (L2), primary steward bindings (L3),
/// incremental event cursors, automation run audit logs, AI PR review cache,
/// and M5 steward workflow state machines.
pub struct ForgeStewardRepository;

impl ForgeStewardRepository {
    // -----------------------------------------------------------------------
    // L2: Bot Repository Grants
    // -----------------------------------------------------------------------

    pub fn upsert_bot_repo_grant(
        conn: &Connection,
        bot_id: &BotId,
        repo_key: &str,
        access_level: ForgeRepoAccessLevel,
    ) -> VibexResult<BotForgeRepoGrant> {
        let now = unix_timestamp_ms();
        let normalized_key = normalize_repo_key(repo_key);
        let access_str = enum_to_db(&access_level)?;

        conn.execute_cached(
            "INSERT INTO forge_bot_repo_grants (
                bot_id, repo_key, access_level, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT(bot_id, repo_key) DO UPDATE SET
                access_level = excluded.access_level,
                updated_at_ms = excluded.updated_at_ms",
            params![bot_id.as_str(), normalized_key, access_str, now],
        )
        .map_err(storage_err(
            "forge_bot_repo_grant_upsert_failed",
            "failed to upsert bot repo access grant",
        ))?;

        Self::get_bot_repo_grant(conn, bot_id, &normalized_key)?.ok_or_else(|| {
            VibexError::storage(
                "forge_bot_repo_grant_missing",
                "bot repo access grant missing after upsert",
            )
        })
    }

    pub fn get_bot_repo_grant(
        conn: &Connection,
        bot_id: &BotId,
        repo_key: &str,
    ) -> VibexResult<Option<BotForgeRepoGrant>> {
        let normalized_key = normalize_repo_key(repo_key);
        conn.query_row_cached(
            "SELECT bot_id, repo_key, access_level, created_at_ms, updated_at_ms
             FROM forge_bot_repo_grants
             WHERE bot_id = ?1 AND repo_key = ?2",
            params![bot_id.as_str(), normalized_key],
            map_bot_repo_grant_row,
        )
        .optional()
        .map_err(storage_err(
            "forge_bot_repo_grant_get_failed",
            "failed to query bot repo access grant",
        ))
    }

    pub fn list_bot_repo_grants(
        conn: &Connection,
        bot_id: Option<&BotId>,
    ) -> VibexResult<Vec<BotForgeRepoGrant>> {
        let mut out = Vec::new();
        if let Some(bot_id) = bot_id {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT bot_id, repo_key, access_level, created_at_ms, updated_at_ms
                     FROM forge_bot_repo_grants
                     WHERE bot_id = ?1
                     ORDER BY updated_at_ms DESC",
                )
                .map_err(storage_err(
                    "forge_bot_repo_grant_list_failed",
                    "failed to prepare bot repo grant query",
                ))?;
            let rows = stmt
                .query_map(params![bot_id.as_str()], map_bot_repo_grant_row)
                .map_err(storage_err(
                    "forge_bot_repo_grant_list_failed",
                    "failed to list bot repo grants",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "forge_bot_repo_grant_list_failed",
                    "failed to decode bot repo grant row",
                ))?);
            }
        } else {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT bot_id, repo_key, access_level, created_at_ms, updated_at_ms
                     FROM forge_bot_repo_grants
                     ORDER BY updated_at_ms DESC",
                )
                .map_err(storage_err(
                    "forge_bot_repo_grant_list_failed",
                    "failed to prepare bot repo grant query",
                ))?;
            let rows = stmt
                .query_map([], map_bot_repo_grant_row)
                .map_err(storage_err(
                    "forge_bot_repo_grant_list_failed",
                    "failed to list bot repo grants",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "forge_bot_repo_grant_list_failed",
                    "failed to decode bot repo grant row",
                ))?);
            }
        }
        Ok(out)
    }

    pub fn delete_bot_repo_grant(
        conn: &Connection,
        bot_id: &BotId,
        repo_key: &str,
    ) -> VibexResult<bool> {
        let normalized_key = normalize_repo_key(repo_key);
        let changed = conn
            .execute_cached(
                "DELETE FROM forge_bot_repo_grants WHERE bot_id = ?1 AND repo_key = ?2",
                params![bot_id.as_str(), normalized_key],
            )
            .map_err(storage_err(
                "forge_bot_repo_grant_delete_failed",
                "failed to delete bot repo access grant",
            ))?;
        Ok(changed > 0)
    }

    // -----------------------------------------------------------------------
    // L3: Primary Repository Steward Bindings (1 repo -> 1 primary Bot)
    // -----------------------------------------------------------------------

    /// Upserts the unique primary steward binding for `binding.repo_key` and
    /// returns the previous primary steward `BotId` when ownership transferred.
    pub fn upsert_steward_binding(
        conn: &Connection,
        binding: &RepoStewardBinding,
    ) -> VibexResult<(RepoStewardBinding, Option<BotId>)> {
        let normalized_key = normalize_repo_key(&binding.repo_key);
        let previous = Self::get_steward_binding(conn, &normalized_key)?
            .map(|b| b.bot_id)
            .filter(|prev| prev != &binding.bot_id);

        let now = unix_timestamp_ms();
        let kind_str = enum_to_db(&binding.repo.kind)?;
        let policy_json = serde_json::to_string(&binding.policy).map_err(|e| {
            VibexError::storage("forge_steward_policy_encode_failed", e.to_string())
        })?;
        let auth_identity_json = match &binding.auth_identity {
            StewardAuthIdentity::InheritedCli => None,
            identity => Some(serde_json::to_string(identity).map_err(|e| {
                VibexError::storage("forge_steward_auth_identity_encode_failed", e.to_string())
            })?),
        };
        let poll_interval = i64::from(binding.poll_interval_secs.max(15));
        let max_workers = i64::from(binding.max_concurrent_workers.max(1));
        let daily_budget = binding.daily_budget_micro_usd.map(|v| v as i64);

        conn.execute_cached(
            "INSERT INTO forge_repo_steward_bindings (
                repo_key, forge_kind, host, owner, repo_name, remote_name,
                primary_project_id, primary_workspace_id, account_login,
                auth_identity_json,
                bot_id, enabled, policy_json, poll_interval_secs,
                daily_budget_micro_usd, max_concurrent_workers,
                webhook_secret_ref, created_at_ms, updated_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9,
                ?10,
                ?11, ?12, ?13, ?14,
                ?15, ?16,
                ?17, ?18, ?19
             )
             ON CONFLICT(repo_key) DO UPDATE SET
                forge_kind = excluded.forge_kind,
                host = excluded.host,
                owner = excluded.owner,
                repo_name = excluded.repo_name,
                remote_name = excluded.remote_name,
                primary_project_id = excluded.primary_project_id,
                primary_workspace_id = excluded.primary_workspace_id,
                account_login = excluded.account_login,
                auth_identity_json = excluded.auth_identity_json,
                bot_id = excluded.bot_id,
                enabled = excluded.enabled,
                policy_json = excluded.policy_json,
                poll_interval_secs = excluded.poll_interval_secs,
                daily_budget_micro_usd = excluded.daily_budget_micro_usd,
                max_concurrent_workers = excluded.max_concurrent_workers,
                webhook_secret_ref = excluded.webhook_secret_ref,
                updated_at_ms = excluded.updated_at_ms",
            params![
                normalized_key,
                kind_str,
                binding.repo.host,
                binding.repo.owner,
                binding.repo.name,
                binding.repo.remote_name,
                binding.primary_project_id.as_ref().map(|id| id.as_str()),
                binding.primary_workspace_id.as_ref().map(|id| id.as_str()),
                binding.account_login,
                auth_identity_json,
                binding.bot_id.as_str(),
                if binding.enabled { 1_i64 } else { 0_i64 },
                policy_json,
                poll_interval,
                daily_budget,
                max_workers,
                binding.webhook_secret_ref,
                if binding.created_at_ms > 0 {
                    binding.created_at_ms
                } else {
                    now
                },
                now,
            ],
        )
        .map_err(storage_err(
            "forge_steward_upsert_failed",
            "failed to upsert repository steward binding",
        ))?;

        let saved = Self::get_steward_binding(conn, &normalized_key)?.ok_or_else(|| {
            VibexError::storage(
                "forge_steward_missing",
                "repository steward binding missing after upsert",
            )
        })?;
        Ok((saved, previous))
    }

    pub fn get_steward_binding(
        conn: &Connection,
        repo_key: &str,
    ) -> VibexResult<Option<RepoStewardBinding>> {
        let normalized_key = normalize_repo_key(repo_key);
        conn.query_row_cached(
            "SELECT repo_key, forge_kind, host, owner, repo_name, remote_name,
                    primary_project_id, primary_workspace_id, account_login,
                    auth_identity_json,
                    bot_id, enabled, policy_json, poll_interval_secs,
                    daily_budget_micro_usd, max_concurrent_workers,
                    webhook_secret_ref, created_at_ms, updated_at_ms
             FROM forge_repo_steward_bindings
             WHERE repo_key = ?1",
            params![normalized_key],
            map_steward_binding_row,
        )
        .optional()
        .map_err(storage_err(
            "forge_steward_get_failed",
            "failed to load repository steward binding",
        ))
    }

    pub fn list_steward_bindings(
        conn: &Connection,
        enabled_only: bool,
    ) -> VibexResult<Vec<RepoStewardBinding>> {
        let sql = if enabled_only {
            "SELECT repo_key, forge_kind, host, owner, repo_name, remote_name,
                    primary_project_id, primary_workspace_id, account_login,
                    auth_identity_json,
                    bot_id, enabled, policy_json, poll_interval_secs,
                    daily_budget_micro_usd, max_concurrent_workers,
                    webhook_secret_ref, created_at_ms, updated_at_ms
             FROM forge_repo_steward_bindings
             WHERE enabled = 1
             ORDER BY updated_at_ms DESC"
        } else {
            "SELECT repo_key, forge_kind, host, owner, repo_name, remote_name,
                    primary_project_id, primary_workspace_id, account_login,
                    auth_identity_json,
                    bot_id, enabled, policy_json, poll_interval_secs,
                    daily_budget_micro_usd, max_concurrent_workers,
                    webhook_secret_ref, created_at_ms, updated_at_ms
             FROM forge_repo_steward_bindings
             ORDER BY updated_at_ms DESC"
        };
        let mut stmt = conn.prepare_cached(sql).map_err(storage_err(
            "forge_steward_list_failed",
            "failed to prepare repository steward list query",
        ))?;
        let rows = stmt
            .query_map([], map_steward_binding_row)
            .map_err(storage_err(
                "forge_steward_list_failed",
                "failed to query repository steward bindings",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "forge_steward_list_failed",
                "failed to decode repository steward binding row",
            ))?);
        }
        Ok(out)
    }

    pub fn list_stewards_for_bot(
        conn: &Connection,
        bot_id: &BotId,
    ) -> VibexResult<Vec<RepoStewardBinding>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT repo_key, forge_kind, host, owner, repo_name, remote_name,
                        primary_project_id, primary_workspace_id, account_login,
                        auth_identity_json,
                        bot_id, enabled, policy_json, poll_interval_secs,
                        daily_budget_micro_usd, max_concurrent_workers,
                        webhook_secret_ref, created_at_ms, updated_at_ms
                 FROM forge_repo_steward_bindings
                 WHERE bot_id = ?1
                 ORDER BY updated_at_ms DESC",
            )
            .map_err(storage_err(
                "forge_steward_list_bot_failed",
                "failed to prepare bot steward list query",
            ))?;
        let rows = stmt
            .query_map(params![bot_id.as_str()], map_steward_binding_row)
            .map_err(storage_err(
                "forge_steward_list_bot_failed",
                "failed to query steward bindings for bot",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "forge_steward_list_bot_failed",
                "failed to decode bot steward binding row",
            ))?);
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // GitHub App Identity Profiles (metadata only; PEM stored in secret store)
    // -----------------------------------------------------------------------

    pub fn upsert_github_app_profile(
        conn: &Connection,
        profile: &ForgeGitHubAppProfile,
    ) -> VibexResult<ForgeGitHubAppProfile> {
        let now = unix_timestamp_ms();
        let host = profile.host.trim().to_ascii_lowercase();
        let backend_str = enum_to_db(&profile.secret_backend)?;
        let app_id_i = i64::try_from(profile.app_id).map_err(|_| {
            VibexError::validation("forge_github_app_id_invalid", "GitHub App ID out of range")
        })?;
        let bot_user_id_i = profile.bot_user_id.and_then(|id| i64::try_from(id).ok());

        conn.execute_cached(
            "INSERT INTO forge_github_app_profiles (
                id, host, app_id, app_slug, bot_login, bot_user_id,
                private_key_secret_ref, secret_backend, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(host, app_id) DO UPDATE SET
                app_slug = excluded.app_slug,
                bot_login = excluded.bot_login,
                bot_user_id = COALESCE(excluded.bot_user_id, forge_github_app_profiles.bot_user_id),
                private_key_secret_ref = excluded.private_key_secret_ref,
                secret_backend = excluded.secret_backend,
                updated_at_ms = excluded.updated_at_ms",
            params![
                profile.id,
                host,
                app_id_i,
                profile.app_slug.trim(),
                profile.bot_login.trim(),
                bot_user_id_i,
                profile.private_key_secret_ref.trim(),
                backend_str,
                if profile.created_at_ms > 0 {
                    profile.created_at_ms
                } else {
                    now
                },
                now,
            ],
        )
        .map_err(storage_err(
            "forge_github_app_profile_upsert_failed",
            "failed to upsert GitHub App profile",
        ))?;

        Self::get_github_app_profile_by_app_id(conn, &host, profile.app_id)?.ok_or_else(|| {
            VibexError::storage(
                "forge_github_app_profile_missing",
                "GitHub App profile missing after upsert",
            )
        })
    }

    pub fn get_github_app_profile(
        conn: &Connection,
        profile_id: &str,
    ) -> VibexResult<Option<ForgeGitHubAppProfile>> {
        conn.query_row_cached(
            "SELECT id, host, app_id, app_slug, bot_login, bot_user_id,
                    private_key_secret_ref, secret_backend, created_at_ms, updated_at_ms
             FROM forge_github_app_profiles
             WHERE id = ?1",
            params![profile_id.trim()],
            map_github_app_profile_row,
        )
        .optional()
        .map_err(storage_err(
            "forge_github_app_profile_get_failed",
            "failed to load GitHub App profile",
        ))
    }

    pub fn get_github_app_profile_by_app_id(
        conn: &Connection,
        host: &str,
        app_id: u64,
    ) -> VibexResult<Option<ForgeGitHubAppProfile>> {
        let host = host.trim().to_ascii_lowercase();
        let Ok(app_id_i) = i64::try_from(app_id) else {
            return Ok(None);
        };
        conn.query_row_cached(
            "SELECT id, host, app_id, app_slug, bot_login, bot_user_id,
                    private_key_secret_ref, secret_backend, created_at_ms, updated_at_ms
             FROM forge_github_app_profiles
             WHERE host = ?1 AND app_id = ?2",
            params![host, app_id_i],
            map_github_app_profile_row,
        )
        .optional()
        .map_err(storage_err(
            "forge_github_app_profile_get_failed",
            "failed to load GitHub App profile by host and app_id",
        ))
    }

    pub fn list_github_app_profiles(conn: &Connection) -> VibexResult<Vec<ForgeGitHubAppProfile>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, host, app_id, app_slug, bot_login, bot_user_id,
                        private_key_secret_ref, secret_backend, created_at_ms, updated_at_ms
                 FROM forge_github_app_profiles
                 ORDER BY updated_at_ms DESC, app_slug ASC",
            )
            .map_err(storage_err(
                "forge_github_app_profile_list_failed",
                "failed to prepare GitHub App profile list query",
            ))?;
        let rows = stmt
            .query_map([], map_github_app_profile_row)
            .map_err(storage_err(
                "forge_github_app_profile_list_failed",
                "failed to query GitHub App profiles",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "forge_github_app_profile_list_failed",
                "failed to decode GitHub App profile row",
            ))?);
        }
        Ok(out)
    }

    /// Deletes a GitHub App profile and safely reverts any Repo Steward bindings
    /// referencing it back to `StewardAuthIdentity::InheritedCli`.
    pub fn delete_github_app_profile(
        conn: &Connection,
        profile_id: &str,
    ) -> VibexResult<Option<ForgeGitHubAppProfile>> {
        let trimmed = profile_id.trim();
        let existing = Self::get_github_app_profile(conn, trimmed)?;
        let Some(profile) = existing else {
            return Ok(None);
        };
        let now = unix_timestamp_ms();
        let bindings = Self::list_steward_bindings(conn, false)?;
        for binding in bindings {
            if binding.auth_identity.app_profile_id() == Some(trimmed) {
                conn.execute_cached(
                    "UPDATE forge_repo_steward_bindings
                     SET auth_identity_json = NULL, updated_at_ms = ?2
                     WHERE repo_key = ?1",
                    params![binding.repo_key, now],
                )
                .map_err(storage_err(
                    "forge_steward_reset_identity_failed",
                    "failed to revert steward binding after GitHub App deletion",
                ))?;
            }
        }
        conn.execute_cached(
            "DELETE FROM forge_github_app_profiles WHERE id = ?1",
            params![trimmed],
        )
        .map_err(storage_err(
            "forge_github_app_profile_delete_failed",
            "failed to delete GitHub App profile",
        ))?;
        Ok(Some(profile))
    }

    pub fn set_steward_enabled(
        conn: &Connection,
        repo_key: &str,
        enabled: bool,
    ) -> VibexResult<Option<RepoStewardBinding>> {
        let normalized_key = normalize_repo_key(repo_key);
        let changed = conn
            .execute_cached(
                "UPDATE forge_repo_steward_bindings
                 SET enabled = ?2, updated_at_ms = ?3
                 WHERE repo_key = ?1",
                params![
                    normalized_key,
                    if enabled { 1_i64 } else { 0_i64 },
                    unix_timestamp_ms()
                ],
            )
            .map_err(storage_err(
                "forge_steward_toggle_failed",
                "failed to toggle repository steward binding",
            ))?;
        if changed == 0 {
            return Ok(None);
        }
        Self::get_steward_binding(conn, &normalized_key)
    }

    pub fn unbind_steward(conn: &Connection, repo_key: &str) -> VibexResult<bool> {
        let normalized_key = normalize_repo_key(repo_key);
        let changed = conn
            .execute_cached(
                "DELETE FROM forge_repo_steward_bindings WHERE repo_key = ?1",
                params![normalized_key],
            )
            .map_err(storage_err(
                "forge_steward_delete_failed",
                "failed to unbind repository steward",
            ))?;
        Ok(changed > 0)
    }

    /// Removes all L3 repository steward bindings and L2 repository access
    /// grants referencing `bot_id`. Called when a Bot is deleted so repositories
    /// never retain orphaned steward rows pointing to nonexistent Bots.
    pub fn delete_all_for_bot(conn: &Connection, bot_id: &BotId) -> VibexResult<(usize, usize)> {
        let stewards_deleted = conn
            .execute_cached(
                "DELETE FROM forge_repo_steward_bindings WHERE bot_id = ?1",
                params![bot_id.as_str()],
            )
            .map_err(storage_err(
                "forge_steward_delete_for_bot_failed",
                "failed to delete repository steward bindings for bot",
            ))?;
        let grants_deleted = conn
            .execute_cached(
                "DELETE FROM forge_bot_repo_grants WHERE bot_id = ?1",
                params![bot_id.as_str()],
            )
            .map_err(storage_err(
                "forge_bot_repo_grant_delete_for_bot_failed",
                "failed to delete repository access grants for bot",
            ))?;
        Ok((stewards_deleted, grants_deleted))
    }

    /// Prunes any orphaned L3 repository steward bindings and L2 repository
    /// grants whose `bot_id` no longer exists in `bots`.
    pub fn prune_orphaned_bot_records(conn: &Connection) -> VibexResult<(usize, usize)> {
        let stewards_pruned = conn
            .execute_cached(
                "DELETE FROM forge_repo_steward_bindings
                 WHERE NOT EXISTS (
                     SELECT 1 FROM bots WHERE bots.id = forge_repo_steward_bindings.bot_id
                 )",
                [],
            )
            .map_err(storage_err(
                "forge_steward_prune_orphaned_failed",
                "failed to prune orphaned repository steward bindings",
            ))?;
        let grants_pruned = conn
            .execute_cached(
                "DELETE FROM forge_bot_repo_grants
                 WHERE NOT EXISTS (
                     SELECT 1 FROM bots WHERE bots.id = forge_bot_repo_grants.bot_id
                 )",
                [],
            )
            .map_err(storage_err(
                "forge_bot_repo_grant_prune_orphaned_failed",
                "failed to prune orphaned repository access grants",
            ))?;
        Ok((stewards_pruned, grants_pruned))
    }

    /// Reverse-linkage handler invoked when a local `ProjectId` is removed from
    /// a Bot's `allowed_project_ids`: pauses, downgrades to remote-only, or
    /// unbinds steward bindings anchored to `(bot_id, project_id)`.
    pub fn apply_project_revocation_to_stewards(
        conn: &Connection,
        bot_id: &BotId,
        revoked_project_id: &ProjectId,
        action: StewardRevokeAction,
    ) -> VibexResult<Vec<String>> {
        let affected: Vec<RepoStewardBinding> = Self::list_stewards_for_bot(conn, bot_id)?
            .into_iter()
            .filter(|b| b.primary_project_id.as_ref() == Some(revoked_project_id))
            .collect();

        let mut touched_repos = Vec::with_capacity(affected.len());
        let now = unix_timestamp_ms();
        for mut binding in affected {
            touched_repos.push(binding.repo_key.clone());
            match action {
                StewardRevokeAction::PauseSteward => {
                    conn.execute_cached(
                        "UPDATE forge_repo_steward_bindings
                         SET enabled = 0, primary_project_id = NULL, primary_workspace_id = NULL, updated_at_ms = ?2
                         WHERE repo_key = ?1",
                        params![binding.repo_key, now],
                    )
                    .map_err(storage_err(
                        "forge_steward_revoke_pause_failed",
                        "failed to pause steward on project revocation",
                    ))?;
                }
                StewardRevokeAction::KeepRemoteOnly => {
                    binding.policy.downgrade_to_remote_only();
                    let policy_json = serde_json::to_string(&binding.policy).map_err(|e| {
                        VibexError::storage("forge_steward_policy_encode_failed", e.to_string())
                    })?;
                    conn.execute_cached(
                        "UPDATE forge_repo_steward_bindings
                         SET primary_project_id = NULL, primary_workspace_id = NULL, policy_json = ?2, updated_at_ms = ?3
                         WHERE repo_key = ?1",
                        params![binding.repo_key, policy_json, now],
                    )
                    .map_err(storage_err(
                        "forge_steward_revoke_downgrade_failed",
                        "failed to downgrade steward to remote-only mode",
                    ))?;
                }
                StewardRevokeAction::UnbindSteward => {
                    Self::unbind_steward(conn, &binding.repo_key)?;
                }
            }
        }
        Ok(touched_repos)
    }

    // -----------------------------------------------------------------------
    // Event Cursors
    // -----------------------------------------------------------------------

    pub fn get_event_cursor(
        conn: &Connection,
        repo_key: &str,
        stream_kind: RepoEventStreamKind,
    ) -> VibexResult<Option<ForgeEventCursor>> {
        let normalized_key = normalize_repo_key(repo_key);
        let stream_str = enum_to_db(&stream_kind)?;
        conn.query_row_cached(
            "SELECT repo_key, stream_kind, last_updated_at_ms, last_etag, last_seen_ids_json, updated_at_ms
             FROM forge_event_cursors
             WHERE repo_key = ?1 AND stream_kind = ?2",
            params![normalized_key, stream_str],
            map_event_cursor_row,
        )
        .optional()
        .map_err(storage_err(
            "forge_event_cursor_get_failed",
            "failed to query forge event cursor",
        ))
    }

    pub fn upsert_event_cursor(
        conn: &Connection,
        cursor: &ForgeEventCursor,
    ) -> VibexResult<ForgeEventCursor> {
        let normalized_key = normalize_repo_key(&cursor.repo_key);
        let stream_str = enum_to_db(&cursor.stream_kind)?;
        let seen_json = serde_json::to_string(&cursor.last_seen_ids)
            .map_err(|e| VibexError::storage("forge_event_cursor_encode_failed", e.to_string()))?;
        let now = unix_timestamp_ms();

        conn.execute_cached(
            "INSERT INTO forge_event_cursors (
                repo_key, stream_kind, last_updated_at_ms, last_etag, last_seen_ids_json, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(repo_key, stream_kind) DO UPDATE SET
                last_updated_at_ms = excluded.last_updated_at_ms,
                last_etag = excluded.last_etag,
                last_seen_ids_json = excluded.last_seen_ids_json,
                updated_at_ms = excluded.updated_at_ms",
            params![
                normalized_key,
                stream_str,
                cursor.last_updated_at_ms,
                cursor.last_etag,
                seen_json,
                now,
            ],
        )
        .map_err(storage_err(
            "forge_event_cursor_upsert_failed",
            "failed to upsert forge event cursor",
        ))?;

        Self::get_event_cursor(conn, &normalized_key, cursor.stream_kind)?.ok_or_else(|| {
            VibexError::storage(
                "forge_event_cursor_missing",
                "forge event cursor missing after upsert",
            )
        })
    }

    // -----------------------------------------------------------------------
    // Automation Runs Audit Log & Idempotent Dedup
    // -----------------------------------------------------------------------

    /// Atomically inserts a new automation run keyed by `run.dedup_digest`.
    /// Returns `Ok(true)` if inserted (caller owns execution), or `Ok(false)`
    /// when an identical `dedup_digest` was already recorded.
    pub fn try_insert_automation_run(
        conn: &Connection,
        run: &ForgeAutomationRun,
    ) -> VibexResult<bool> {
        let normalized_key = normalize_repo_key(&run.repo_key);
        let trust_str = enum_to_db(&run.actor_trust)?;
        let decision_str = enum_to_db(&run.policy_decision)?;
        let status_str = enum_to_db(&run.status)?;

        let inserted = conn
            .execute_cached(
                "INSERT OR IGNORE INTO forge_automation_runs (
                    id, repo_key, bot_id, event_kind, entity_kind, entity_ref,
                    dedup_digest, actor_login, actor_trust, policy_decision,
                    status, summary, linked_bot_item_id, linked_session_id,
                    linked_offer_id, tokens_used, estimated_cost_micro_usd,
                    created_at_ms, updated_at_ms
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6,
                    ?7, ?8, ?9, ?10,
                    ?11, ?12, ?13, ?14,
                    ?15, ?16, ?17,
                    ?18, ?19
                 )",
                params![
                    run.id,
                    normalized_key,
                    run.bot_id.as_str(),
                    run.event_kind,
                    run.entity_kind,
                    run.entity_ref,
                    run.dedup_digest,
                    run.actor_login,
                    trust_str,
                    decision_str,
                    status_str,
                    run.summary,
                    run.linked_bot_item_id.as_ref().map(|id| id.as_str()),
                    run.linked_session_id.as_ref().map(|id| id.as_str()),
                    run.linked_offer_id,
                    run.tokens_used as i64,
                    run.estimated_cost_micro_usd as i64,
                    run.created_at_ms,
                    run.updated_at_ms,
                ],
            )
            .map_err(storage_err(
                "forge_automation_run_insert_failed",
                "failed to insert forge automation run",
            ))?;
        Ok(inserted > 0)
    }

    pub fn update_automation_run_status(
        conn: &Connection,
        run_id: &str,
        status: ForgeAutomationRunStatus,
        summary: Option<&str>,
        linked_session_id: Option<&VibexSessionId>,
        linked_offer_id: Option<&str>,
    ) -> VibexResult<bool> {
        let status_str = enum_to_db(&status)?;
        let changed = conn
            .execute_cached(
                "UPDATE forge_automation_runs
                 SET status = ?2,
                     summary = COALESCE(?3, summary),
                     linked_session_id = COALESCE(?4, linked_session_id),
                     linked_offer_id = COALESCE(?5, linked_offer_id),
                     updated_at_ms = ?6
                 WHERE id = ?1",
                params![
                    run_id,
                    status_str,
                    summary,
                    linked_session_id.map(|id| id.as_str()),
                    linked_offer_id,
                    unix_timestamp_ms(),
                ],
            )
            .map_err(storage_err(
                "forge_automation_run_update_failed",
                "failed to update forge automation run status",
            ))?;
        Ok(changed > 0)
    }

    pub fn list_automation_runs(
        conn: &Connection,
        repo_key: Option<&str>,
        limit: u32,
    ) -> VibexResult<Vec<ForgeAutomationRun>> {
        let capped = i64::from(limit.clamp(1, 200));
        let mut out = Vec::new();
        if let Some(repo_key) = repo_key {
            let normalized = normalize_repo_key(repo_key);
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, repo_key, bot_id, event_kind, entity_kind, entity_ref,
                            dedup_digest, actor_login, actor_trust, policy_decision,
                            status, summary, linked_bot_item_id, linked_session_id,
                            linked_offer_id, tokens_used, estimated_cost_micro_usd,
                            created_at_ms, updated_at_ms
                     FROM forge_automation_runs
                     WHERE repo_key = ?1
                     ORDER BY created_at_ms DESC
                     LIMIT ?2",
                )
                .map_err(storage_err(
                    "forge_automation_run_list_failed",
                    "failed to prepare repo automation runs query",
                ))?;
            let rows = stmt
                .query_map(params![normalized, capped], map_automation_run_row)
                .map_err(storage_err(
                    "forge_automation_run_list_failed",
                    "failed to list repo automation runs",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "forge_automation_run_list_failed",
                    "failed to decode repo automation run row",
                ))?);
            }
        } else {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, repo_key, bot_id, event_kind, entity_kind, entity_ref,
                            dedup_digest, actor_login, actor_trust, policy_decision,
                            status, summary, linked_bot_item_id, linked_session_id,
                            linked_offer_id, tokens_used, estimated_cost_micro_usd,
                            created_at_ms, updated_at_ms
                     FROM forge_automation_runs
                     ORDER BY created_at_ms DESC
                     LIMIT ?1",
                )
                .map_err(storage_err(
                    "forge_automation_run_list_failed",
                    "failed to prepare automation runs query",
                ))?;
            let rows = stmt
                .query_map(params![capped], map_automation_run_row)
                .map_err(storage_err(
                    "forge_automation_run_list_failed",
                    "failed to list automation runs",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "forge_automation_run_list_failed",
                    "failed to decode automation run row",
                ))?);
            }
        }
        Ok(out)
    }

    pub fn sum_repo_cost_since_micro_usd(
        conn: &Connection,
        repo_key: &str,
        since_ms: i64,
    ) -> VibexResult<u64> {
        let normalized = normalize_repo_key(repo_key);
        let sum: i64 = conn
            .query_row_cached(
                "SELECT COALESCE(SUM(estimated_cost_micro_usd), 0)
                 FROM forge_automation_runs
                 WHERE repo_key = ?1 AND created_at_ms >= ?2",
                params![normalized, since_ms],
                |row| row.get(0),
            )
            .map_err(storage_err(
                "forge_automation_cost_sum_failed",
                "failed to sum repository automation cost",
            ))?;
        Ok(u64::try_from(sum).unwrap_or(0))
    }

    // -----------------------------------------------------------------------
    // M4: AI PR Review Cache (head_sha incremental dedup)
    // -----------------------------------------------------------------------

    pub fn get_pr_review_cache(
        conn: &Connection,
        repo_key: &str,
        pr_number: u64,
        head_sha: &str,
        strictness: ReviewStrictness,
    ) -> VibexResult<Option<ForgePrReviewCacheEntry>> {
        let normalized = normalize_repo_key(repo_key);
        let strictness_str = enum_to_db(&strictness)?;
        conn.query_row_cached(
            "SELECT repo_key, pr_number, head_sha, strictness, summary, findings_count,
                    used_model, publish_mode, changed_files_json, reviewed_at_ms
             FROM forge_pr_review_cache
             WHERE repo_key = ?1 AND pr_number = ?2 AND head_sha = ?3 AND strictness = ?4",
            params![
                normalized,
                pr_number as i64,
                head_sha.trim(),
                strictness_str
            ],
            map_pr_review_cache_row,
        )
        .optional()
        .map_err(storage_err(
            "forge_pr_review_cache_get_failed",
            "failed to query PR review cache entry",
        ))
    }

    pub fn upsert_pr_review_cache(
        conn: &Connection,
        entry: &ForgePrReviewCacheEntry,
    ) -> VibexResult<ForgePrReviewCacheEntry> {
        let normalized = normalize_repo_key(&entry.repo_key);
        let strictness_str = enum_to_db(&entry.strictness)?;
        let publish_str = enum_to_db(&entry.publish_mode)?;
        let changed_json = serde_json::to_string(&entry.changed_files).map_err(|e| {
            VibexError::storage("forge_pr_review_cache_encode_failed", e.to_string())
        })?;
        let reviewed_at = if entry.reviewed_at_ms > 0 {
            entry.reviewed_at_ms
        } else {
            unix_timestamp_ms()
        };

        conn.execute_cached(
            "INSERT INTO forge_pr_review_cache (
                repo_key, pr_number, head_sha, strictness, summary, findings_count,
                used_model, publish_mode, changed_files_json, reviewed_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(repo_key, pr_number, head_sha, strictness) DO UPDATE SET
                summary = excluded.summary,
                findings_count = excluded.findings_count,
                used_model = excluded.used_model,
                publish_mode = excluded.publish_mode,
                changed_files_json = excluded.changed_files_json,
                reviewed_at_ms = excluded.reviewed_at_ms",
            params![
                normalized,
                entry.pr_number as i64,
                entry.head_sha.trim(),
                strictness_str,
                entry.summary,
                i64::from(entry.findings_count),
                entry.used_model,
                publish_str,
                changed_json,
                reviewed_at,
            ],
        )
        .map_err(storage_err(
            "forge_pr_review_cache_upsert_failed",
            "failed to upsert PR review cache entry",
        ))?;

        Self::get_pr_review_cache(
            conn,
            &normalized,
            entry.pr_number,
            &entry.head_sha,
            entry.strictness,
        )?
        .ok_or_else(|| {
            VibexError::storage(
                "forge_pr_review_cache_missing",
                "PR review cache entry missing after upsert",
            )
        })
    }

    // -----------------------------------------------------------------------
    // M5: End-to-End Repo Steward Workflows
    // -----------------------------------------------------------------------

    pub fn upsert_workflow(
        conn: &Connection,
        workflow: &ForgeStewardWorkflow,
    ) -> VibexResult<ForgeStewardWorkflow> {
        let normalized = normalize_repo_key(&workflow.repo_key);
        let stage_str = enum_to_db(&workflow.stage)?;
        let now = unix_timestamp_ms();
        let created_at = if workflow.created_at_ms > 0 {
            workflow.created_at_ms
        } else {
            now
        };
        let updated_at = if workflow.updated_at_ms > 0 {
            workflow.updated_at_ms
        } else {
            now
        };

        conn.execute_cached(
            "INSERT INTO forge_steward_workflows (
                id, repo_key, bot_id, issue_number, pr_number, branch_name, head_sha,
                worker_session_id, worktree_path, bot_item_id, stage,
                ci_retry_count, review_retry_count, conflict_retry_count,
                last_feedback_digest, approval_offer_id, last_summary,
                created_at_ms, updated_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11,
                ?12, ?13, ?14,
                ?15, ?16, ?17,
                ?18, ?19
             )
             ON CONFLICT(id) DO UPDATE SET
                issue_number = excluded.issue_number,
                pr_number = excluded.pr_number,
                branch_name = excluded.branch_name,
                head_sha = excluded.head_sha,
                worker_session_id = excluded.worker_session_id,
                worktree_path = excluded.worktree_path,
                bot_item_id = excluded.bot_item_id,
                stage = excluded.stage,
                ci_retry_count = excluded.ci_retry_count,
                review_retry_count = excluded.review_retry_count,
                conflict_retry_count = excluded.conflict_retry_count,
                last_feedback_digest = excluded.last_feedback_digest,
                approval_offer_id = excluded.approval_offer_id,
                last_summary = excluded.last_summary,
                updated_at_ms = excluded.updated_at_ms",
            params![
                workflow.id,
                normalized,
                workflow.bot_id.as_str(),
                workflow.issue_number.map(|n| n as i64),
                workflow.pr_number.map(|n| n as i64),
                workflow.branch_name,
                workflow.head_sha,
                workflow.worker_session_id.as_ref().map(|s| s.as_str()),
                workflow.worktree_path,
                workflow.bot_item_id.as_ref().map(|i| i.as_str()),
                stage_str,
                i64::from(workflow.ci_retry_count),
                i64::from(workflow.review_retry_count),
                i64::from(workflow.conflict_retry_count),
                workflow.last_feedback_digest,
                workflow.approval_offer_id,
                workflow.last_summary,
                created_at,
                updated_at,
            ],
        )
        .map_err(storage_err(
            "forge_steward_workflow_upsert_failed",
            "failed to upsert steward workflow",
        ))?;

        Self::get_workflow(conn, &workflow.id)?.ok_or_else(|| {
            VibexError::storage(
                "forge_steward_workflow_missing",
                "steward workflow missing after upsert",
            )
        })
    }

    pub fn get_workflow(conn: &Connection, id: &str) -> VibexResult<Option<ForgeStewardWorkflow>> {
        conn.query_row_cached(
            "SELECT id, repo_key, bot_id, issue_number, pr_number, branch_name, head_sha,
                    worker_session_id, worktree_path, bot_item_id, stage,
                    ci_retry_count, review_retry_count, conflict_retry_count,
                    last_feedback_digest, approval_offer_id, last_summary,
                    created_at_ms, updated_at_ms
             FROM forge_steward_workflows
             WHERE id = ?1",
            params![id],
            map_steward_workflow_row,
        )
        .optional()
        .map_err(storage_err(
            "forge_steward_workflow_get_failed",
            "failed to load steward workflow",
        ))
    }

    pub fn find_workflow_by_issue(
        conn: &Connection,
        repo_key: &str,
        issue_number: u64,
    ) -> VibexResult<Option<ForgeStewardWorkflow>> {
        let normalized = normalize_repo_key(repo_key);
        conn.query_row_cached(
            "SELECT id, repo_key, bot_id, issue_number, pr_number, branch_name, head_sha,
                    worker_session_id, worktree_path, bot_item_id, stage,
                    ci_retry_count, review_retry_count, conflict_retry_count,
                    last_feedback_digest, approval_offer_id, last_summary,
                    created_at_ms, updated_at_ms
             FROM forge_steward_workflows
             WHERE repo_key = ?1 AND issue_number = ?2
             ORDER BY updated_at_ms DESC
             LIMIT 1",
            params![normalized, issue_number as i64],
            map_steward_workflow_row,
        )
        .optional()
        .map_err(storage_err(
            "forge_steward_workflow_find_issue_failed",
            "failed to find steward workflow by issue",
        ))
    }

    pub fn find_workflow_by_pr(
        conn: &Connection,
        repo_key: &str,
        pr_number: u64,
    ) -> VibexResult<Option<ForgeStewardWorkflow>> {
        let normalized = normalize_repo_key(repo_key);
        conn.query_row_cached(
            "SELECT id, repo_key, bot_id, issue_number, pr_number, branch_name, head_sha,
                    worker_session_id, worktree_path, bot_item_id, stage,
                    ci_retry_count, review_retry_count, conflict_retry_count,
                    last_feedback_digest, approval_offer_id, last_summary,
                    created_at_ms, updated_at_ms
             FROM forge_steward_workflows
             WHERE repo_key = ?1 AND pr_number = ?2
             ORDER BY updated_at_ms DESC
             LIMIT 1",
            params![normalized, pr_number as i64],
            map_steward_workflow_row,
        )
        .optional()
        .map_err(storage_err(
            "forge_steward_workflow_find_pr_failed",
            "failed to find steward workflow by PR",
        ))
    }

    pub fn list_workflows(
        conn: &Connection,
        repo_key: Option<&str>,
        active_only: bool,
        limit: u32,
    ) -> VibexResult<Vec<ForgeStewardWorkflow>> {
        let capped = i64::from(limit.clamp(1, 200));
        let mut out = Vec::new();
        if let Some(repo_key) = repo_key {
            let normalized = normalize_repo_key(repo_key);
            let sql = if active_only {
                "SELECT id, repo_key, bot_id, issue_number, pr_number, branch_name, head_sha,
                        worker_session_id, worktree_path, bot_item_id, stage,
                        ci_retry_count, review_retry_count, conflict_retry_count,
                        last_feedback_digest, approval_offer_id, last_summary,
                        created_at_ms, updated_at_ms
                 FROM forge_steward_workflows
                 WHERE repo_key = ?1 AND stage != 'done'
                 ORDER BY updated_at_ms DESC
                 LIMIT ?2"
            } else {
                "SELECT id, repo_key, bot_id, issue_number, pr_number, branch_name, head_sha,
                        worker_session_id, worktree_path, bot_item_id, stage,
                        ci_retry_count, review_retry_count, conflict_retry_count,
                        last_feedback_digest, approval_offer_id, last_summary,
                        created_at_ms, updated_at_ms
                 FROM forge_steward_workflows
                 WHERE repo_key = ?1
                 ORDER BY updated_at_ms DESC
                 LIMIT ?2"
            };
            let mut stmt = conn.prepare_cached(sql).map_err(storage_err(
                "forge_steward_workflow_list_failed",
                "failed to prepare repo steward workflow query",
            ))?;
            let rows = stmt
                .query_map(params![normalized, capped], map_steward_workflow_row)
                .map_err(storage_err(
                    "forge_steward_workflow_list_failed",
                    "failed to query repo steward workflows",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "forge_steward_workflow_list_failed",
                    "failed to decode steward workflow row",
                ))?);
            }
        } else {
            let sql = if active_only {
                "SELECT id, repo_key, bot_id, issue_number, pr_number, branch_name, head_sha,
                        worker_session_id, worktree_path, bot_item_id, stage,
                        ci_retry_count, review_retry_count, conflict_retry_count,
                        last_feedback_digest, approval_offer_id, last_summary,
                        created_at_ms, updated_at_ms
                 FROM forge_steward_workflows
                 WHERE stage != 'done'
                 ORDER BY updated_at_ms DESC
                 LIMIT ?1"
            } else {
                "SELECT id, repo_key, bot_id, issue_number, pr_number, branch_name, head_sha,
                        worker_session_id, worktree_path, bot_item_id, stage,
                        ci_retry_count, review_retry_count, conflict_retry_count,
                        last_feedback_digest, approval_offer_id, last_summary,
                        created_at_ms, updated_at_ms
                 FROM forge_steward_workflows
                 ORDER BY updated_at_ms DESC
                 LIMIT ?1"
            };
            let mut stmt = conn.prepare_cached(sql).map_err(storage_err(
                "forge_steward_workflow_list_failed",
                "failed to prepare steward workflow query",
            ))?;
            let rows = stmt
                .query_map(params![capped], map_steward_workflow_row)
                .map_err(storage_err(
                    "forge_steward_workflow_list_failed",
                    "failed to query steward workflows",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "forge_steward_workflow_list_failed",
                    "failed to decode steward workflow row",
                ))?);
            }
        }
        Ok(out)
    }

    pub fn count_active_coding_workflows(conn: &Connection, repo_key: &str) -> VibexResult<u32> {
        let normalized = normalize_repo_key(repo_key);
        let count: i64 = conn
            .query_row_cached(
                "SELECT COUNT(*)
                 FROM forge_steward_workflows
                 WHERE repo_key = ?1
                   AND stage IN ('implementing', 'ci_triage', 'conflict_fix', 'review_fix')",
                params![normalized],
                |row| row.get(0),
            )
            .map_err(storage_err(
                "forge_steward_workflow_count_failed",
                "failed to count active coding steward workflows",
            ))?;
        Ok(u32::try_from(count).unwrap_or(0))
    }
}

fn normalize_repo_key(repo_key: &str) -> String {
    repo_key.trim().to_ascii_lowercase()
}

fn map_pr_review_cache_row(row: &Row<'_>) -> rusqlite::Result<ForgePrReviewCacheEntry> {
    let pr_i: i64 = row.get("pr_number")?;
    let findings_i: i64 = row.get("findings_count")?;
    let strictness: ReviewStrictness = enum_from_db_sql(row.get("strictness")?)?;
    let publish_mode: AutomationRuleMode = enum_from_db_sql(row.get("publish_mode")?)?;
    let changed_raw: String = row.get("changed_files_json")?;
    let changed_files: Vec<String> = serde_json::from_str(&changed_raw).unwrap_or_default();
    Ok(ForgePrReviewCacheEntry {
        repo_key: row.get("repo_key")?,
        pr_number: u64::try_from(pr_i).unwrap_or(0),
        head_sha: row.get("head_sha")?,
        strictness,
        summary: row.get("summary")?,
        findings_count: u32::try_from(findings_i).unwrap_or(0),
        used_model: row.get("used_model")?,
        publish_mode,
        changed_files,
        reviewed_at_ms: row.get("reviewed_at_ms")?,
    })
}

fn map_steward_workflow_row(row: &Row<'_>) -> rusqlite::Result<ForgeStewardWorkflow> {
    let issue_i: Option<i64> = row.get("issue_number")?;
    let pr_i: Option<i64> = row.get("pr_number")?;
    let worker_raw: Option<String> = row.get("worker_session_id")?;
    let item_raw: Option<String> = row.get("bot_item_id")?;
    let stage: StewardWorkflowStage = enum_from_db_sql(row.get("stage")?)?;
    let ci_i: i64 = row.get("ci_retry_count")?;
    let rev_i: i64 = row.get("review_retry_count")?;
    let conf_i: i64 = row.get("conflict_retry_count")?;

    Ok(ForgeStewardWorkflow {
        id: row.get("id")?,
        repo_key: row.get("repo_key")?,
        bot_id: parse_id_sql(row.get("bot_id")?, BotId::parse)?,
        issue_number: issue_i.and_then(|v| u64::try_from(v).ok()),
        pr_number: pr_i.and_then(|v| u64::try_from(v).ok()),
        branch_name: row.get("branch_name")?,
        head_sha: row.get("head_sha")?,
        worker_session_id: worker_raw
            .map(|raw| parse_id_sql(raw, VibexSessionId::parse))
            .transpose()?,
        worktree_path: row.get("worktree_path")?,
        bot_item_id: item_raw
            .map(|raw| parse_id_sql(raw, BotItemId::parse))
            .transpose()?,
        stage,
        ci_retry_count: u32::try_from(ci_i).unwrap_or(0),
        review_retry_count: u32::try_from(rev_i).unwrap_or(0),
        conflict_retry_count: u32::try_from(conf_i).unwrap_or(0),
        last_feedback_digest: row.get("last_feedback_digest")?,
        approval_offer_id: row.get("approval_offer_id")?,
        last_summary: row.get("last_summary")?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_bot_repo_grant_row(row: &Row<'_>) -> rusqlite::Result<BotForgeRepoGrant> {
    Ok(BotForgeRepoGrant {
        bot_id: parse_id_sql(row.get("bot_id")?, BotId::parse)?,
        repo_key: row.get("repo_key")?,
        access_level: enum_from_db_sql(row.get("access_level")?)?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_github_app_profile_row(row: &Row<'_>) -> rusqlite::Result<ForgeGitHubAppProfile> {
    let app_id_i: i64 = row.get("app_id")?;
    let bot_user_id_i: Option<i64> = row.get("bot_user_id")?;
    let secret_backend_raw: String = row.get("secret_backend")?;
    let secret_backend: ProviderSecretBackend =
        enum_from_db_sql(secret_backend_raw).unwrap_or(ProviderSecretBackend::OsKeychain);
    Ok(ForgeGitHubAppProfile {
        id: row.get("id")?,
        host: row.get("host")?,
        app_id: u64::try_from(app_id_i).unwrap_or(0),
        app_slug: row.get("app_slug")?,
        bot_login: row.get("bot_login")?,
        bot_user_id: bot_user_id_i.and_then(|v| u64::try_from(v).ok()),
        private_key_secret_ref: row.get("private_key_secret_ref")?,
        secret_backend,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_steward_binding_row(row: &Row<'_>) -> rusqlite::Result<RepoStewardBinding> {
    let kind: ForgeKind = enum_from_db_sql(row.get("forge_kind")?)?;
    let primary_project_id: Option<String> = row.get("primary_project_id")?;
    let primary_workspace_id: Option<String> = row.get("primary_workspace_id")?;
    let auth_identity_raw: Option<String> = row.get("auth_identity_json")?;
    let auth_identity: StewardAuthIdentity = auth_identity_raw
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    let policy_raw: String = row.get("policy_json")?;
    let policy: RepoAutomationPolicy = serde_json::from_str(&policy_raw).unwrap_or_default();
    let enabled_i: i64 = row.get("enabled")?;
    let poll_i: i64 = row.get("poll_interval_secs")?;
    let budget_i: Option<i64> = row.get("daily_budget_micro_usd")?;
    let max_workers_i: i64 = row.get("max_concurrent_workers")?;

    Ok(RepoStewardBinding {
        repo_key: row.get("repo_key")?,
        repo: ForgeRepoRef {
            kind,
            host: row.get("host")?,
            owner: row.get("owner")?,
            name: row.get("repo_name")?,
            remote_name: row.get("remote_name")?,
        },
        primary_project_id: primary_project_id
            .map(|raw| parse_id_sql(raw, ProjectId::parse))
            .transpose()?,
        primary_workspace_id: primary_workspace_id
            .map(|raw| parse_id_sql(raw, WorkspaceId::parse))
            .transpose()?,
        account_login: row.get("account_login")?,
        auth_identity,
        bot_id: parse_id_sql(row.get("bot_id")?, BotId::parse)?,
        enabled: enabled_i != 0,
        policy,
        poll_interval_secs: u32::try_from(poll_i).unwrap_or(120),
        daily_budget_micro_usd: budget_i.and_then(|v| u64::try_from(v).ok()),
        max_concurrent_workers: u32::try_from(max_workers_i).unwrap_or(2),
        webhook_secret_ref: row.get("webhook_secret_ref")?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_event_cursor_row(row: &Row<'_>) -> rusqlite::Result<ForgeEventCursor> {
    let seen_raw: String = row.get("last_seen_ids_json")?;
    let last_seen_ids: Vec<String> = serde_json::from_str(&seen_raw).unwrap_or_default();
    Ok(ForgeEventCursor {
        repo_key: row.get("repo_key")?,
        stream_kind: enum_from_db_sql(row.get("stream_kind")?)?,
        last_updated_at_ms: row.get("last_updated_at_ms")?,
        last_etag: row.get("last_etag")?,
        last_seen_ids,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_automation_run_row(row: &Row<'_>) -> rusqlite::Result<ForgeAutomationRun> {
    let linked_bot_item_id: Option<String> = row.get("linked_bot_item_id")?;
    let linked_session_id: Option<String> = row.get("linked_session_id")?;
    let tokens_i: i64 = row.get("tokens_used")?;
    let cost_i: i64 = row.get("estimated_cost_micro_usd")?;
    let actor_trust: RepoActorTrust = enum_from_db_sql(row.get("actor_trust")?)?;
    let policy_decision: ForgeAutomationPolicyDecision =
        enum_from_db_sql(row.get("policy_decision")?)?;
    let status: ForgeAutomationRunStatus = enum_from_db_sql(row.get("status")?)?;

    Ok(ForgeAutomationRun {
        id: row.get("id")?,
        repo_key: row.get("repo_key")?,
        bot_id: parse_id_sql(row.get("bot_id")?, BotId::parse)?,
        event_kind: row.get("event_kind")?,
        entity_kind: row.get("entity_kind")?,
        entity_ref: row.get("entity_ref")?,
        dedup_digest: row.get("dedup_digest")?,
        actor_login: row.get("actor_login")?,
        actor_trust,
        policy_decision,
        status,
        summary: row.get("summary")?,
        linked_bot_item_id: linked_bot_item_id
            .map(|raw| parse_id_sql(raw, BotItemId::parse))
            .transpose()?,
        linked_session_id: linked_session_id
            .map(|raw| parse_id_sql(raw, VibexSessionId::parse))
            .transpose()?,
        linked_offer_id: row.get("linked_offer_id")?,
        tokens_used: u64::try_from(tokens_i).unwrap_or(0),
        estimated_cost_micro_usd: u64::try_from(cost_i).unwrap_or(0),
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::AutomationRuleMode;

    fn open_in_memory() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::apply_migrations(&mut conn).unwrap();
        conn
    }

    fn sample_repo() -> ForgeRepoRef {
        ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        }
    }

    #[test]
    fn steward_binding_enforces_single_primary_and_reverse_revocation() {
        let conn = open_in_memory();
        let bot_a = BotId::new();
        let bot_b = BotId::new();
        let project_id = ProjectId::new();
        let ws_id = WorkspaceId::new();
        let repo = sample_repo();

        let binding_a = RepoStewardBinding {
            repo_key: repo.repo_key(),
            repo: repo.clone(),
            primary_project_id: Some(project_id.clone()),
            primary_workspace_id: Some(ws_id.clone()),
            account_login: Some("peatboy".to_string()),
            auth_identity: StewardAuthIdentity::InheritedCli,
            bot_id: bot_a.clone(),
            enabled: true,
            policy: RepoAutomationPolicy::default(),
            poll_interval_secs: 120,
            daily_budget_micro_usd: Some(5_000_000),
            max_concurrent_workers: 2,
            webhook_secret_ref: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        let (saved_a, prev_a) =
            ForgeStewardRepository::upsert_steward_binding(&conn, &binding_a).unwrap();
        assert_eq!(prev_a, None);
        assert_eq!(saved_a.bot_id, bot_a);

        // Transferring stewardship to bot_b replaces bot_a atomically.
        let mut binding_b = binding_a.clone();
        binding_b.bot_id = bot_b.clone();
        let (saved_b, prev_b) =
            ForgeStewardRepository::upsert_steward_binding(&conn, &binding_b).unwrap();
        assert_eq!(prev_b, Some(bot_a));
        assert_eq!(saved_b.bot_id, bot_b);

        // Revoking local project with KeepRemoteOnly detaches project and downgrades coding rules.
        let touched = ForgeStewardRepository::apply_project_revocation_to_stewards(
            &conn,
            &bot_b,
            &project_id,
            StewardRevokeAction::KeepRemoteOnly,
        )
        .unwrap();
        assert_eq!(touched, vec![repo.repo_key()]);
        let after = ForgeStewardRepository::get_steward_binding(&conn, &repo.repo_key())
            .unwrap()
            .unwrap();
        assert!(after.enabled);
        assert_eq!(after.primary_project_id, None);
        assert_eq!(after.policy.ci_auto_fix_pr, AutomationRuleMode::DraftOrAsk);
    }

    #[test]
    fn automation_run_dedup_digest_and_cursor_roundtrip() {
        let conn = open_in_memory();
        let bot_id = BotId::new();
        let now = unix_timestamp_ms();
        let run = ForgeAutomationRun {
            id: "run_1".to_string(),
            repo_key: "github.com/vibex-ai/vibex".to_string(),
            bot_id: bot_id.clone(),
            event_kind: "issue_opened".to_string(),
            entity_kind: "issue".to_string(),
            entity_ref: "#61".to_string(),
            dedup_digest: "sha256:abc123".to_string(),
            actor_login: Some("alice".to_string()),
            actor_trust: RepoActorTrust::External,
            policy_decision: ForgeAutomationPolicyDecision::Auto,
            status: ForgeAutomationRunStatus::Queued,
            summary: Some("Triage new issue".to_string()),
            linked_bot_item_id: None,
            linked_session_id: None,
            linked_offer_id: None,
            tokens_used: 0,
            estimated_cost_micro_usd: 120_000,
            created_at_ms: now,
            updated_at_ms: now,
        };
        assert!(ForgeStewardRepository::try_insert_automation_run(&conn, &run).unwrap());
        // Duplicate digest is silently ignored.
        let mut dup = run.clone();
        dup.id = "run_2".to_string();
        assert!(!ForgeStewardRepository::try_insert_automation_run(&conn, &dup).unwrap());

        assert_eq!(
            ForgeStewardRepository::sum_repo_cost_since_micro_usd(
                &conn,
                "github.com/vibex-ai/vibex",
                now - 1000
            )
            .unwrap(),
            120_000
        );

        let cursor = ForgeEventCursor {
            repo_key: "github.com/vibex-ai/vibex".to_string(),
            stream_kind: RepoEventStreamKind::Issues,
            last_updated_at_ms: now,
            last_etag: Some("W/\"etag\"".to_string()),
            last_seen_ids: vec!["issue:61".to_string()],
            updated_at_ms: now,
        };
        ForgeStewardRepository::upsert_event_cursor(&conn, &cursor).unwrap();
        let loaded = ForgeStewardRepository::get_event_cursor(
            &conn,
            "github.com/vibex-ai/vibex",
            RepoEventStreamKind::Issues,
        )
        .unwrap()
        .unwrap();
        assert_eq!(loaded.last_seen_ids, vec!["issue:61".to_string()]);
    }

    #[test]
    fn pr_review_cache_and_steward_workflow_roundtrip() {
        let conn = open_in_memory();
        let bot_id = BotId::new();
        let worker_session_id = VibexSessionId::new();
        let now = unix_timestamp_ms();

        let cache = ForgePrReviewCacheEntry {
            repo_key: "github.com/vibex-ai/vibex".to_string(),
            pr_number: 42,
            head_sha: "deadbeef1234".to_string(),
            strictness: ReviewStrictness::DeepMultiExpert,
            summary: "2 high-priority findings".to_string(),
            findings_count: 2,
            used_model: Some("gpt-5".to_string()),
            publish_mode: AutomationRuleMode::DraftOrAsk,
            changed_files: vec!["crates/core/src/forge.rs".to_string()],
            reviewed_at_ms: now,
        };
        ForgeStewardRepository::upsert_pr_review_cache(&conn, &cache).unwrap();
        let loaded_cache = ForgeStewardRepository::get_pr_review_cache(
            &conn,
            "github.com/vibex-ai/vibex",
            42,
            "deadbeef1234",
            ReviewStrictness::DeepMultiExpert,
        )
        .unwrap()
        .unwrap();
        assert_eq!(loaded_cache.findings_count, 2);
        assert_eq!(loaded_cache.used_model.as_deref(), Some("gpt-5"));
        assert!(
            ForgeStewardRepository::get_pr_review_cache(
                &conn,
                "github.com/vibex-ai/vibex",
                42,
                "deadbeef1234",
                ReviewStrictness::Standard,
            )
            .unwrap()
            .is_none()
        );

        let wf = ForgeStewardWorkflow {
            id: "wf_issue_99".to_string(),
            repo_key: "github.com/vibex-ai/vibex".to_string(),
            bot_id: bot_id.clone(),
            issue_number: Some(99),
            pr_number: Some(105),
            branch_name: Some("bot/issue-99".to_string()),
            head_sha: Some("abc999".to_string()),
            worker_session_id: Some(worker_session_id.clone()),
            worktree_path: Some("/tmp/wt-99".to_string()),
            bot_item_id: None,
            stage: StewardWorkflowStage::Implementing,
            ci_retry_count: 1,
            review_retry_count: 0,
            conflict_retry_count: 0,
            last_feedback_digest: Some("digest_1".to_string()),
            approval_offer_id: None,
            last_summary: Some("Implementing fix".to_string()),
            created_at_ms: now,
            updated_at_ms: now,
        };
        ForgeStewardRepository::upsert_workflow(&conn, &wf).unwrap();
        assert_eq!(
            ForgeStewardRepository::count_active_coding_workflows(
                &conn,
                "github.com/vibex-ai/vibex"
            )
            .unwrap(),
            1
        );
        let by_issue =
            ForgeStewardRepository::find_workflow_by_issue(&conn, "github.com/vibex-ai/vibex", 99)
                .unwrap()
                .unwrap();
        assert_eq!(by_issue.id, "wf_issue_99");
        let by_pr =
            ForgeStewardRepository::find_workflow_by_pr(&conn, "github.com/vibex-ai/vibex", 105)
                .unwrap()
                .unwrap();
        assert_eq!(by_pr.worker_session_id, Some(worker_session_id));

        let mut done_wf = wf;
        done_wf.stage = StewardWorkflowStage::Done;
        ForgeStewardRepository::upsert_workflow(&conn, &done_wf).unwrap();
        assert_eq!(
            ForgeStewardRepository::count_active_coding_workflows(
                &conn,
                "github.com/vibex-ai/vibex"
            )
            .unwrap(),
            0
        );
        assert!(
            ForgeStewardRepository::list_workflows(
                &conn,
                Some("github.com/vibex-ai/vibex"),
                true,
                10
            )
            .unwrap()
            .is_empty()
        );
        assert_eq!(
            ForgeStewardRepository::list_workflows(
                &conn,
                Some("github.com/vibex-ai/vibex"),
                false,
                10
            )
            .unwrap()
            .len(),
            1
        );
    }

    #[test]
    fn github_app_profile_and_steward_identity_round_trip_and_revert_on_delete() {
        let conn = open_in_memory();
        let repo = sample_repo();
        let bot_id = BotId::new();

        let profile = ForgeGitHubAppProfile {
            id: "ghapp_vibex_ai".to_string(),
            host: "github.com".to_string(),
            app_id: 123456,
            app_slug: "vibex-ai".to_string(),
            bot_login: "vibex-ai[bot]".to_string(),
            bot_user_id: Some(98765432),
            private_key_secret_ref: "forge_ghapp:ghapp_vibex_ai:pem".to_string(),
            secret_backend: ProviderSecretBackend::OsKeychain,
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        let saved_profile =
            ForgeStewardRepository::upsert_github_app_profile(&conn, &profile).unwrap();
        assert_eq!(saved_profile.app_slug, "vibex-ai");
        assert_eq!(saved_profile.bot_login, "vibex-ai[bot]");
        assert_eq!(saved_profile.bot_user_id, Some(98765432));
        assert_eq!(
            ForgeStewardRepository::list_github_app_profiles(&conn)
                .unwrap()
                .len(),
            1
        );

        let binding = RepoStewardBinding {
            repo_key: repo.repo_key(),
            repo: repo.clone(),
            primary_project_id: None,
            primary_workspace_id: None,
            account_login: Some("PeatBoy".to_string()),
            auth_identity: StewardAuthIdentity::GitHubApp {
                app_profile_id: saved_profile.id.clone(),
                installation_id: 778899,
                bot_login: "vibex-ai[bot]".to_string(),
                bot_user_id: Some(98765432),
            },
            bot_id,
            enabled: true,
            policy: RepoAutomationPolicy::default(),
            poll_interval_secs: 120,
            daily_budget_micro_usd: None,
            max_concurrent_workers: 2,
            webhook_secret_ref: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        let (saved_binding, _) =
            ForgeStewardRepository::upsert_steward_binding(&conn, &binding).unwrap();
        assert_eq!(saved_binding.human_owner_login(), Some("PeatBoy"));
        assert_eq!(
            saved_binding.effective_bot_actor_login(),
            Some("vibex-ai[bot]")
        );
        assert!(saved_binding.auth_identity.is_github_app());

        // Deleting the App profile reverts referencing steward bindings back to InheritedCli.
        let deleted =
            ForgeStewardRepository::delete_github_app_profile(&conn, &saved_profile.id).unwrap();
        assert!(deleted.is_some());
        let reloaded = ForgeStewardRepository::get_steward_binding(&conn, &repo.repo_key())
            .unwrap()
            .unwrap();
        assert_eq!(reloaded.auth_identity, StewardAuthIdentity::InheritedCli);
        assert_eq!(reloaded.effective_bot_actor_login(), Some("PeatBoy"));
    }

    #[test]
    fn delete_all_for_bot_and_prune_orphaned_bot_records_clean_stale_rows() {
        let conn = open_in_memory();
        let live_bot_id = BotId::new();
        let gone_bot_id = BotId::new();
        let direct_delete_bot_id = BotId::new();

        // Insert only `live_bot_id` and `direct_delete_bot_id` into `bots`; `gone_bot_id` is orphaned.
        let make_bot = |id: &BotId, slug: &str| vibex_core::BotRecord {
            id: id.clone(),
            slug: slug.to_string(),
            name: slug.to_string(),
            description: String::new(),
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
            avatar: vibex_core::BotAvatar {
                kind: vibex_core::BotAvatarKind::default(),
                tile_color: vibex_core::BotAvatarColor::Indigo,
                outfit: None,
                revision: 1,
            },
            reply_style: vibex_core::BotReplyStyle::Concise,
            soul: String::new(),
            soul_sha256: "abc".to_string(),
            template_id: None,
            default_runtime: None,
            autonomy_preset: Default::default(),
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: vibex_core::SessionToolSettings::default(),
            execution_policy: vibex_core::BotExecutionPolicy::DelegateCodeWork,
            home_workspace_id: WorkspaceId::new(),
            home_session_id: None,
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            first_look_completed: true,
            paused: false,
            accepted_offers: Vec::new(),
            memory_config: vibex_core::BotMemoryConfig::default(),
            look_around: vibex_core::BotLookAroundConfig::default(),
            peer_link_preset: Default::default(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        };
        crate::BotRepository::insert(&conn, &make_bot(&live_bot_id, "live-steward")).unwrap();
        crate::BotRepository::insert(&conn, &make_bot(&direct_delete_bot_id, "delete-steward"))
            .unwrap();

        let make_repo = |name: &str| ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: name.to_string(),
            remote_name: "origin".to_string(),
        };
        let make_binding = |repo: &ForgeRepoRef, bot_id: &BotId| RepoStewardBinding {
            repo_key: repo.repo_key(),
            repo: repo.clone(),
            primary_project_id: None,
            primary_workspace_id: None,
            account_login: Some("PeatBoy".to_string()),
            auth_identity: StewardAuthIdentity::InheritedCli,
            bot_id: bot_id.clone(),
            enabled: true,
            policy: RepoAutomationPolicy::default(),
            poll_interval_secs: 120,
            daily_budget_micro_usd: None,
            max_concurrent_workers: 2,
            webhook_secret_ref: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        };

        let repo_live = make_repo("live-repo");
        let repo_gone = make_repo("gone-repo");
        let repo_direct = make_repo("direct-repo");

        for (repo, bot_id) in [
            (&repo_live, &live_bot_id),
            (&repo_gone, &gone_bot_id),
            (&repo_direct, &direct_delete_bot_id),
        ] {
            ForgeStewardRepository::upsert_steward_binding(&conn, &make_binding(repo, bot_id))
                .unwrap();
            ForgeStewardRepository::upsert_bot_repo_grant(
                &conn,
                bot_id,
                &repo.repo_key(),
                ForgeRepoAccessLevel::PolicyAutoWrite,
            )
            .unwrap();
        }

        // Direct cleanup for a specific bot removes only its steward binding and repo grant.
        assert_eq!(
            ForgeStewardRepository::delete_all_for_bot(&conn, &direct_delete_bot_id).unwrap(),
            (1, 1)
        );
        assert!(
            ForgeStewardRepository::get_steward_binding(&conn, &repo_direct.repo_key())
                .unwrap()
                .is_none()
        );
        assert!(
            ForgeStewardRepository::list_bot_repo_grants(&conn, Some(&direct_delete_bot_id))
                .unwrap()
                .is_empty()
        );

        // Orphan pruning removes the nonexistent bot's records while keeping the live bot intact.
        assert_eq!(
            ForgeStewardRepository::prune_orphaned_bot_records(&conn).unwrap(),
            (1, 1)
        );
        assert!(
            ForgeStewardRepository::get_steward_binding(&conn, &repo_gone.repo_key())
                .unwrap()
                .is_none()
        );
        assert!(
            ForgeStewardRepository::get_steward_binding(&conn, &repo_live.repo_key())
                .unwrap()
                .is_some()
        );
        assert_eq!(
            ForgeStewardRepository::list_bot_repo_grants(&conn, Some(&live_bot_id))
                .unwrap()
                .len(),
            1
        );
    }
}
