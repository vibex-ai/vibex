//! Persistence for Vibex Operator Access in `vibex.db` (schema migration 92).
//!
//! Stores runtime configuration, service principals, hashed bearer tokens,
//! durable cursor-addressable operator events, idempotency fingerprints, and
//! call audit logs inside the primary database so backups, migrations, and WAL
//! guarantees apply uniformly.

use crate::CachedConnectionExt as _;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use vibex_core::{
    OperatorApprovalDecision, OperatorApprovalPolicy, OperatorAuditId, OperatorAuditListRequest,
    OperatorAuditOutcome, OperatorAuditRecord, OperatorConfig, OperatorEvent, OperatorEventKind,
    OperatorEventPollResponse, OperatorIssueTokenRequest, OperatorIssuedToken,
    OperatorPollEventsRequest, OperatorPrincipal, OperatorPrincipalId, OperatorPrincipalStatus,
    OperatorRotateTokenRequest, OperatorScope, OperatorTokenId, OperatorTokenRecord,
    OperatorTokenSecret, OperatorUpdatePrincipalRequest, VibexError, VibexResult, VibexSessionId,
    mask_operator_token_secret, operator_token_hash, unix_timestamp_ms,
};

use crate::{
    AppliedMigrations, DbConnectionPool, PooledDbConnection, enum_from_db_sql, enum_to_db,
    json_from_db, json_from_db_sql, json_to_db, open_database, optional_json_from_db_sql,
    parse_id_sql, parse_optional_id_sql, storage_err,
};

pub const DEFAULT_OPERATOR_PRINCIPAL_TTL_DAYS: u32 = 30;
const IDEMPOTENCY_RETENTION_MS: i64 = 24 * 60 * 60 * 1000;
const MS_PER_DAY: i64 = 24 * 60 * 60 * 1000;

const OPERATOR_TABLES: &[&str] = &[
    "operator_config",
    "operator_principals",
    "operator_tokens",
    "operator_events",
    "operator_audit_logs",
    "operator_idempotency",
];

const OPERATOR_ACCESS_SCHEMA_SQL: &str = r#"
        CREATE TABLE IF NOT EXISTS operator_config (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            config_json TEXT NOT NULL,
            pruned_through_seq INTEGER NOT NULL DEFAULT 0,
            bridge_task_event_cursor INTEGER NOT NULL DEFAULT 0,
            updated_at_ms INTEGER NOT NULL,
            approval_policy_migrated_v1 INTEGER NOT NULL DEFAULT 1
        );

        CREATE TABLE IF NOT EXISTS operator_principals (
            principal_id TEXT PRIMARY KEY,
            display_name TEXT NOT NULL,
            scopes_json TEXT NOT NULL,
            workspace_allowlist_json TEXT NOT NULL,
            agent_allowlist_json TEXT NOT NULL,
            status TEXT NOT NULL,
            approval_policy_json TEXT,
            rate_limit_per_minute INTEGER,
            webhook_url TEXT,
            webhook_secret TEXT,
            webhook_failures INTEGER NOT NULL DEFAULT 0,
            last_acked_seq INTEGER NOT NULL DEFAULT 0,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS operator_tokens (
            token_id TEXT PRIMARY KEY,
            principal_id TEXT NOT NULL REFERENCES operator_principals(principal_id) ON DELETE CASCADE,
            token_hash TEXT NOT NULL UNIQUE,
            token_secret TEXT,
            created_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER,
            last_used_at_ms INTEGER,
            revoked_at_ms INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_operator_tokens_principal
            ON operator_tokens(principal_id);
        CREATE INDEX IF NOT EXISTS idx_operator_tokens_hash
            ON operator_tokens(token_hash);

        CREATE TABLE IF NOT EXISTS operator_events (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            kind TEXT NOT NULL,
            session_id TEXT,
            workspace_root TEXT,
            agent_id TEXT,
            payload_json TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_operator_events_created_at
            ON operator_events(created_at_ms);

        CREATE TABLE IF NOT EXISTS operator_audit_logs (
            audit_id TEXT PRIMARY KEY,
            principal_id TEXT,
            tool_name TEXT NOT NULL,
            session_id TEXT,
            outcome TEXT NOT NULL,
            error_code TEXT,
            duration_ms INTEGER NOT NULL,
            summary_json TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_operator_audit_created_at
            ON operator_audit_logs(created_at_ms DESC);
        CREATE INDEX IF NOT EXISTS idx_operator_audit_principal
            ON operator_audit_logs(principal_id, created_at_ms DESC);

        CREATE TABLE IF NOT EXISTS operator_idempotency (
            principal_id TEXT NOT NULL,
            tool_name TEXT NOT NULL,
            idempotency_key TEXT NOT NULL,
            payload_fingerprint TEXT NOT NULL,
            response_json TEXT,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY (principal_id, tool_name, idempotency_key)
        );
        CREATE INDEX IF NOT EXISTS idx_operator_idempotency_created_at
            ON operator_idempotency(created_at_ms);
        "#;

fn operator_tables_present(conn: &Connection) -> VibexResult<bool> {
    let present = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('operator_config', 'operator_principals', 'operator_tokens', 'operator_events', 'operator_audit_logs', 'operator_idempotency')",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map_err(storage_err(
            "operator_schema_probe_failed",
            "failed to inspect operator access tables",
        ))?;
    Ok(present as usize == OPERATOR_TABLES.len())
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> VibexResult<bool> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(storage_err(
            "operator_schema_probe_failed",
            "failed to inspect operator table columns",
        ))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(storage_err(
            "operator_schema_probe_failed",
            "failed to read operator table columns",
        ))?;
    for col in cols {
        if col.map_err(storage_err(
            "operator_schema_probe_failed",
            "failed to decode operator column name",
        ))? == column
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn operator_tokens_has_secret_column(conn: &Connection) -> VibexResult<bool> {
    table_has_column(conn, "operator_tokens", "token_secret")
}

fn operator_config_has_approval_migration_col(conn: &Connection) -> VibexResult<bool> {
    table_has_column(conn, "operator_config", "approval_policy_migrated_v1")
}

fn approval_policy_migration_needed(conn: &Connection) -> VibexResult<bool> {
    if !operator_config_has_approval_migration_col(conn)? {
        return Ok(true);
    }
    let flag: Option<i64> = conn
        .query_row(
            "SELECT approval_policy_migrated_v1 FROM operator_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage_err(
            "operator_schema_probe_failed",
            "failed to read operator approval policy migration flag",
        ))?;
    Ok(flag != Some(1))
}

fn is_legacy_escalate_default_policy(policy: &OperatorApprovalPolicy) -> bool {
    policy.rules.is_empty()
        && policy.default_decision == OperatorApprovalDecision::Escalate
        && policy.elicitation_decision == OperatorApprovalDecision::Escalate
}

/// One-time migration for principals issued before the default approval policy
/// changed from `Escalate` to `Allow`. Upgrades approver principals that still
/// carry the untouched legacy default (`rules: []`, `defaultDecision: escalate`,
/// `elicitationDecision: escalate`) to `Allow` while leaving custom rules,
/// `Deny`, and any post-migration explicit `Escalate` choices untouched.
fn migrate_legacy_approval_policies(tx: &rusqlite::Transaction<'_>) -> VibexResult<usize> {
    let mut rows_to_update: Vec<(String, String)> = Vec::new();
    {
        let mut stmt = tx
            .prepare(
                "SELECT principal_id, scopes_json, approval_policy_json
                 FROM operator_principals
                 WHERE approval_policy_json IS NOT NULL",
            )
            .map_err(storage_err(
                "migration_apply_failed",
                "failed to query operator principals for approval policy migration",
            ))?;
        let mut rows = stmt.query([]).map_err(storage_err(
            "migration_apply_failed",
            "failed to iterate operator principals for approval policy migration",
        ))?;
        while let Some(row) = rows.next().map_err(storage_err(
            "migration_apply_failed",
            "failed to read operator principal row for approval policy migration",
        ))? {
            let principal_id: String = row.get(0).map_err(storage_err(
                "migration_apply_failed",
                "failed to decode principal_id during approval policy migration",
            ))?;
            let scopes_json: String = row.get(1).map_err(storage_err(
                "migration_apply_failed",
                "failed to decode scopes_json during approval policy migration",
            ))?;
            let policy_json: String = row.get(2).map_err(storage_err(
                "migration_apply_failed",
                "failed to decode approval_policy_json during approval policy migration",
            ))?;
            let Ok(scopes) = serde_json::from_str::<Vec<OperatorScope>>(&scopes_json) else {
                continue;
            };
            if !scopes.contains(&OperatorScope::ApprovalsResolve) {
                continue;
            }
            let Ok(mut policy) = serde_json::from_str::<OperatorApprovalPolicy>(&policy_json)
            else {
                continue;
            };
            if is_legacy_escalate_default_policy(&policy) {
                policy.default_decision = OperatorApprovalDecision::Allow;
                policy.elicitation_decision = OperatorApprovalDecision::Allow;
                let encoded = json_to_db(&policy)?;
                rows_to_update.push((principal_id, encoded));
            }
        }
    }

    let now_ms = unix_timestamp_ms();
    let updated_count = rows_to_update.len();
    for (principal_id, encoded_policy) in rows_to_update {
        tx.execute(
            "UPDATE operator_principals SET approval_policy_json = ?1, updated_at_ms = ?2 WHERE principal_id = ?3",
            params![encoded_policy, now_ms, principal_id],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to update legacy operator principal approval policy",
        ))?;
    }

    let default_cfg_json = json_to_db(&OperatorConfig::default())?;
    tx.execute(
        "
        INSERT INTO operator_config (
            id, config_json, pruned_through_seq, bridge_task_event_cursor, updated_at_ms, approval_policy_migrated_v1
        )
        VALUES (1, ?1, 0, 0, ?2, 1)
        ON CONFLICT(id) DO UPDATE SET approval_policy_migrated_v1 = 1
        ",
        params![default_cfg_json, now_ms],
    )
    .map_err(storage_err(
        "migration_apply_failed",
        "failed to record operator approval policy migration completion",
    ))?;

    Ok(updated_count)
}

fn ensure_operator_schema_tables(conn: &mut Connection) -> VibexResult<()> {
    let tables_ok = operator_tables_present(conn)?;
    let secret_col_ok = if tables_ok {
        operator_tokens_has_secret_column(conn)?
    } else {
        false
    };
    let migration_needed = if tables_ok {
        approval_policy_migration_needed(conn)?
    } else {
        true
    };
    if tables_ok && secret_col_ok && !migration_needed {
        return Ok(());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage_err(
            "migration_transaction_failed",
            "failed to start operator access table setup transaction",
        ))?;
    if !tables_ok {
        tx.execute_batch(OPERATOR_ACCESS_SCHEMA_SQL)
            .map_err(storage_err(
                "migration_apply_failed",
                "failed to create operator access tables",
            ))?;
    }
    if !operator_tokens_has_secret_column(&tx)? {
        tx.execute(
            "ALTER TABLE operator_tokens ADD COLUMN token_secret TEXT",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add token_secret column to operator_tokens",
        ))?;
    }
    if !operator_config_has_approval_migration_col(&tx)? {
        tx.execute(
            "ALTER TABLE operator_config ADD COLUMN approval_policy_migrated_v1 INTEGER NOT NULL DEFAULT 0",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add approval_policy_migrated_v1 column to operator_config",
        ))?;
    }
    if approval_policy_migration_needed(&tx)? {
        migrate_legacy_approval_policies(&tx)?;
    }
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit operator access tables",
    ))?;
    Ok(())
}

/// Schema migration `92:operator_access`.
pub(crate) fn apply_operator_access(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 92;
    const NAME: &str = "operator_access";
    if migrations.contains(VERSION) && operator_tables_present(conn)? {
        return Ok(());
    }
    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start operator access migration",
    ))?;
    tx.execute_batch(OPERATOR_ACCESS_SCHEMA_SQL)
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to apply operator access migration",
        ))?;
    let now_ms = unix_timestamp_ms();
    let default_cfg_json = json_to_db(&OperatorConfig::default())?;
    tx.execute(
        "
        INSERT OR IGNORE INTO operator_config (
            id, config_json, pruned_through_seq, bridge_task_event_cursor, updated_at_ms, approval_policy_migrated_v1
        )
        VALUES (1, ?1, 0, 0, ?2, 1)
        ",
        params![default_cfg_json, now_ms],
    )
    .map_err(storage_err(
        "migration_apply_failed",
        "failed to initialize operator_config baseline row",
    ))?;

    let already_recorded = migrations.contains(VERSION);
    if !already_recorded {
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
            params![VERSION, NAME, now_ms],
        )
        .map_err(storage_err(
            "migration_record_failed",
            "failed to record operator access migration",
        ))?;
    }
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit operator access migration",
    ))?;
    if !already_recorded {
        migrations.record(VERSION, NAME);
    }
    Ok(())
}

/// Internal webhook delivery target including signing secret (never serialized over RPC).
#[derive(Clone)]
pub struct OperatorWebhookTarget {
    pub principal: OperatorPrincipal,
    pub webhook_url: String,
    pub webhook_secret: Option<String>,
}

impl std::fmt::Debug for OperatorWebhookTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperatorWebhookTarget")
            .field("principal_id", &self.principal.principal_id)
            .field("webhook_url", &self.webhook_url)
            .field("has_secret", &self.webhook_secret.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum OperatorIdempotencyOutcome {
    Reserved,
    Replay(serde_json::Value),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OperatorPruneSummary {
    pub pruned_events: usize,
    pub pruned_audits: usize,
    pub pruned_idempotency: usize,
    pub expired_tokens: usize,
}

#[derive(Debug, Clone)]
pub struct OperatorDb {
    db_path: PathBuf,
    db_pool: DbConnectionPool,
}

impl OperatorDb {
    pub fn open(db_path: impl Into<PathBuf>) -> VibexResult<Self> {
        let db_path = db_path.into();
        let mut conn = open_database(&db_path)?;
        if !crate::database_is_current(&conn)? {
            crate::apply_migrations(&mut conn)?;
        }
        // If `schema_migrations` already has version >= 92 from a different
        // branch's migration sequence, ensure the Operator Access tables exist
        // idempotently without disturbing existing migration rows.
        ensure_operator_schema_tables(&mut conn)?;
        drop(conn);
        let db_pool = DbConnectionPool::new(&db_path);
        Ok(Self { db_path, db_pool })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn conn(&self) -> VibexResult<PooledDbConnection> {
        self.db_pool.open()
    }

    /// Runs a short read-only query on a warm pooled SQLite connection so
    /// periodic operator sync/bridge ticks do not cold-open `vibex.db` on
    /// every interval. Reopens transparently if the database file is replaced
    /// on disk and discards the connection if a query returns an error.
    fn with_read_connection<R>(
        &self,
        f: impl FnOnce(&Connection) -> VibexResult<R>,
    ) -> VibexResult<R> {
        let conn = self.conn()?;
        match f(&conn) {
            Ok(value) => Ok(value),
            Err(error) => {
                conn.discard();
                Err(error)
            }
        }
    }

    pub fn load_config(&self) -> VibexResult<OperatorConfig> {
        self.with_read_connection(Self::load_config_conn)
    }

    pub fn load_config_conn(conn: &Connection) -> VibexResult<OperatorConfig> {
        let mut stmt = conn
            .prepare_cached("SELECT config_json FROM operator_config WHERE id = 1")
            .map_err(storage_err(
                "operator_config_load_failed",
                "failed to prepare operator configuration query",
            ))?;
        let raw: Option<String> =
            stmt.query_row([], |row| row.get(0))
                .optional()
                .map_err(storage_err(
                    "operator_config_load_failed",
                    "failed to load operator configuration",
                ))?;
        match raw {
            Some(json) => json_from_db(json),
            None => Ok(OperatorConfig::default()),
        }
    }

    pub fn save_config(&self, config: &OperatorConfig) -> VibexResult<OperatorConfig> {
        config.validate()?;
        let mut conn = self.conn()?;
        let now_ms = unix_timestamp_ms();
        let mut updated = config.clone();
        updated.updated_at_ms = now_ms;
        let encoded = json_to_db(&updated)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_config_tx_failed",
                "failed to begin operator config transaction",
            ))?;
        tx.execute_cached(
            "
            INSERT INTO operator_config (id, config_json, pruned_through_seq, bridge_task_event_cursor, updated_at_ms)
            VALUES (1, ?1, 0, 0, ?2)
            ON CONFLICT(id) DO UPDATE SET
                config_json = excluded.config_json,
                updated_at_ms = excluded.updated_at_ms
            ",
            params![encoded, now_ms],
        )
        .map_err(storage_err(
            "operator_config_save_failed",
            "failed to save operator configuration",
        ))?;
        tx.commit().map_err(storage_err(
            "operator_config_commit_failed",
            "failed to commit operator configuration",
        ))?;
        Ok(updated)
    }

    pub fn issue_token(
        &self,
        request: &OperatorIssueTokenRequest,
    ) -> VibexResult<OperatorIssuedToken> {
        let display_name = request.display_name.trim();
        if display_name.is_empty() {
            return Err(VibexError::validation(
                "operator_principal_name_required",
                "operator principal displayName must not be empty",
            ));
        }
        if !request.preset.issuable_in_current_phase() {
            return Err(VibexError::validation(
                "operator_preset_invalid",
                "unsupported operator preset",
            ));
        }
        if request.ttl_days == 0 || request.ttl_days > 3650 {
            return Err(VibexError::validation(
                "operator_ttl_invalid",
                "operator token ttlDays must be between 1 and 3650",
            ));
        }
        if let Some(limit) = request.rate_limit_per_minute
            && limit == 0
        {
            return Err(VibexError::validation(
                "operator_rate_limit_invalid",
                "operator rateLimitPerMinute must be greater than zero",
            ));
        }
        if let Some(url) = request.webhook_url.as_deref() {
            validate_webhook_url(url)?;
        }

        let scopes: Vec<OperatorScope> = if let Some(custom) = request.custom_scopes.as_ref() {
            let dedup: BTreeSet<OperatorScope> = custom.iter().copied().collect();
            if dedup.is_empty() {
                return Err(VibexError::validation(
                    "operator_scopes_required",
                    "operator principal scopes must not be empty",
                ));
            }
            dedup.into_iter().collect()
        } else {
            let mut scope_set: BTreeSet<OperatorScope> =
                request.preset.scopes().into_iter().collect();
            scope_set.extend(request.extra_scopes.iter().copied());
            scope_set.into_iter().collect()
        };

        let workspace_allowlist = clean_string_list(&request.workspace_allowlist);
        let agent_allowlist = clean_string_list(&request.agent_allowlist);
        let webhook_url = request
            .webhook_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let webhook_secret = request
            .webhook_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let now_ms = unix_timestamp_ms();
        let ttl_ms = i64::from(request.ttl_days).saturating_mul(MS_PER_DAY);
        let expires_at_ms = now_ms.saturating_add(ttl_ms);
        let principal_id = OperatorPrincipalId::new();
        let token_id = OperatorTokenId::new();
        let (secret, token_hash) = generate_operator_secret();

        let scopes_json = json_to_db(&scopes)?;
        let workspaces_json = json_to_db(&workspace_allowlist)?;
        let agents_json = json_to_db(&agent_allowlist)?;
        let policy_json = request
            .approval_policy
            .as_ref()
            .map(json_to_db)
            .transpose()?;
        let status_str = enum_to_db(&OperatorPrincipalStatus::Active)?;

        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_issue_token_tx_failed",
                "failed to begin operator token issuance transaction",
            ))?;
        tx.execute_cached(
            "
            INSERT INTO operator_principals (
                principal_id, display_name, scopes_json, workspace_allowlist_json,
                agent_allowlist_json, status, approval_policy_json, rate_limit_per_minute,
                webhook_url, webhook_secret, webhook_failures, last_acked_seq,
                created_at_ms, updated_at_ms, expires_at_ms
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, 0, ?11, ?11, ?12)
            ",
            params![
                principal_id.as_str(),
                display_name,
                scopes_json,
                workspaces_json,
                agents_json,
                status_str,
                policy_json,
                request.rate_limit_per_minute.map(i64::from),
                webhook_url,
                webhook_secret,
                now_ms,
                expires_at_ms,
            ],
        )
        .map_err(storage_err(
            "operator_principal_insert_failed",
            "failed to insert operator principal",
        ))?;

        tx.execute_cached(
            "
            INSERT INTO operator_tokens (
                token_id, principal_id, token_hash, token_secret, created_at_ms,
                expires_at_ms, last_used_at_ms, revoked_at_ms
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, NULL)
            ",
            params![
                token_id.as_str(),
                principal_id.as_str(),
                token_hash,
                secret.as_str(),
                now_ms,
                expires_at_ms,
            ],
        )
        .map_err(storage_err(
            "operator_token_insert_failed",
            "failed to insert operator token",
        ))?;

        tx.commit().map_err(storage_err(
            "operator_issue_token_commit_failed",
            "failed to commit operator token issuance",
        ))?;

        let principal = OperatorPrincipal {
            principal_id,
            display_name: display_name.to_string(),
            scopes,
            workspace_allowlist,
            agent_allowlist,
            status: OperatorPrincipalStatus::Active,
            approval_policy: request.approval_policy.clone(),
            rate_limit_per_minute: request.rate_limit_per_minute,
            webhook_url,
            has_webhook_secret: webhook_secret.is_some(),
            webhook_failures: 0,
            last_acked_seq: 0,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            expires_at_ms,
            token_preview: Some(mask_operator_token_secret(&secret)),
            can_reveal_secret: true,
        };
        Ok(OperatorIssuedToken {
            principal,
            token_id,
            secret,
        })
    }

    pub fn rotate_token(
        &self,
        request: &OperatorRotateTokenRequest,
    ) -> VibexResult<OperatorIssuedToken> {
        let now_ms = unix_timestamp_ms();
        if let Some(days) = request.extend_ttl_days
            && (days == 0 || days > 3650)
        {
            return Err(VibexError::validation(
                "operator_ttl_invalid",
                "extendTtlDays must be between 1 and 3650",
            ));
        }

        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_rotate_token_tx_failed",
                "failed to start operator token rotation transaction",
            ))?;

        let existing = Self::get_principal_conn(&tx, &request.principal_id)?.ok_or_else(|| {
            VibexError::validation(
                "operator_principal_not_found",
                "operator principal was not found",
            )
        })?;
        if existing.status == OperatorPrincipalStatus::Revoked {
            return Err(VibexError::conflict(
                "operator_principal_revoked",
                "cannot rotate token for a revoked operator principal",
            ));
        }

        let new_expires_at_ms = match request.extend_ttl_days {
            Some(days) => now_ms.saturating_add(i64::from(days).saturating_mul(MS_PER_DAY)),
            None => existing.expires_at_ms.max(
                now_ms.saturating_add(i64::from(DEFAULT_OPERATOR_PRINCIPAL_TTL_DAYS) * MS_PER_DAY),
            ),
        };

        let overlap_ms = i64::from(request.overlap_seconds)
            .saturating_mul(1000)
            .clamp(0, MS_PER_DAY);
        if overlap_ms == 0 {
            tx.execute_cached(
                "
                UPDATE operator_tokens
                SET revoked_at_ms = ?2, token_secret = NULL
                WHERE principal_id = ?1 AND revoked_at_ms IS NULL
                ",
                params![request.principal_id.as_str(), now_ms],
            )
            .map_err(storage_err(
                "operator_token_revoke_old_failed",
                "failed to revoke superseded operator tokens",
            ))?;
        } else {
            let grace_deadline = now_ms.saturating_add(overlap_ms);
            tx.execute_cached(
                "
                UPDATE operator_tokens
                SET expires_at_ms = CASE
                    WHEN expires_at_ms IS NULL THEN ?2
                    ELSE MIN(expires_at_ms, ?2)
                END
                WHERE principal_id = ?1 AND revoked_at_ms IS NULL
                ",
                params![request.principal_id.as_str(), grace_deadline],
            )
            .map_err(storage_err(
                "operator_token_overlap_update_failed",
                "failed to shorten superseded operator token expiry",
            ))?;
        }

        tx.execute_cached(
            "
            UPDATE operator_principals
            SET expires_at_ms = ?2, updated_at_ms = ?3
            WHERE principal_id = ?1
            ",
            params![request.principal_id.as_str(), new_expires_at_ms, now_ms],
        )
        .map_err(storage_err(
            "operator_principal_extend_failed",
            "failed to update operator principal expiry during rotation",
        ))?;

        let token_id = OperatorTokenId::new();
        let (secret, token_hash) = generate_operator_secret();
        tx.execute_cached(
            "
            INSERT INTO operator_tokens (
                token_id, principal_id, token_hash, token_secret, created_at_ms,
                expires_at_ms, last_used_at_ms, revoked_at_ms
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, NULL)
            ",
            params![
                token_id.as_str(),
                request.principal_id.as_str(),
                token_hash,
                secret.as_str(),
                now_ms,
                new_expires_at_ms,
            ],
        )
        .map_err(storage_err(
            "operator_token_insert_failed",
            "failed to insert rotated operator token",
        ))?;

        let principal = Self::get_principal_conn(&tx, &request.principal_id)?.ok_or_else(|| {
            VibexError::storage(
                "operator_principal_reload_failed",
                "failed to reload operator principal after rotation",
            )
        })?;
        tx.commit().map_err(storage_err(
            "operator_rotate_token_commit_failed",
            "failed to commit operator token rotation",
        ))?;

        Ok(OperatorIssuedToken {
            principal,
            token_id,
            secret,
        })
    }

    pub fn authenticate_token(
        &self,
        raw_token: &str,
        now_ms: i64,
    ) -> VibexResult<(OperatorPrincipal, OperatorTokenRecord)> {
        let trimmed = raw_token.trim();
        if !trimmed.starts_with("vbx_op_") || trimmed.len() < 16 {
            return Err(VibexError::permission(
                "operator_token_invalid",
                "invalid operator bearer token",
            ));
        }
        let candidate_hash = operator_token_hash(trimmed);
        let conn = self.conn()?;
        let row: Option<(OperatorTokenRecord, OperatorPrincipal)> = conn
            .query_row_cached(
                "
                SELECT
                    t.token_id, t.principal_id, t.token_hash,
                    t.created_at_ms, t.expires_at_ms, t.last_used_at_ms, t.revoked_at_ms,
                    p.principal_id, p.display_name, p.scopes_json, p.workspace_allowlist_json,
                    p.agent_allowlist_json, p.status, p.approval_policy_json,
                    p.rate_limit_per_minute, p.webhook_url, p.webhook_secret,
                    p.webhook_failures, p.last_acked_seq, p.created_at_ms,
                    p.updated_at_ms, p.expires_at_ms
                FROM operator_tokens t
                JOIN operator_principals p ON p.principal_id = t.principal_id
                WHERE t.token_hash = ?1
                ",
                params![candidate_hash],
                |row| {
                    let token = map_token_from_offset(row, 0)?;
                    let principal = map_principal_from_offset(row, 7)?;
                    Ok((token, principal))
                },
            )
            .optional()
            .map_err(storage_err(
                "operator_token_lookup_failed",
                "failed to look up operator bearer token",
            ))?;

        let Some((mut token, principal)) = row else {
            return Err(VibexError::permission(
                "operator_token_invalid",
                "invalid operator bearer token",
            ));
        };
        if !constant_time_eq(token.token_hash.as_bytes(), candidate_hash.as_bytes()) {
            return Err(VibexError::permission(
                "operator_token_invalid",
                "invalid operator bearer token",
            ));
        }

        if principal.status == OperatorPrincipalStatus::Revoked {
            return Err(VibexError::permission(
                "operator_principal_revoked",
                "operator principal has been revoked",
            ));
        }
        if !principal.is_usable_at(now_ms) {
            return Err(VibexError::permission(
                "operator_principal_expired",
                "operator principal has expired",
            ));
        }
        if token.revoked_at_ms.is_some() {
            return Err(VibexError::permission(
                "operator_token_revoked",
                "operator token has been revoked",
            ));
        }
        if !token.is_usable_at(now_ms) {
            return Err(VibexError::permission(
                "operator_token_expired",
                "operator token has expired",
            ));
        }

        let _ = conn.execute_cached(
            "UPDATE operator_tokens SET last_used_at_ms = ?2 WHERE token_id = ?1",
            params![token.token_id.as_str(), now_ms],
        );
        token.last_used_at_ms = Some(now_ms);
        Ok((principal, token))
    }

    pub fn list_principals(&self) -> VibexResult<Vec<OperatorPrincipal>> {
        self.with_read_connection(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "
                    SELECT
                        principal_id, display_name, scopes_json, workspace_allowlist_json,
                        agent_allowlist_json, status, approval_policy_json,
                        rate_limit_per_minute, webhook_url, webhook_secret,
                        webhook_failures, last_acked_seq, created_at_ms,
                        updated_at_ms, expires_at_ms
                    FROM operator_principals
                    ORDER BY created_at_ms DESC, rowid DESC
                    ",
                )
                .map_err(storage_err(
                    "operator_principal_list_failed",
                    "failed to prepare operator principal query",
                ))?;
            let rows = stmt
                .query_map([], |row| map_principal_from_offset(row, 0))
                .map_err(storage_err(
                    "operator_principal_list_failed",
                    "failed to list operator principals",
                ))?;
            let mut principals = Vec::new();
            for row in rows {
                let mut principal = row.map_err(storage_err(
                    "operator_principal_decode_failed",
                    "failed to decode operator principal",
                ))?;
                Self::attach_latest_token_preview(conn, &mut principal)?;
                principals.push(principal);
            }
            Ok(principals)
        })
    }

    pub fn count_active_principals(&self, now_ms: i64) -> VibexResult<usize> {
        self.with_read_connection(|conn| {
            let active = enum_to_db(&OperatorPrincipalStatus::Active)?;
            let mut stmt = conn
                .prepare_cached(
                    "
                    SELECT COUNT(*)
                    FROM operator_principals
                    WHERE status = ?1 AND expires_at_ms > ?2
                    ",
                )
                .map_err(storage_err(
                    "operator_principal_count_failed",
                    "failed to prepare active operator principal count query",
                ))?;
            let count: i64 = stmt
                .query_row(params![active, now_ms], |row| row.get(0))
                .map_err(storage_err(
                    "operator_principal_count_failed",
                    "failed to count active operator principals",
                ))?;
            Ok(count.max(0) as usize)
        })
    }

    pub fn get_principal(
        &self,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<Option<OperatorPrincipal>> {
        let conn = self.conn()?;
        Self::get_principal_conn(&conn, principal_id)
    }

    fn get_principal_conn(
        conn: &Connection,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<Option<OperatorPrincipal>> {
        let mut principal = conn
            .query_row_cached(
                "
                SELECT
                    principal_id, display_name, scopes_json, workspace_allowlist_json,
                    agent_allowlist_json, status, approval_policy_json,
                    rate_limit_per_minute, webhook_url, webhook_secret,
                    webhook_failures, last_acked_seq, created_at_ms,
                    updated_at_ms, expires_at_ms
                FROM operator_principals
                WHERE principal_id = ?1
                ",
                params![principal_id.as_str()],
                |row| map_principal_from_offset(row, 0),
            )
            .optional()
            .map_err(storage_err(
                "operator_principal_get_failed",
                "failed to load operator principal",
            ))?;
        if let Some(ref mut loaded) = principal {
            Self::attach_latest_token_preview(conn, loaded)?;
        }
        Ok(principal)
    }

    fn attach_latest_token_preview(
        conn: &Connection,
        principal: &mut OperatorPrincipal,
    ) -> VibexResult<()> {
        if principal.status != OperatorPrincipalStatus::Active {
            principal.token_preview = None;
            principal.can_reveal_secret = false;
            return Ok(());
        }
        let now_ms = unix_timestamp_ms();
        let mut stmt = conn
            .prepare_cached(
                "
                SELECT token_secret
                FROM operator_tokens
                WHERE principal_id = ?1
                  AND revoked_at_ms IS NULL
                  AND token_secret IS NOT NULL
                  AND (expires_at_ms IS NULL OR expires_at_ms > ?2)
                ORDER BY created_at_ms DESC, rowid DESC
                LIMIT 1
                ",
            )
            .map_err(storage_err(
                "operator_token_preview_failed",
                "failed to prepare operator token preview query",
            ))?;
        let secret: Option<String> = stmt
            .query_row(params![principal.principal_id.as_str(), now_ms], |row| {
                row.get(0)
            })
            .optional()
            .map_err(storage_err(
                "operator_token_preview_failed",
                "failed to load operator token preview",
            ))?;
        if let Some(raw) = secret.filter(|value| !value.trim().is_empty()) {
            principal.token_preview = Some(mask_operator_token_secret(&raw));
            principal.can_reveal_secret = true;
        } else {
            principal.token_preview = None;
            principal.can_reveal_secret = false;
        }
        Ok(())
    }

    pub fn update_principal(
        &self,
        request: &OperatorUpdatePrincipalRequest,
    ) -> VibexResult<OperatorPrincipal> {
        let mut conn = self.conn()?;
        let now_ms = unix_timestamp_ms();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_principal_update_tx_failed",
                "failed to begin operator principal update transaction",
            ))?;

        let existing_secret: Option<(OperatorPrincipal, Option<String>)> = tx
            .query_row_cached(
                "
                SELECT
                    principal_id, display_name, scopes_json, workspace_allowlist_json,
                    agent_allowlist_json, status, approval_policy_json,
                    rate_limit_per_minute, webhook_url, webhook_secret,
                    webhook_failures, last_acked_seq, created_at_ms,
                    updated_at_ms, expires_at_ms
                FROM operator_principals
                WHERE principal_id = ?1
                ",
                params![request.principal_id.as_str()],
                |row| {
                    let principal = map_principal_from_offset(row, 0)?;
                    let secret: Option<String> = row.get(9)?;
                    Ok((principal, secret))
                },
            )
            .optional()
            .map_err(storage_err(
                "operator_principal_get_failed",
                "failed to load operator principal for update",
            ))?;

        let Some((existing, current_secret)) = existing_secret else {
            return Err(VibexError::validation(
                "operator_principal_not_found",
                "operator principal was not found",
            ));
        };

        let display_name = match request.display_name.as_deref() {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(VibexError::validation(
                        "operator_principal_name_required",
                        "operator principal displayName must not be empty",
                    ));
                }
                trimmed.to_string()
            }
            None => existing.display_name.clone(),
        };

        let scopes = match request.scopes.as_ref() {
            Some(list) => {
                let dedup: BTreeSet<OperatorScope> = list.iter().copied().collect();
                if dedup.is_empty() {
                    return Err(VibexError::validation(
                        "operator_scopes_required",
                        "operator principal scopes must not be empty",
                    ));
                }
                dedup.into_iter().collect()
            }
            None => existing.scopes.clone(),
        };

        let workspace_allowlist = match request.workspace_allowlist.as_ref() {
            Some(list) => clean_string_list(list),
            None => existing.workspace_allowlist.clone(),
        };
        let agent_allowlist = match request.agent_allowlist.as_ref() {
            Some(list) => clean_string_list(list),
            None => existing.agent_allowlist.clone(),
        };
        let approval_policy: Option<OperatorApprovalPolicy> = if request.clear_approval_policy {
            None
        } else if let Some(ref next) = request.approval_policy {
            Some(next.clone())
        } else {
            existing.approval_policy.clone()
        };
        let rate_limit_per_minute = if request.clear_rate_limit {
            None
        } else if let Some(limit) = request.rate_limit_per_minute {
            if limit == 0 {
                return Err(VibexError::validation(
                    "operator_rate_limit_invalid",
                    "operator rateLimitPerMinute must be greater than zero",
                ));
            }
            Some(limit)
        } else {
            existing.rate_limit_per_minute
        };
        let (webhook_url, webhook_secret, webhook_failures) = if request.clear_webhook {
            (None, None, 0)
        } else {
            let next_url = match request.webhook_url.as_deref() {
                Some(raw) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        validate_webhook_url(trimmed)?;
                        Some(trimmed.to_string())
                    }
                }
                None => existing.webhook_url.clone(),
            };
            let next_secret = match request.webhook_secret.as_deref() {
                Some(raw) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                }
                None => current_secret,
            };
            let failures = if request.webhook_url.is_some() {
                0
            } else {
                existing.webhook_failures
            };
            (next_url, next_secret, failures)
        };

        let scopes_json = json_to_db(&scopes)?;
        let workspaces_json = json_to_db(&workspace_allowlist)?;
        let agents_json = json_to_db(&agent_allowlist)?;
        let policy_json = approval_policy.as_ref().map(json_to_db).transpose()?;

        tx.execute_cached(
            "
            UPDATE operator_principals
            SET display_name = ?2,
                scopes_json = ?3,
                workspace_allowlist_json = ?4,
                agent_allowlist_json = ?5,
                approval_policy_json = ?6,
                rate_limit_per_minute = ?7,
                webhook_url = ?8,
                webhook_secret = ?9,
                webhook_failures = ?10,
                updated_at_ms = ?11
            WHERE principal_id = ?1
            ",
            params![
                request.principal_id.as_str(),
                display_name,
                scopes_json,
                workspaces_json,
                agents_json,
                policy_json,
                rate_limit_per_minute.map(i64::from),
                webhook_url,
                webhook_secret,
                i64::from(webhook_failures),
                now_ms,
            ],
        )
        .map_err(storage_err(
            "operator_principal_update_failed",
            "failed to update operator principal",
        ))?;

        let updated = Self::get_principal_conn(&tx, &request.principal_id)?.ok_or_else(|| {
            VibexError::storage(
                "operator_principal_reload_failed",
                "failed to reload updated operator principal",
            )
        })?;
        tx.commit().map_err(storage_err(
            "operator_principal_update_commit_failed",
            "failed to commit operator principal update",
        ))?;
        Ok(updated)
    }

    pub fn revoke_principal(
        &self,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<OperatorPrincipal> {
        let mut conn = self.conn()?;
        let now_ms = unix_timestamp_ms();
        let revoked = enum_to_db(&OperatorPrincipalStatus::Revoked)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_revoke_tx_failed",
                "failed to begin operator revoke transaction",
            ))?;
        let updated_rows = tx
            .execute_cached(
                "
                UPDATE operator_principals
                SET status = ?2, updated_at_ms = ?3
                WHERE principal_id = ?1
                ",
                params![principal_id.as_str(), revoked, now_ms],
            )
            .map_err(storage_err(
                "operator_principal_revoke_failed",
                "failed to revoke operator principal",
            ))?;
        if updated_rows == 0 {
            return Err(VibexError::validation(
                "operator_principal_not_found",
                "operator principal was not found",
            ));
        }

        tx.execute_cached(
            "
            UPDATE operator_tokens
            SET revoked_at_ms = COALESCE(revoked_at_ms, ?2),
                token_secret = NULL
            WHERE principal_id = ?1
            ",
            params![principal_id.as_str(), now_ms],
        )
        .map_err(storage_err(
            "operator_tokens_revoke_failed",
            "failed to revoke operator tokens",
        ))?;

        let principal = Self::get_principal_conn(&tx, principal_id)?.ok_or_else(|| {
            VibexError::storage(
                "operator_principal_reload_failed",
                "failed to reload revoked operator principal",
            )
        })?;
        tx.commit().map_err(storage_err(
            "operator_revoke_commit_failed",
            "failed to commit operator principal revocation",
        ))?;
        Ok(principal)
    }

    pub fn delete_principal(
        &self,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<OperatorPrincipal> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_delete_tx_failed",
                "failed to begin operator delete transaction",
            ))?;

        let existing = Self::get_principal_conn(&tx, principal_id)?.ok_or_else(|| {
            VibexError::validation(
                "operator_principal_not_found",
                "operator principal was not found",
            )
        })?;
        if existing.status != OperatorPrincipalStatus::Revoked {
            return Err(VibexError::conflict(
                "operator_principal_must_be_revoked",
                "revoke the operator principal before deleting it",
            ));
        }

        tx.execute_cached(
            "DELETE FROM operator_principals WHERE principal_id = ?1",
            params![principal_id.as_str()],
        )
        .map_err(storage_err(
            "operator_principal_delete_failed",
            "failed to delete operator principal",
        ))?;

        tx.commit().map_err(storage_err(
            "operator_delete_commit_failed",
            "failed to commit operator principal deletion",
        ))?;
        Ok(existing)
    }

    pub fn reveal_token_secret(
        &self,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<OperatorTokenSecret> {
        let conn = self.conn()?;
        let existing = Self::get_principal_conn(&conn, principal_id)?.ok_or_else(|| {
            VibexError::validation(
                "operator_principal_not_found",
                "operator principal was not found",
            )
        })?;
        if existing.status == OperatorPrincipalStatus::Revoked {
            return Err(VibexError::conflict(
                "operator_principal_revoked",
                "cannot reveal token secret for a revoked operator principal",
            ));
        }
        let now_ms = unix_timestamp_ms();
        let row: Option<(String, String)> = conn
            .query_row_cached(
                "
                SELECT token_id, token_secret
                FROM operator_tokens
                WHERE principal_id = ?1
                  AND revoked_at_ms IS NULL
                  AND token_secret IS NOT NULL
                  AND (expires_at_ms IS NULL OR expires_at_ms > ?2)
                ORDER BY created_at_ms DESC, rowid DESC
                LIMIT 1
                ",
                params![principal_id.as_str(), now_ms],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage_err(
                "operator_token_reveal_failed",
                "failed to load operator token secret",
            ))?;
        let Some((token_id_raw, secret)) = row.filter(|(_, s)| !s.trim().is_empty()) else {
            return Err(VibexError::validation(
                "operator_token_secret_unavailable",
                "no stored token secret is available for this principal; rotate the token to generate a viewable secret",
            ));
        };
        let token_id = OperatorTokenId::parse(token_id_raw).map_err(|err| {
            VibexError::storage(
                "operator_token_id_corrupt",
                format!("corrupt operator token id: {err}"),
            )
        })?;
        Ok(OperatorTokenSecret {
            principal_id: principal_id.clone(),
            token_id,
            secret,
        })
    }

    pub fn list_tokens_for_principal(
        &self,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<Vec<OperatorTokenRecord>> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare_cached(
                "
                SELECT
                    token_id, principal_id, token_hash,
                    created_at_ms, expires_at_ms, last_used_at_ms, revoked_at_ms
                FROM operator_tokens
                WHERE principal_id = ?1
                ORDER BY created_at_ms DESC, rowid DESC
                ",
            )
            .map_err(storage_err(
                "operator_token_list_failed",
                "failed to prepare operator token query",
            ))?;
        let rows = stmt
            .query_map(params![principal_id.as_str()], |row| {
                map_token_from_offset(row, 0)
            })
            .map_err(storage_err(
                "operator_token_list_failed",
                "failed to list operator tokens",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "operator_token_decode_failed",
                "failed to decode operator token",
            ))?);
        }
        Ok(out)
    }

    pub fn list_webhook_targets(&self, now_ms: i64) -> VibexResult<Vec<OperatorWebhookTarget>> {
        let conn = self.conn()?;
        let active = enum_to_db(&OperatorPrincipalStatus::Active)?;
        let mut stmt = conn
            .prepare_cached(
                "
                SELECT
                    principal_id, display_name, scopes_json, workspace_allowlist_json,
                    agent_allowlist_json, status, approval_policy_json,
                    rate_limit_per_minute, webhook_url, webhook_secret,
                    webhook_failures, last_acked_seq, created_at_ms,
                    updated_at_ms, expires_at_ms
                FROM operator_principals
                WHERE status = ?1
                  AND expires_at_ms > ?2
                  AND webhook_url IS NOT NULL
                  AND webhook_url != ''
                ",
            )
            .map_err(storage_err(
                "operator_webhook_targets_failed",
                "failed to prepare operator webhook targets query",
            ))?;
        let rows = stmt
            .query_map(params![active, now_ms], |row| {
                let principal = map_principal_from_offset(row, 0)?;
                let webhook_url: String = row.get(8)?;
                let webhook_secret: Option<String> = row.get(9)?;
                Ok(OperatorWebhookTarget {
                    principal,
                    webhook_url,
                    webhook_secret,
                })
            })
            .map_err(storage_err(
                "operator_webhook_targets_failed",
                "failed to query operator webhook targets",
            ))?;
        let mut targets = Vec::new();
        for row in rows {
            let target = row.map_err(storage_err(
                "operator_webhook_target_decode_failed",
                "failed to decode operator webhook target",
            ))?;
            if target.principal.has_scope(OperatorScope::EventsRead) {
                targets.push(target);
            }
        }
        Ok(targets)
    }

    pub fn record_webhook_delivery_outcome(
        &self,
        principal_id: &OperatorPrincipalId,
        delivered_seq: Option<u64>,
        succeeded: bool,
        disable_after_failures: u32,
    ) -> VibexResult<()> {
        let mut conn = self.conn()?;
        let now_ms = unix_timestamp_ms();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_webhook_outcome_tx_failed",
                "failed to begin operator webhook outcome transaction",
            ))?;
        if succeeded {
            if let Some(seq) = delivered_seq {
                tx.execute_cached(
                    "
                    UPDATE operator_principals
                    SET webhook_failures = 0,
                        last_acked_seq = MAX(last_acked_seq, ?2),
                        updated_at_ms = ?3
                    WHERE principal_id = ?1
                    ",
                    params![principal_id.as_str(), seq as i64, now_ms],
                )
                .map_err(storage_err(
                    "operator_webhook_ack_failed",
                    "failed to record successful operator webhook delivery",
                ))?;
            } else {
                tx.execute_cached(
                    "
                    UPDATE operator_principals
                    SET webhook_failures = 0,
                        updated_at_ms = ?2
                    WHERE principal_id = ?1
                    ",
                    params![principal_id.as_str(), now_ms],
                )
                .map_err(storage_err(
                    "operator_webhook_ack_failed",
                    "failed to reset operator webhook failures",
                ))?;
            }
        } else {
            tx.execute_cached(
                "
                UPDATE operator_principals
                SET webhook_failures = webhook_failures + 1,
                    webhook_url = CASE
                        WHEN webhook_failures + 1 >= ?2 THEN NULL
                        ELSE webhook_url
                    END,
                    updated_at_ms = ?3
                WHERE principal_id = ?1
                ",
                params![
                    principal_id.as_str(),
                    i64::from(disable_after_failures.max(1)),
                    now_ms,
                ],
            )
            .map_err(storage_err(
                "operator_webhook_failure_failed",
                "failed to record failed operator webhook delivery",
            ))?;
        }
        tx.commit().map_err(storage_err(
            "operator_webhook_outcome_commit_failed",
            "failed to commit operator webhook outcome",
        ))?;
        Ok(())
    }

    pub fn reserve_or_replay_idempotency(
        &self,
        principal_id: &OperatorPrincipalId,
        tool_name: &str,
        idempotency_key: &str,
        payload_fingerprint: &str,
        now_ms: i64,
    ) -> VibexResult<OperatorIdempotencyOutcome> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_idempotency_tx_failed",
                "failed to begin operator idempotency transaction",
            ))?;
        let existing: Option<(String, Option<String>)> = tx
            .query_row_cached(
                "
                SELECT payload_fingerprint, response_json
                FROM operator_idempotency
                WHERE principal_id = ?1 AND tool_name = ?2 AND idempotency_key = ?3
                ",
                params![principal_id.as_str(), tool_name, idempotency_key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage_err(
                "operator_idempotency_lookup_failed",
                "failed to look up operator idempotency record",
            ))?;

        if let Some((stored_fp, response_json)) = existing {
            if stored_fp != payload_fingerprint {
                return Err(VibexError::conflict(
                    "operator_idempotency_payload_conflict",
                    "idempotencyKey was already used with a different request payload",
                ));
            }
            if let Some(raw_json) = response_json {
                let value: serde_json::Value = json_from_db(raw_json)?;
                return Ok(OperatorIdempotencyOutcome::Replay(value));
            }
            return Err(VibexError::conflict(
                "operator_idempotency_in_flight",
                "an identical request with this idempotencyKey is currently in flight",
            ));
        }

        tx.execute_cached(
            "
            INSERT INTO operator_idempotency (
                principal_id, tool_name, idempotency_key,
                payload_fingerprint, response_json, created_at_ms
            )
            VALUES (?1, ?2, ?3, ?4, NULL, ?5)
            ",
            params![
                principal_id.as_str(),
                tool_name,
                idempotency_key,
                payload_fingerprint,
                now_ms,
            ],
        )
        .map_err(storage_err(
            "operator_idempotency_reserve_failed",
            "failed to reserve operator idempotency key",
        ))?;
        tx.commit().map_err(storage_err(
            "operator_idempotency_commit_failed",
            "failed to commit operator idempotency reservation",
        ))?;
        Ok(OperatorIdempotencyOutcome::Reserved)
    }

    pub fn store_idempotency_response(
        &self,
        principal_id: &OperatorPrincipalId,
        tool_name: &str,
        idempotency_key: &str,
        response: &serde_json::Value,
    ) -> VibexResult<()> {
        let mut conn = self.conn()?;
        let encoded = json_to_db(response)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_idempotency_store_tx_failed",
                "failed to begin operator idempotency store transaction",
            ))?;
        tx.execute_cached(
            "
            UPDATE operator_idempotency
            SET response_json = ?4
            WHERE principal_id = ?1 AND tool_name = ?2 AND idempotency_key = ?3
            ",
            params![principal_id.as_str(), tool_name, idempotency_key, encoded],
        )
        .map_err(storage_err(
            "operator_idempotency_store_failed",
            "failed to store operator idempotency response",
        ))?;
        tx.commit().map_err(storage_err(
            "operator_idempotency_store_commit_failed",
            "failed to commit operator idempotency response",
        ))?;
        Ok(())
    }

    pub fn release_idempotency_reservation(
        &self,
        principal_id: &OperatorPrincipalId,
        tool_name: &str,
        idempotency_key: &str,
    ) -> VibexResult<()> {
        let conn = self.conn()?;
        conn.execute_cached(
            "
            DELETE FROM operator_idempotency
            WHERE principal_id = ?1
              AND tool_name = ?2
              AND idempotency_key = ?3
              AND response_json IS NULL
            ",
            params![principal_id.as_str(), tool_name, idempotency_key],
        )
        .map_err(storage_err(
            "operator_idempotency_release_failed",
            "failed to release failed operator idempotency reservation",
        ))?;
        Ok(())
    }

    pub fn append_event(
        &self,
        kind: OperatorEventKind,
        session_id: Option<VibexSessionId>,
        workspace_root: Option<String>,
        agent_id: Option<String>,
        payload: serde_json::Value,
    ) -> VibexResult<OperatorEvent> {
        let mut conn = self.conn()?;
        let now_ms = unix_timestamp_ms();
        let kind_str = enum_to_db(&kind)?;
        let payload_json = json_to_db(&payload)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_event_tx_failed",
                "failed to begin operator event transaction",
            ))?;
        tx.execute_cached(
            "
            INSERT INTO operator_events (
                kind, session_id, workspace_root, agent_id, payload_json, created_at_ms
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ",
            params![
                kind_str,
                session_id.as_ref().map(VibexSessionId::as_str),
                workspace_root.as_deref(),
                agent_id.as_deref(),
                payload_json,
                now_ms,
            ],
        )
        .map_err(storage_err(
            "operator_event_insert_failed",
            "failed to insert operator event",
        ))?;
        let seq = tx.last_insert_rowid().max(0) as u64;
        tx.commit().map_err(storage_err(
            "operator_event_commit_failed",
            "failed to commit operator event",
        ))?;
        Ok(OperatorEvent {
            seq,
            kind,
            session_id,
            workspace_root,
            agent_id,
            payload,
            created_at_ms: now_ms,
        })
    }

    pub fn poll_events(
        &self,
        principal: &OperatorPrincipal,
        request: &OperatorPollEventsRequest,
    ) -> VibexResult<OperatorEventPollResponse> {
        let mut conn = self.conn()?;
        let pruned_through_seq: i64 = conn
            .query_row_cached(
                "SELECT pruned_through_seq FROM operator_config WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_err(
                "operator_pruned_seq_failed",
                "failed to read operator pruned sequence watermark",
            ))?
            .unwrap_or(0);
        let pruned_seq = pruned_through_seq.max(0) as u64;

        let effective_after = request.since_seq.unwrap_or(principal.last_acked_seq);
        let reset_required = effective_after > 0 && effective_after < pruned_seq;
        let query_after = if reset_required {
            pruned_seq
        } else {
            effective_after
        };

        let limit = usize::try_from(request.limit.unwrap_or(100))
            .unwrap_or(100)
            .clamp(1, 500);
        let mut events = Vec::with_capacity(limit);
        let mut scan_cursor = query_after;
        let batch_size = (limit * 4).clamp(64, 1000) as i64;

        loop {
            let mut stmt = conn
                .prepare_cached(
                    "
                    SELECT seq, kind, session_id, workspace_root, agent_id, payload_json, created_at_ms
                    FROM operator_events
                    WHERE seq > ?1
                    ORDER BY seq ASC
                    LIMIT ?2
                    ",
                )
                .map_err(storage_err(
                    "operator_events_query_failed",
                    "failed to prepare operator events query",
                ))?;
            let rows = stmt
                .query_map(params![scan_cursor as i64, batch_size], map_operator_event)
                .map_err(storage_err(
                    "operator_events_query_failed",
                    "failed to query operator events",
                ))?;

            let mut fetched = 0usize;
            for row in rows {
                let event = row.map_err(storage_err(
                    "operator_event_decode_failed",
                    "failed to decode operator event",
                ))?;
                fetched += 1;
                scan_cursor = event.seq;

                if !event_visible_to_principal(&event, principal) {
                    continue;
                }
                events.push(event);
                if events.len() == limit {
                    break;
                }
            }

            if events.len() == limit || fetched < batch_size as usize {
                break;
            }
        }

        let next_seq = events
            .last()
            .map(|e| e.seq)
            .unwrap_or_else(|| query_after.max(scan_cursor));

        if request.ack && next_seq > principal.last_acked_seq {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(storage_err(
                    "operator_ack_seq_tx_failed",
                    "failed to begin operator ack cursor transaction",
                ))?;
            tx.execute_cached(
                "
                UPDATE operator_principals
                SET last_acked_seq = MAX(last_acked_seq, ?2),
                    updated_at_ms = ?3
                WHERE principal_id = ?1
                ",
                params![
                    principal.principal_id.as_str(),
                    next_seq as i64,
                    unix_timestamp_ms(),
                ],
            )
            .map_err(storage_err(
                "operator_ack_seq_failed",
                "failed to advance operator event ack cursor",
            ))?;
            tx.commit().map_err(storage_err(
                "operator_ack_seq_commit_failed",
                "failed to commit operator event ack cursor",
            ))?;
        }

        Ok(OperatorEventPollResponse {
            events,
            next_seq,
            reset_required,
        })
    }

    pub fn get_bridge_task_event_cursor(&self) -> VibexResult<i64> {
        self.with_read_connection(|conn| {
            let mut stmt = conn
                .prepare_cached("SELECT bridge_task_event_cursor FROM operator_config WHERE id = 1")
                .map_err(storage_err(
                    "operator_bridge_cursor_load_failed",
                    "failed to prepare operator bridge task event cursor query",
                ))?;
            let cursor: Option<i64> =
                stmt.query_row([], |row| row.get(0))
                    .optional()
                    .map_err(storage_err(
                        "operator_bridge_cursor_load_failed",
                        "failed to load operator bridge task event cursor",
                    ))?;
            Ok(cursor.unwrap_or(0))
        })
    }

    pub fn set_bridge_task_event_cursor(&self, cursor: i64) -> VibexResult<()> {
        let mut conn = self.conn()?;
        let now_ms = unix_timestamp_ms();
        let default_cfg_json = json_to_db(&OperatorConfig::default())?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_bridge_cursor_tx_failed",
                "failed to begin operator bridge cursor transaction",
            ))?;
        tx.execute_cached(
            "
            INSERT INTO operator_config (id, config_json, pruned_through_seq, bridge_task_event_cursor, updated_at_ms)
            VALUES (1, ?1, 0, ?2, ?3)
            ON CONFLICT(id) DO UPDATE SET
                bridge_task_event_cursor = MAX(operator_config.bridge_task_event_cursor, excluded.bridge_task_event_cursor),
                updated_at_ms = excluded.updated_at_ms
            ",
            params![default_cfg_json, cursor, now_ms],
        )
        .map_err(storage_err(
            "operator_bridge_cursor_save_failed",
            "failed to update operator bridge task event cursor",
        ))?;
        tx.commit().map_err(storage_err(
            "operator_bridge_cursor_commit_failed",
            "failed to commit operator bridge task event cursor",
        ))?;
        Ok(())
    }

    pub fn append_audit(&self, record: &OperatorAuditRecord) -> VibexResult<()> {
        let mut conn = self.conn()?;
        let outcome_str = enum_to_db(&record.outcome)?;
        let summary_json = json_to_db(&record.summary)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_audit_tx_failed",
                "failed to begin operator audit transaction",
            ))?;
        tx.execute_cached(
            "
            INSERT INTO operator_audit_logs (
                audit_id, principal_id, tool_name, session_id, outcome,
                error_code, duration_ms, summary_json, created_at_ms
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ",
            params![
                record.audit_id.as_str(),
                record
                    .principal_id
                    .as_ref()
                    .map(OperatorPrincipalId::as_str),
                record.tool_name.as_str(),
                record.session_id.as_ref().map(VibexSessionId::as_str),
                outcome_str,
                record.error_code.as_deref(),
                record.duration_ms as i64,
                summary_json,
                record.created_at_ms,
            ],
        )
        .map_err(storage_err(
            "operator_audit_insert_failed",
            "failed to insert operator audit record",
        ))?;
        tx.commit().map_err(storage_err(
            "operator_audit_commit_failed",
            "failed to commit operator audit record",
        ))?;
        Ok(())
    }

    pub fn list_audit(
        &self,
        request: &OperatorAuditListRequest,
    ) -> VibexResult<Vec<OperatorAuditRecord>> {
        let conn = self.conn()?;
        let limit = i64::from(request.limit.unwrap_or(100)).clamp(1, 500);
        let mut stmt = conn
            .prepare_cached(
                "
                SELECT
                    audit_id, principal_id, tool_name, session_id, outcome,
                    error_code, duration_ms, summary_json, created_at_ms
                FROM operator_audit_logs
                WHERE (?1 IS NULL OR principal_id = ?1)
                ORDER BY created_at_ms DESC, audit_id DESC
                LIMIT ?2
                ",
            )
            .map_err(storage_err(
                "operator_audit_list_failed",
                "failed to prepare operator audit query",
            ))?;
        let rows = stmt
            .query_map(
                params![
                    request
                        .principal_id
                        .as_ref()
                        .map(OperatorPrincipalId::as_str),
                    limit,
                ],
                map_audit_record,
            )
            .map_err(storage_err(
                "operator_audit_list_failed",
                "failed to query operator audit logs",
            ))?;
        let mut records = Vec::new();
        for row in rows {
            records.push(row.map_err(storage_err(
                "operator_audit_decode_failed",
                "failed to decode operator audit record",
            ))?);
        }
        Ok(records)
    }

    pub fn prune_expired(
        &self,
        now_ms: i64,
        event_retention_days: u32,
        audit_retention_days: u32,
    ) -> VibexResult<OperatorPruneSummary> {
        let mut conn = self.conn()?;
        let event_cutoff_ms =
            now_ms.saturating_sub(i64::from(event_retention_days.max(1)) * MS_PER_DAY);
        let audit_cutoff_ms =
            now_ms.saturating_sub(i64::from(audit_retention_days.max(1)) * MS_PER_DAY);
        let idempotency_cutoff_ms = now_ms.saturating_sub(IDEMPOTENCY_RETENTION_MS);

        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "operator_prune_tx_failed",
                "failed to begin operator prune transaction",
            ))?;

        let expired_tokens = tx
            .execute_cached(
                "
                DELETE FROM operator_tokens
                WHERE revoked_at_ms IS NOT NULL
                  AND revoked_at_ms < ?1
                ",
                params![audit_cutoff_ms],
            )
            .map_err(storage_err(
                "operator_prune_tokens_failed",
                "failed to delete old revoked operator tokens",
            ))?;

        let max_prunable_seq: Option<i64> = tx
            .query_row_cached(
                "SELECT MAX(seq) FROM operator_events WHERE created_at_ms < ?1",
                params![event_cutoff_ms],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_err(
                "operator_prune_events_seq_failed",
                "failed to inspect prunable operator event sequence",
            ))?
            .flatten();

        let pruned_events = if let Some(seq_watermark) = max_prunable_seq {
            let deleted = tx
                .execute_cached(
                    "DELETE FROM operator_events WHERE seq <= ?1",
                    params![seq_watermark],
                )
                .map_err(storage_err(
                    "operator_prune_events_failed",
                    "failed to delete expired operator events",
                ))?;
            let default_cfg_json = json_to_db(&OperatorConfig::default())?;
            tx.execute_cached(
                "
                INSERT INTO operator_config (id, config_json, pruned_through_seq, bridge_task_event_cursor, updated_at_ms)
                VALUES (1, ?1, ?2, 0, ?3)
                ON CONFLICT(id) DO UPDATE SET
                    pruned_through_seq = MAX(operator_config.pruned_through_seq, excluded.pruned_through_seq),
                    updated_at_ms = excluded.updated_at_ms
                ",
                params![default_cfg_json, seq_watermark, now_ms],
            )
            .map_err(storage_err(
                "operator_prune_watermark_failed",
                "failed to advance operator pruned sequence watermark",
            ))?;
            deleted
        } else {
            0
        };

        let pruned_audits = tx
            .execute_cached(
                "DELETE FROM operator_audit_logs WHERE created_at_ms < ?1",
                params![audit_cutoff_ms],
            )
            .map_err(storage_err(
                "operator_prune_audits_failed",
                "failed to delete expired operator audit logs",
            ))?;

        let pruned_idempotency = tx
            .execute_cached(
                "DELETE FROM operator_idempotency WHERE created_at_ms < ?1",
                params![idempotency_cutoff_ms],
            )
            .map_err(storage_err(
                "operator_prune_idempotency_failed",
                "failed to delete expired operator idempotency entries",
            ))?;

        tx.commit().map_err(storage_err(
            "operator_prune_commit_failed",
            "failed to commit operator retention pruning",
        ))?;

        Ok(OperatorPruneSummary {
            pruned_events,
            pruned_audits,
            pruned_idempotency,
            expired_tokens,
        })
    }
}

pub fn event_visible_to_principal(event: &OperatorEvent, principal: &OperatorPrincipal) -> bool {
    if !principal.workspace_allowlist.is_empty() {
        let Some(ref ws) = event.workspace_root else {
            return false;
        };
        if !principal.allows_workspace(ws) {
            return false;
        }
    }
    if !principal.agent_allowlist.is_empty() {
        let Some(ref agent) = event.agent_id else {
            return false;
        };
        if !principal.allows_agent(agent) {
            return false;
        }
    }
    true
}

pub fn fingerprint_operator_payload(tool_name: &str, args: &serde_json::Value) -> String {
    let canonical = canonicalize_json(args);
    let mut hasher = Sha256::new();
    hasher.update(tool_name.as_bytes());
    hasher.update(b":");
    if let Ok(bytes) = serde_json::to_vec(&canonical) {
        hasher.update(&bytes);
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn canonicalize_json(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = serde_json::Map::new();
            for key in keys {
                if key == "idempotencyKey" {
                    continue;
                }
                if let Some(child) = map.get(key) {
                    sorted.insert(key.clone(), canonicalize_json(child));
                }
            }
            serde_json::Value::Object(sorted)
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(canonicalize_json).collect())
        }
        other => other.clone(),
    }
}

fn generate_operator_secret() -> (String, String) {
    let u1 = uuid::Uuid::new_v4().simple().to_string();
    let u2 = uuid::Uuid::new_v4().simple().to_string();
    let secret = format!("vbx_op_{u1}{u2}");
    let hash = operator_token_hash(&secret);
    (secret, hash)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn clean_string_list(items: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn validate_webhook_url(raw: &str) -> VibexResult<()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err(VibexError::validation(
            "operator_webhook_url_invalid",
            "operator webhookUrl must start with https:// or http://",
        ));
    }
    Ok(())
}

fn map_principal_from_offset(row: &Row<'_>, offset: usize) -> rusqlite::Result<OperatorPrincipal> {
    let principal_id = parse_id_sql(row.get(offset)?, OperatorPrincipalId::parse)?;
    let display_name: String = row.get(offset + 1)?;
    let scopes: Vec<OperatorScope> = json_from_db_sql(row.get(offset + 2)?)?;
    let workspace_allowlist: Vec<String> = json_from_db_sql(row.get(offset + 3)?)?;
    let agent_allowlist: Vec<String> = json_from_db_sql(row.get(offset + 4)?)?;
    let status: OperatorPrincipalStatus = enum_from_db_sql(row.get(offset + 5)?)?;
    let approval_policy: Option<OperatorApprovalPolicy> =
        optional_json_from_db_sql(row.get(offset + 6)?)?;
    let rate_limit: Option<i64> = row.get(offset + 7)?;
    let webhook_url: Option<String> = row.get(offset + 8)?;
    let webhook_secret: Option<String> = row.get(offset + 9)?;
    let webhook_failures: i64 = row.get(offset + 10)?;
    let last_acked_seq: i64 = row.get(offset + 11)?;
    let created_at_ms: i64 = row.get(offset + 12)?;
    let updated_at_ms: i64 = row.get(offset + 13)?;
    let expires_at_ms: i64 = row.get(offset + 14)?;

    Ok(OperatorPrincipal {
        principal_id,
        display_name,
        scopes,
        workspace_allowlist,
        agent_allowlist,
        status,
        approval_policy,
        rate_limit_per_minute: rate_limit.and_then(|v| u32::try_from(v).ok()),
        webhook_url,
        has_webhook_secret: webhook_secret.as_deref().is_some_and(|s| !s.is_empty()),
        webhook_failures: webhook_failures.max(0) as u32,
        last_acked_seq: last_acked_seq.max(0) as u64,
        created_at_ms,
        updated_at_ms,
        expires_at_ms,
        token_preview: None,
        can_reveal_secret: false,
    })
}

fn map_token_from_offset(row: &Row<'_>, offset: usize) -> rusqlite::Result<OperatorTokenRecord> {
    Ok(OperatorTokenRecord {
        token_id: parse_id_sql(row.get(offset)?, OperatorTokenId::parse)?,
        principal_id: parse_id_sql(row.get(offset + 1)?, OperatorPrincipalId::parse)?,
        token_hash: row.get(offset + 2)?,
        created_at_ms: row.get(offset + 3)?,
        expires_at_ms: row.get(offset + 4)?,
        last_used_at_ms: row.get(offset + 5)?,
        revoked_at_ms: row.get(offset + 6)?,
    })
}

fn map_operator_event(row: &Row<'_>) -> rusqlite::Result<OperatorEvent> {
    let seq: i64 = row.get(0)?;
    let kind: OperatorEventKind = enum_from_db_sql(row.get(1)?)?;
    let session_id = parse_optional_id_sql(row.get(2)?, VibexSessionId::parse)?;
    let workspace_root: Option<String> = row.get(3)?;
    let agent_id: Option<String> = row.get(4)?;
    let payload: serde_json::Value = json_from_db_sql(row.get(5)?)?;
    let created_at_ms: i64 = row.get(6)?;

    Ok(OperatorEvent {
        seq: seq.max(0) as u64,
        kind,
        session_id,
        workspace_root,
        agent_id,
        payload,
        created_at_ms,
    })
}

fn map_audit_record(row: &Row<'_>) -> rusqlite::Result<OperatorAuditRecord> {
    let audit_id = parse_id_sql(row.get(0)?, OperatorAuditId::parse)?;
    let principal_id = parse_optional_id_sql(row.get(1)?, OperatorPrincipalId::parse)?;
    let tool_name: String = row.get(2)?;
    let session_id = parse_optional_id_sql(row.get(3)?, VibexSessionId::parse)?;
    let outcome: OperatorAuditOutcome = enum_from_db_sql(row.get(4)?)?;
    let error_code: Option<String> = row.get(5)?;
    let duration_ms: i64 = row.get(6)?;
    let summary: serde_json::Value = json_from_db_sql(row.get(7)?)?;
    let created_at_ms: i64 = row.get(8)?;

    Ok(OperatorAuditRecord {
        audit_id,
        principal_id,
        tool_name,
        session_id,
        outcome,
        error_code,
        duration_ms: duration_ms.max(0) as u64,
        summary,
        created_at_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests_support::cleanup;
    use vibex_core::OperatorPreset;

    fn temp_db_path(label: &str) -> PathBuf {
        let base = std::env::temp_dir();
        std::fs::create_dir_all(&base).unwrap();
        base.join(format!(
            "vibex_operator_db_{label}_{}.db",
            uuid::Uuid::new_v4().simple()
        ))
    }

    #[test]
    fn token_lifecycle_rotation_and_revocation() {
        let path = temp_db_path("tokens");
        let db = OperatorDb::open(&path).expect("open operator db");
        let cfg = db.load_config().expect("load default config");
        assert!(!cfg.enabled);

        let issued = db
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Build Bot".to_string(),
                preset: OperatorPreset::Operator,
                extra_scopes: vec![],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec!["/srv/repo".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                approval_policy: None,
                rate_limit_per_minute: Some(30),
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue token");

        let now = unix_timestamp_ms();
        let (authed_p, _) = db
            .authenticate_token(&issued.secret, now)
            .expect("authenticate issued token");
        assert_eq!(authed_p.principal_id, issued.principal.principal_id);
        assert!(issued.principal.can_reveal_secret);
        assert!(issued.principal.token_preview.is_some());

        let revealed = db
            .reveal_token_secret(&issued.principal.principal_id)
            .expect("reveal issued token secret");
        assert_eq!(revealed.secret, issued.secret);

        // Active principal cannot be deleted before revocation.
        let delete_err = db
            .delete_principal(&issued.principal.principal_id)
            .expect_err("active principal must be revoked before delete");
        assert_eq!(delete_err.code, "operator_principal_must_be_revoked");

        let rotated = db
            .rotate_token(&OperatorRotateTokenRequest {
                principal_id: issued.principal.principal_id.clone(),
                overlap_seconds: 5,
                extend_ttl_days: Some(14),
            })
            .expect("rotate token");
        assert_ne!(rotated.secret, issued.secret);
        assert!(db.authenticate_token(&issued.secret, now + 1_000).is_ok());
        assert!(db.authenticate_token(&issued.secret, now + 10_000).is_err());
        assert!(db.authenticate_token(&rotated.secret, now + 10_000).is_ok());

        let revealed_rotated = db
            .reveal_token_secret(&issued.principal.principal_id)
            .expect("reveal rotated token secret");
        assert_eq!(revealed_rotated.secret, rotated.secret);

        db.revoke_principal(&issued.principal.principal_id)
            .expect("revoke principal");
        assert!(
            db.authenticate_token(&rotated.secret, now + 10_000)
                .is_err()
        );
        assert!(
            db.reveal_token_secret(&issued.principal.principal_id)
                .is_err()
        );

        db.append_audit(&OperatorAuditRecord {
            audit_id: OperatorAuditId::new(),
            principal_id: Some(issued.principal.principal_id.clone()),
            tool_name: "vibex_list_sessions".to_string(),
            session_id: None,
            outcome: OperatorAuditOutcome::Ok,
            error_code: None,
            duration_ms: 4,
            summary: serde_json::json!({}),
            created_at_ms: now,
        })
        .expect("record audit");

        let deleted = db
            .delete_principal(&issued.principal.principal_id)
            .expect("delete revoked principal");
        assert_eq!(deleted.principal_id, issued.principal.principal_id);
        assert!(
            db.get_principal(&issued.principal.principal_id)
                .expect("lookup deleted principal")
                .is_none()
        );
        // Audit history survives principal deletion.
        let audits = db
            .list_audit(&OperatorAuditListRequest {
                principal_id: Some(issued.principal.principal_id.clone()),
                limit: Some(10),
            })
            .expect("list audit logs after delete");
        assert_eq!(audits.len(), 1);

        cleanup(path);
    }

    #[test]
    fn same_millisecond_token_rotation_prefers_latest_inserted_token() {
        let path = temp_db_path("same_ms_rotation");
        let db = OperatorDb::open(&path).expect("open operator db");

        let issued = db
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Fast Rotation Bot".to_string(),
                preset: OperatorPreset::Operator,
                extra_scopes: vec![],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec![],
                agent_allowlist: vec![],
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue token");

        let rotated = db
            .rotate_token(&OperatorRotateTokenRequest {
                principal_id: issued.principal.principal_id.clone(),
                overlap_seconds: 60,
                extend_ttl_days: Some(14),
            })
            .expect("rotate token");

        // Force both active tokens to share the exact same millisecond timestamp
        // so ordering must deterministically fall back to `rowid DESC`.
        {
            let conn = Connection::open(&path).expect("open raw sqlite");
            conn.execute(
                "UPDATE operator_tokens SET created_at_ms = ?1 WHERE principal_id = ?2",
                params![
                    issued.principal.created_at_ms,
                    issued.principal.principal_id.as_str()
                ],
            )
            .expect("normalize created_at_ms");
        }

        let revealed = db
            .reveal_token_secret(&issued.principal.principal_id)
            .expect("reveal latest rotated token secret");
        assert_eq!(revealed.token_id, rotated.token_id);
        assert_eq!(revealed.secret, rotated.secret);

        let principal = db
            .get_principal(&issued.principal.principal_id)
            .expect("load principal")
            .expect("principal exists");
        assert_eq!(
            principal.token_preview,
            Some(mask_operator_token_secret(&rotated.secret))
        );

        let listed = db
            .list_tokens_for_principal(&issued.principal.principal_id)
            .expect("list principal tokens");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].token_id, rotated.token_id);
        assert_eq!(listed[1].token_id, issued.token_id);

        cleanup(path);
    }

    #[test]
    fn issue_token_accepts_custom_scopes() {
        let path = temp_db_path("custom_scopes");
        let db = OperatorDb::open(&path).expect("open operator db");
        let issued = db
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Custom Scopes Bot".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![],
                custom_scopes: Some(vec![
                    OperatorScope::SessionsRead,
                    OperatorScope::ApprovalsResolve,
                ]),
                ttl_days: 7,
                workspace_allowlist: vec![],
                agent_allowlist: vec![],
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue custom scopes token");
        assert_eq!(
            issued.principal.scopes,
            vec![OperatorScope::SessionsRead, OperatorScope::ApprovalsResolve]
        );
        cleanup(path);
    }

    #[test]
    fn idempotency_detects_payload_mismatch_and_replays_matching_payload() {
        let path = temp_db_path("idempotency");
        let db = OperatorDb::open(&path).expect("open operator db");
        let principal_id = OperatorPrincipalId::new();
        let now = unix_timestamp_ms();

        let fp_a = fingerprint_operator_payload(
            "vibex_send_message",
            &serde_json::json!({"sessionId": "s1", "text": "hello", "idempotencyKey": "k1"}),
        );
        let fp_a_reordered = fingerprint_operator_payload(
            "vibex_send_message",
            &serde_json::json!({"text": "hello", "sessionId": "s1", "idempotencyKey": "k2"}),
        );
        assert_eq!(fp_a, fp_a_reordered);

        let fp_b = fingerprint_operator_payload(
            "vibex_send_message",
            &serde_json::json!({"sessionId": "s1", "text": "different"}),
        );

        let outcome = db
            .reserve_or_replay_idempotency(&principal_id, "vibex_send_message", "k1", &fp_a, now)
            .expect("reserve");
        assert_eq!(outcome, OperatorIdempotencyOutcome::Reserved);

        db.store_idempotency_response(
            &principal_id,
            "vibex_send_message",
            "k1",
            &serde_json::json!({"accepted": true}),
        )
        .expect("store response");

        let replay = db
            .reserve_or_replay_idempotency(&principal_id, "vibex_send_message", "k1", &fp_a, now)
            .expect("replay");
        assert_eq!(
            replay,
            OperatorIdempotencyOutcome::Replay(serde_json::json!({"accepted": true}))
        );

        let conflict = db
            .reserve_or_replay_idempotency(&principal_id, "vibex_send_message", "k1", &fp_b, now)
            .expect_err("payload mismatch must conflict");
        assert_eq!(conflict.code, "operator_idempotency_payload_conflict");

        cleanup(path);
    }

    #[test]
    fn poll_events_filters_by_allowlist_and_signals_reset_after_prune() {
        let path = temp_db_path("events");
        let db = OperatorDb::open(&path).expect("open operator db");
        let issued = db
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Scoped Reader".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue token");

        let ev1 = db
            .append_event(
                OperatorEventKind::SessionCreated,
                Some(VibexSessionId::new()),
                Some("/srv/forbidden".to_string()),
                Some("codex".to_string()),
                serde_json::json!({"n": 1}),
            )
            .unwrap();
        let ev2 = db
            .append_event(
                OperatorEventKind::SessionCreated,
                Some(VibexSessionId::new()),
                Some("/srv/allowed/sub".to_string()),
                Some("codex".to_string()),
                serde_json::json!({"n": 2}),
            )
            .unwrap();
        let _ev3 = db
            .append_event(
                OperatorEventKind::SessionCreated,
                Some(VibexSessionId::new()),
                Some("/srv/allowed/sub".to_string()),
                Some("claude-code".to_string()),
                serde_json::json!({"n": 3}),
            )
            .unwrap();

        let page = db
            .poll_events(
                &issued.principal,
                &OperatorPollEventsRequest {
                    since_seq: Some(0),
                    limit: Some(10),
                    ack: true,
                },
            )
            .expect("poll events");
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.events[0].seq, ev2.seq);
        assert!(!page.reset_required);

        let future = unix_timestamp_ms() + 10 * MS_PER_DAY;
        let pruned = db.prune_expired(future, 1, 180).expect("prune");
        assert_eq!(pruned.pruned_events, 3);

        let ev4 = db
            .append_event(
                OperatorEventKind::TurnCompleted,
                Some(VibexSessionId::new()),
                Some("/srv/allowed".to_string()),
                Some("codex".to_string()),
                serde_json::json!({"n": 4}),
            )
            .unwrap();
        let after_prune = db
            .poll_events(
                &issued.principal,
                &OperatorPollEventsRequest {
                    since_seq: Some(ev1.seq),
                    limit: Some(10),
                    ack: false,
                },
            )
            .expect("poll after prune");
        assert!(after_prune.reset_required);
        assert_eq!(after_prune.events.len(), 1);
        assert_eq!(after_prune.events[0].seq, ev4.seq);

        cleanup(path);
    }

    #[test]
    fn open_creates_missing_operator_tables_when_version_92_plus_occupied_by_other_branch() {
        let path = temp_db_path("branch_collision");
        {
            let mut conn = open_database(&path).expect("open raw db");
            crate::apply_migrations(&mut conn).expect("apply baseline migrations");
            // Simulate a database previously opened by a feature branch that
            // used migration versions 92..94 for unrelated tables and therefore
            // lacks any `operator_*` tables.
            conn.execute_batch(
                r#"
                DROP TABLE operator_idempotency;
                DROP TABLE operator_audit_logs;
                DROP TABLE operator_events;
                DROP TABLE operator_tokens;
                DROP TABLE operator_principals;
                DROP TABLE operator_config;
                UPDATE schema_migrations SET name = 'plugin_user_sources' WHERE version = 92;
                INSERT OR REPLACE INTO schema_migrations (version, name, applied_at_ms)
                    VALUES (93, 'plugin_user_source_kind', 1000),
                           (94, 'plugin_contribution_detail', 1001);
                "#,
            )
            .expect("simulate branch migration collision");
            assert!(crate::database_is_current(&conn).expect("check current"));
            assert!(!operator_tables_present(&conn).expect("tables absent"));
        }

        let db = OperatorDb::open(&path).expect("open operator db with colliding schema version");
        let cfg = db.load_config().expect("load default operator config");
        assert!(!cfg.enabled);

        let mut updated = cfg.clone();
        updated.enabled = true;
        let saved = db.save_config(&updated).expect("save operator config");
        assert!(saved.enabled);

        let conn = open_database(&path).expect("reopen raw db");
        assert!(operator_tables_present(&conn).expect("tables recreated"));
        let v92_name: String = conn
            .query_row(
                "SELECT name FROM schema_migrations WHERE version = 92",
                [],
                |row| row.get(0),
            )
            .expect("version 92 row preserved");
        assert_eq!(v92_name, "plugin_user_sources");

        cleanup(path);
    }

    #[test]
    fn legacy_approval_policy_migration_upgrades_legacy_escalate_once_and_preserves_custom_choices()
    {
        let path = temp_db_path("legacy_approval_policy_migration");
        let db = OperatorDb::open(&path).expect("open baseline operator db");

        let legacy_approver = db
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Legacy Approver".to_string(),
                preset: OperatorPreset::Approver,
                extra_scopes: vec![],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec![],
                agent_allowlist: vec![],
                approval_policy: Some(OperatorApprovalPolicy {
                    rules: vec![],
                    default_decision: OperatorApprovalDecision::Escalate,
                    elicitation_decision: OperatorApprovalDecision::Escalate,
                }),
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue legacy approver");

        let custom_rule_approver = db
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Custom Rule Approver".to_string(),
                preset: OperatorPreset::Approver,
                extra_scopes: vec![],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec![],
                agent_allowlist: vec![],
                approval_policy: Some(OperatorApprovalPolicy {
                    rules: vec![vibex_core::OperatorApprovalRule {
                        workspaces: vec!["/srv/app".to_string()],
                        agents: vec![],
                        risk_categories: vec![],
                        decision: OperatorApprovalDecision::Allow,
                        allow_session_grant: false,
                    }],
                    default_decision: OperatorApprovalDecision::Escalate,
                    elicitation_decision: OperatorApprovalDecision::Escalate,
                }),
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue custom rule approver");

        let deny_approver = db
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Deny Approver".to_string(),
                preset: OperatorPreset::Approver,
                extra_scopes: vec![],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec![],
                agent_allowlist: vec![],
                approval_policy: Some(OperatorApprovalPolicy {
                    rules: vec![],
                    default_decision: OperatorApprovalDecision::Deny,
                    elicitation_decision: OperatorApprovalDecision::Escalate,
                }),
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue deny approver");

        let observer = db
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Observer".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec![],
                agent_allowlist: vec![],
                approval_policy: Some(OperatorApprovalPolicy {
                    rules: vec![],
                    default_decision: OperatorApprovalDecision::Escalate,
                    elicitation_decision: OperatorApprovalDecision::Escalate,
                }),
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue observer");

        // Simulate a pre-migration database where the flag was 0.
        {
            let conn = open_database(&path).expect("open raw db");
            conn.execute(
                "UPDATE operator_config SET approval_policy_migrated_v1 = 0 WHERE id = 1",
                [],
            )
            .expect("reset migration flag");
        }

        let reopened = OperatorDb::open(&path).expect("reopen to run legacy migration");

        let migrated = reopened
            .get_principal(&legacy_approver.principal.principal_id)
            .expect("get legacy approver")
            .expect("legacy approver exists");
        let migrated_policy = migrated.approval_policy.expect("policy present");
        assert_eq!(
            migrated_policy.default_decision,
            OperatorApprovalDecision::Allow
        );
        assert_eq!(
            migrated_policy.elicitation_decision,
            OperatorApprovalDecision::Allow
        );

        let custom = reopened
            .get_principal(&custom_rule_approver.principal.principal_id)
            .expect("get custom approver")
            .expect("custom approver exists");
        let custom_policy = custom.approval_policy.expect("custom policy present");
        assert_eq!(
            custom_policy.default_decision,
            OperatorApprovalDecision::Escalate
        );
        assert_eq!(custom_policy.rules.len(), 1);

        let deny = reopened
            .get_principal(&deny_approver.principal.principal_id)
            .expect("get deny approver")
            .expect("deny approver exists");
        assert_eq!(
            deny.approval_policy.expect("deny policy").default_decision,
            OperatorApprovalDecision::Deny
        );

        let obs = reopened
            .get_principal(&observer.principal.principal_id)
            .expect("get observer")
            .expect("observer exists");
        assert_eq!(
            obs.approval_policy
                .expect("observer policy")
                .default_decision,
            OperatorApprovalDecision::Escalate
        );

        // Post-migration explicit Escalate choice must be preserved across restarts.
        reopened
            .update_principal(&OperatorUpdatePrincipalRequest {
                principal_id: legacy_approver.principal.principal_id.clone(),
                display_name: None,
                scopes: None,
                workspace_allowlist: None,
                agent_allowlist: None,
                approval_policy: Some(OperatorApprovalPolicy {
                    rules: vec![],
                    default_decision: OperatorApprovalDecision::Escalate,
                    elicitation_decision: OperatorApprovalDecision::Escalate,
                }),
                clear_approval_policy: false,
                rate_limit_per_minute: None,
                clear_rate_limit: false,
                webhook_url: None,
                clear_webhook: false,
                webhook_secret: None,
            })
            .expect("explicitly set back to escalate");

        let reopened_again = OperatorDb::open(&path).expect("reopen after explicit escalate");
        let preserved = reopened_again
            .get_principal(&legacy_approver.principal.principal_id)
            .expect("get preserved")
            .expect("preserved exists");
        assert_eq!(
            preserved
                .approval_policy
                .expect("preserved policy")
                .default_decision,
            OperatorApprovalDecision::Escalate
        );

        cleanup(path);
    }

    #[test]
    fn cached_read_connection_observes_updates_and_reopens_after_file_replacement() {
        let path = temp_db_path("cached_read_reopen");
        let db = OperatorDb::open(&path).expect("open operator db");

        // Warm the cached read connection across the periodic sync/bridge reads.
        let _ = db.load_config().expect("load initial config");
        assert!(
            db.list_principals()
                .expect("list initial principals")
                .is_empty()
        );
        assert_eq!(
            db.get_bridge_task_event_cursor()
                .expect("read initial bridge cursor"),
            0
        );

        // Subsequent writes on separate connections must remain visible to the cached reader.
        db.set_bridge_task_event_cursor(42)
            .expect("advance bridge cursor");
        assert_eq!(
            db.get_bridge_task_event_cursor()
                .expect("read updated bridge cursor"),
            42
        );

        // Replacing the database file in-place (new inode) must invalidate the cached reader.
        #[cfg(unix)]
        {
            let replacement = temp_db_path("cached_read_reopen_replacement");
            {
                let fresh = OperatorDb::open(&replacement).expect("open replacement operator db");
                fresh
                    .set_bridge_task_event_cursor(99)
                    .expect("set replacement bridge cursor");
            }
            let _ = std::fs::remove_file(format!("{}-wal", path.display()));
            let _ = std::fs::remove_file(format!("{}-shm", path.display()));
            std::fs::rename(&replacement, &path).expect("replace db file");
            let _ = std::fs::remove_file(format!("{}-wal", replacement.display()));
            let _ = std::fs::remove_file(format!("{}-shm", replacement.display()));
            assert_eq!(
                db.get_bridge_task_event_cursor()
                    .expect("reopen after replacement"),
                99
            );
            cleanup(replacement);
        }

        cleanup(path);
    }
}
