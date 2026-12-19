//! Persistence for Phase 1 cross-instance Bot orchestration in `vibex.db`
//! (schema migration 106).
//!
//! Stores runtime-owned peer instance registrations (`peer_instances`),
//! explicit Bot remote allowlist grants (`bot_remote_grants`), cross-instance
//! delegated worker ledger entries (`bot_remote_delegations`), and mirrored
//! remote approval requests for Approval Bubbling (`bot_remote_approvals`).

use rusqlite::{Connection, OptionalExtension, Row, params};
use vibex_core::{
    BotId, BotItemId, BotRemoteApprovalKind, BotRemoteApprovalRecord, BotRemoteApprovalStatus,
    BotRemoteDelegationKind, BotRemoteDelegationRecord, BotRemoteDelegationStatus, BotRemoteGrant,
    BotRemoteGrantKind, PeerInstanceRecord, PeerTransportKind, PeerTrustTier,
    SetBotRemoteGrantRequest, UpsertPeerInstanceRequest, VibexError, VibexResult, VibexSessionId,
    WorkspaceId, normalize_peer_instance_id, unix_timestamp_ms,
};

use crate::{migration_applied, parse_id_sql, parse_optional_id_sql, storage_err};

const PEER_ORCHESTRATION_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS peer_instances (
    instance_id TEXT PRIMARY KEY,
    server_id TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    transport_kind TEXT NOT NULL DEFAULT 'direct',
    endpoint_json TEXT NOT NULL DEFAULT '{}',
    credential_ref TEXT NOT NULL DEFAULT '',
    trust_tier TEXT NOT NULL DEFAULT 'same_owner',
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_peer_instances_enabled_updated
    ON peer_instances(enabled, updated_at_ms DESC);

CREATE TABLE IF NOT EXISTS bot_remote_grants (
    id TEXT PRIMARY KEY,
    bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    instance_id TEXT NOT NULL,
    grant_kind TEXT NOT NULL DEFAULT 'workspace_project',
    target_id TEXT,
    allow_code_mutation INTEGER NOT NULL DEFAULT 1,
    created_at_ms INTEGER NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_bot_remote_grants_unique
    ON bot_remote_grants(bot_id, instance_id, grant_kind, COALESCE(target_id, ''));

CREATE INDEX IF NOT EXISTS idx_bot_remote_grants_bot
    ON bot_remote_grants(bot_id, instance_id);

CREATE TABLE IF NOT EXISTS bot_remote_delegations (
    id TEXT PRIMARY KEY,
    bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    parent_session_id TEXT NOT NULL REFERENCES agent_sessions(session_id) ON DELETE CASCADE,
    item_id TEXT REFERENCES bot_items(id) ON DELETE SET NULL,
    instance_id TEXT NOT NULL,
    instance_label TEXT,
    remote_workspace_id TEXT NOT NULL,
    remote_session_id TEXT,
    remote_last_sequence INTEGER NOT NULL DEFAULT 0,
    idempotency_key TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL,
    title TEXT,
    summary TEXT,
    last_error TEXT,
    last_synced_at_ms INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    delegation_kind TEXT NOT NULL DEFAULT 'worker',
    trace_id TEXT,
    target_bot_id TEXT,
    target_bot_label TEXT
);

CREATE INDEX IF NOT EXISTS idx_bot_remote_delegations_bot_status
    ON bot_remote_delegations(bot_id, status, updated_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_bot_remote_delegations_instance_remote_sess
    ON bot_remote_delegations(instance_id, remote_session_id);

CREATE TABLE IF NOT EXISTS bot_remote_approvals (
    local_approval_id TEXT PRIMARY KEY,
    delegation_id TEXT NOT NULL REFERENCES bot_remote_delegations(id) ON DELETE CASCADE,
    bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    instance_id TEXT NOT NULL,
    remote_session_id TEXT NOT NULL,
    remote_request_id TEXT NOT NULL,
    approval_kind TEXT NOT NULL DEFAULT 'permission',
    payload_json TEXT NOT NULL DEFAULT '{}',
    status TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE (instance_id, remote_request_id)
);

CREATE INDEX IF NOT EXISTS idx_bot_remote_approvals_bot_status
    ON bot_remote_approvals(bot_id, status, created_at_ms DESC);
"#;

fn table_has_column(conn: &Connection, table: &str, column: &str) -> VibexResult<bool> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(storage_err(
            "migration_inspect_failed",
            "failed to inspect peer table columns",
        ))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(storage_err(
            "migration_inspect_failed",
            "failed to read peer table columns",
        ))?;
    for row in rows {
        if row.map_err(storage_err(
            "migration_inspect_failed",
            "failed to decode peer table column",
        ))? == column
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ensure_bot_remote_delegations_collaboration_columns(conn: &Connection) -> VibexResult<()> {
    let additions = [
        (
            "delegation_kind",
            "ALTER TABLE bot_remote_delegations ADD COLUMN delegation_kind TEXT NOT NULL DEFAULT 'worker'",
        ),
        (
            "trace_id",
            "ALTER TABLE bot_remote_delegations ADD COLUMN trace_id TEXT",
        ),
        (
            "target_bot_id",
            "ALTER TABLE bot_remote_delegations ADD COLUMN target_bot_id TEXT",
        ),
        (
            "target_bot_label",
            "ALTER TABLE bot_remote_delegations ADD COLUMN target_bot_label TEXT",
        ),
    ];
    for (col, ddl) in additions {
        if !table_has_column(conn, "bot_remote_delegations", col)? {
            conn.execute(ddl, []).map_err(storage_err(
                "migration_apply_failed",
                "failed to backfill bot_remote_delegations collaboration column",
            ))?;
        }
    }
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_bot_remote_delegations_trace_id ON bot_remote_delegations(trace_id)",
        [],
    )
    .map_err(storage_err(
        "migration_apply_failed",
        "failed to create bot_remote_delegations trace_id index",
    ))?;
    Ok(())
}

pub(crate) fn apply_bot_cross_instance_orchestration(
    conn: &mut Connection,
    applied: &mut Vec<String>,
) -> VibexResult<()> {
    const VERSION: i64 = 106;
    const NAME: &str = "bot_cross_instance_orchestration";
    if migration_applied(conn, VERSION)? {
        // Idempotent column backfill for databases migrated before P2 handoff
        // trace columns were added.
        ensure_bot_remote_delegations_collaboration_columns(conn)?;
        return Ok(());
    }

    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start bot cross-instance orchestration migration transaction",
    ))?;

    tx.execute_batch(PEER_ORCHESTRATION_SCHEMA_SQL)
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to create bot cross-instance orchestration tables",
        ))?;

    ensure_bot_remote_delegations_collaboration_columns(&tx)?;

    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record bot cross-instance orchestration migration",
    ))?;

    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit bot cross-instance orchestration migration",
    ))?;

    applied.push(format!("{VERSION}:{NAME}"));
    Ok(())
}

// ---------------------------------------------------------------------------
// PeerInstanceRepository
// ---------------------------------------------------------------------------

pub struct PeerInstanceRepository;

impl PeerInstanceRepository {
    pub fn upsert(
        conn: &Connection,
        request: &UpsertPeerInstanceRequest,
    ) -> VibexResult<PeerInstanceRecord> {
        let instance_id = normalize_peer_instance_id(&request.instance_id)
            .map_err(|msg| VibexError::validation("peer_instance_id_invalid", msg))?
            .ok_or_else(|| {
                VibexError::validation(
                    "peer_instance_id_invalid",
                    "local authority cannot be registered as a remote peer instance",
                )
            })?;
        let server_id = request.server_id.trim();
        if server_id.is_empty() {
            return Err(VibexError::validation(
                "peer_server_id_invalid",
                "peer server_id must not be empty",
            ));
        }
        let display_name = if request.display_name.trim().is_empty() {
            instance_id.clone()
        } else {
            request.display_name.trim().to_string()
        };
        let endpoint_json = serde_json::to_string(&request.endpoint_json).map_err(|err| {
            VibexError::validation(
                "peer_endpoint_invalid",
                format!("failed to serialize peer endpoint: {err}"),
            )
        })?;
        let now = unix_timestamp_ms();
        let existing_created: Option<i64> = conn
            .query_row(
                "SELECT created_at_ms FROM peer_instances WHERE instance_id = ?1",
                params![instance_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_err(
                "peer_instance_read_failed",
                "failed to query existing peer instance",
            ))?;
        let created_at_ms = existing_created.unwrap_or(now);

        conn.execute(
            "INSERT INTO peer_instances (
                instance_id, server_id, display_name, transport_kind,
                endpoint_json, credential_ref, trust_tier, enabled,
                created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(instance_id) DO UPDATE SET
                server_id = excluded.server_id,
                display_name = excluded.display_name,
                transport_kind = excluded.transport_kind,
                endpoint_json = excluded.endpoint_json,
                credential_ref = excluded.credential_ref,
                trust_tier = excluded.trust_tier,
                enabled = excluded.enabled,
                updated_at_ms = excluded.updated_at_ms",
            params![
                instance_id,
                server_id,
                display_name,
                request.transport_kind.as_str(),
                endpoint_json,
                request.credential_ref.trim(),
                request.trust_tier.as_str(),
                if request.enabled { 1i64 } else { 0i64 },
                created_at_ms,
                now,
            ],
        )
        .map_err(storage_err(
            "peer_instance_upsert_failed",
            "failed to upsert peer instance",
        ))?;

        Self::get(conn, &instance_id)?.ok_or_else(|| {
            VibexError::storage(
                "peer_instance_missing_after_upsert",
                "peer instance row disappeared immediately after upsert",
            )
        })
    }

    pub fn get(conn: &Connection, instance_id: &str) -> VibexResult<Option<PeerInstanceRecord>> {
        conn.query_row(
            "SELECT instance_id, server_id, display_name, transport_kind,
                    endpoint_json, credential_ref, trust_tier, enabled,
                    created_at_ms, updated_at_ms
             FROM peer_instances WHERE instance_id = ?1",
            params![instance_id],
            peer_instance_from_row,
        )
        .optional()
        .map_err(storage_err(
            "peer_instance_get_failed",
            "failed to load peer instance",
        ))
    }

    pub fn list(conn: &Connection, enabled_only: bool) -> VibexResult<Vec<PeerInstanceRecord>> {
        let sql = if enabled_only {
            "SELECT instance_id, server_id, display_name, transport_kind,
                    endpoint_json, credential_ref, trust_tier, enabled,
                    created_at_ms, updated_at_ms
             FROM peer_instances WHERE enabled = 1 ORDER BY updated_at_ms DESC, instance_id ASC"
        } else {
            "SELECT instance_id, server_id, display_name, transport_kind,
                    endpoint_json, credential_ref, trust_tier, enabled,
                    created_at_ms, updated_at_ms
             FROM peer_instances ORDER BY updated_at_ms DESC, instance_id ASC"
        };
        let mut stmt = conn.prepare(sql).map_err(storage_err(
            "peer_instance_list_failed",
            "failed to prepare peer instances query",
        ))?;
        let rows = stmt
            .query_map([], peer_instance_from_row)
            .map_err(storage_err(
                "peer_instance_list_failed",
                "failed to query peer instances",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "peer_instance_decode_failed",
                "failed to decode peer instance row",
            ))?);
        }
        Ok(out)
    }

    pub fn remove(conn: &Connection, instance_id: &str) -> VibexResult<bool> {
        let changed = conn
            .execute(
                "DELETE FROM peer_instances WHERE instance_id = ?1",
                params![instance_id],
            )
            .map_err(storage_err(
                "peer_instance_delete_failed",
                "failed to delete peer instance",
            ))?;
        Ok(changed > 0)
    }
}

fn peer_instance_from_row(row: &Row<'_>) -> rusqlite::Result<PeerInstanceRecord> {
    let transport_raw: String = row.get(3)?;
    let endpoint_raw: String = row.get(4)?;
    let trust_raw: String = row.get(6)?;
    let enabled: i64 = row.get(7)?;
    Ok(PeerInstanceRecord {
        instance_id: row.get(0)?,
        server_id: row.get(1)?,
        display_name: row.get(2)?,
        transport_kind: PeerTransportKind::parse(&transport_raw).unwrap_or_default(),
        endpoint_json: serde_json::from_str(&endpoint_raw).unwrap_or(serde_json::Value::Null),
        credential_ref: row.get(5)?,
        trust_tier: PeerTrustTier::parse(&trust_raw).unwrap_or_default(),
        enabled: enabled != 0,
        created_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
    })
}

// ---------------------------------------------------------------------------
// BotRemoteGrantRepository
// ---------------------------------------------------------------------------

pub struct BotRemoteGrantRepository;

impl BotRemoteGrantRepository {
    pub fn upsert(
        conn: &Connection,
        request: &SetBotRemoteGrantRequest,
    ) -> VibexResult<BotRemoteGrant> {
        let instance_id = normalize_peer_instance_id(&request.instance_id)
            .map_err(|msg| VibexError::validation("peer_instance_id_invalid", msg))?
            .ok_or_else(|| {
                VibexError::validation(
                    "peer_instance_id_invalid",
                    "local authority does not use remote grants",
                )
            })?;
        let target_id = request
            .target_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let now = unix_timestamp_ms();
        let existing_id: Option<String> = conn
            .query_row(
                "SELECT id FROM bot_remote_grants
                 WHERE bot_id = ?1 AND instance_id = ?2 AND grant_kind = ?3
                   AND COALESCE(target_id, '') = COALESCE(?4, '')",
                params![
                    request.bot_id.as_str(),
                    instance_id,
                    request.grant_kind.as_str(),
                    target_id.as_deref(),
                ],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_err(
                "bot_remote_grant_read_failed",
                "failed to query existing bot remote grant",
            ))?;

        let id = if let Some(existing_id) = existing_id {
            conn.execute(
                "UPDATE bot_remote_grants SET allow_code_mutation = ?1 WHERE id = ?2",
                params![
                    if request.allow_code_mutation {
                        1i64
                    } else {
                        0i64
                    },
                    existing_id
                ],
            )
            .map_err(storage_err(
                "bot_remote_grant_update_failed",
                "failed to update bot remote grant",
            ))?;
            existing_id
        } else {
            let new_id = format!("brg_{}", uuid::Uuid::new_v4().simple());
            conn.execute(
                "INSERT INTO bot_remote_grants (
                    id, bot_id, instance_id, grant_kind, target_id,
                    allow_code_mutation, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    new_id,
                    request.bot_id.as_str(),
                    instance_id,
                    request.grant_kind.as_str(),
                    target_id.as_deref(),
                    if request.allow_code_mutation {
                        1i64
                    } else {
                        0i64
                    },
                    now,
                ],
            )
            .map_err(storage_err(
                "bot_remote_grant_insert_failed",
                "failed to insert bot remote grant",
            ))?;
            new_id
        };

        Self::get(conn, &id)?.ok_or_else(|| {
            VibexError::storage(
                "bot_remote_grant_missing",
                "bot remote grant disappeared immediately after write",
            )
        })
    }

    pub fn get(conn: &Connection, id: &str) -> VibexResult<Option<BotRemoteGrant>> {
        conn.query_row(
            "SELECT id, bot_id, instance_id, grant_kind, target_id,
                    allow_code_mutation, created_at_ms
             FROM bot_remote_grants WHERE id = ?1",
            params![id],
            bot_remote_grant_from_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_remote_grant_get_failed",
            "failed to load bot remote grant",
        ))
    }

    pub fn list_for_bot(conn: &Connection, bot_id: &BotId) -> VibexResult<Vec<BotRemoteGrant>> {
        let mut stmt = conn
            .prepare(
                "SELECT id, bot_id, instance_id, grant_kind, target_id,
                        allow_code_mutation, created_at_ms
                 FROM bot_remote_grants
                 WHERE bot_id = ?1
                 ORDER BY instance_id ASC, created_at_ms ASC",
            )
            .map_err(storage_err(
                "bot_remote_grant_list_failed",
                "failed to prepare bot remote grants query",
            ))?;
        let rows = stmt
            .query_map(params![bot_id.as_str()], bot_remote_grant_from_row)
            .map_err(storage_err(
                "bot_remote_grant_list_failed",
                "failed to query bot remote grants",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_remote_grant_decode_failed",
                "failed to decode bot remote grant row",
            ))?);
        }
        Ok(out)
    }

    pub fn remove(conn: &Connection, grant_id: &str) -> VibexResult<bool> {
        let changed = conn
            .execute(
                "DELETE FROM bot_remote_grants WHERE id = ?1",
                params![grant_id],
            )
            .map_err(storage_err(
                "bot_remote_grant_delete_failed",
                "failed to delete bot remote grant",
            ))?;
        Ok(changed > 0)
    }

    /// Returns the matching `WorkspaceProject` grant (if any) authorizing
    /// `bot_id` to access `(instance_id, project_id)`.
    pub fn matching_workspace_project_grant(
        conn: &Connection,
        bot_id: &BotId,
        instance_id: &str,
        project_id: Option<&str>,
    ) -> VibexResult<Option<BotRemoteGrant>> {
        let grants = Self::list_for_bot(conn, bot_id)?;
        // Prefer exact project match over wildcard (`target_id == None`).
        if let Some(project_id) = project_id
            && let Some(exact) = grants.iter().find(|grant| {
                grant.grant_kind == BotRemoteGrantKind::WorkspaceProject
                    && grant.instance_id == instance_id
                    && grant.target_id.as_deref() == Some(project_id)
            })
        {
            return Ok(Some(exact.clone()));
        }
        Ok(grants.into_iter().find(|grant| {
            grant.grant_kind == BotRemoteGrantKind::WorkspaceProject
                && grant.instance_id == instance_id
                && grant.target_id.is_none()
        }))
    }

    /// Returns the matching `PeerBot` grant (if any) authorizing `bot_id` to
    /// collaborate with a remote Bot (`target_bot_id` or wildcard) on
    /// `instance_id`.
    pub fn matching_peer_bot_grant(
        conn: &Connection,
        bot_id: &BotId,
        instance_id: &str,
        target_bot_id: Option<&str>,
    ) -> VibexResult<Option<BotRemoteGrant>> {
        let grants = Self::list_for_bot(conn, bot_id)?;
        if let Some(target_bot_id) = target_bot_id
            && let Some(exact) = grants.iter().find(|grant| {
                grant.grant_kind == BotRemoteGrantKind::PeerBot
                    && grant.instance_id == instance_id
                    && grant.target_id.as_deref() == Some(target_bot_id)
            })
        {
            return Ok(Some(exact.clone()));
        }
        Ok(grants.into_iter().find(|grant| {
            grant.grant_kind == BotRemoteGrantKind::PeerBot
                && grant.instance_id == instance_id
                && grant.target_id.is_none()
        }))
    }
}

fn bot_remote_grant_from_row(row: &Row<'_>) -> rusqlite::Result<BotRemoteGrant> {
    let grant_kind_raw: String = row.get(3)?;
    let allow_code_mutation: i64 = row.get(5)?;
    Ok(BotRemoteGrant {
        id: row.get(0)?,
        bot_id: parse_id_sql(row.get::<_, String>(1)?, BotId::parse)?,
        instance_id: row.get(2)?,
        grant_kind: BotRemoteGrantKind::parse(&grant_kind_raw).unwrap_or_default(),
        target_id: row.get(4)?,
        allow_code_mutation: allow_code_mutation != 0,
        created_at_ms: row.get(6)?,
    })
}

// ---------------------------------------------------------------------------
// BotRemoteDelegationRepository
// ---------------------------------------------------------------------------

const REMOTE_DELEGATION_SELECT_COLS: &str =
    "id, bot_id, parent_session_id, item_id, instance_id, instance_label,
    remote_workspace_id, remote_session_id, remote_last_sequence,
    idempotency_key, status, title, summary, last_error,
    last_synced_at_ms, created_at_ms, updated_at_ms,
    delegation_kind, trace_id, target_bot_id, target_bot_label";

pub struct CreateBotRemoteDelegationInput<'a> {
    pub id: &'a str,
    pub bot_id: &'a BotId,
    pub parent_session_id: &'a VibexSessionId,
    pub item_id: Option<&'a BotItemId>,
    pub instance_id: &'a str,
    pub instance_label: Option<&'a str>,
    pub remote_workspace_id: &'a WorkspaceId,
    pub idempotency_key: &'a str,
    pub title: Option<&'a str>,
}

pub struct CreatePeerCollaborationLedgerInput<'a> {
    pub id: &'a str,
    pub bot_id: &'a BotId,
    pub parent_session_id: &'a VibexSessionId,
    pub item_id: Option<&'a BotItemId>,
    pub instance_id: &'a str,
    pub instance_label: Option<&'a str>,
    pub delegation_kind: BotRemoteDelegationKind,
    pub trace_id: &'a str,
    pub idempotency_key: &'a str,
    pub target_bot_id: &'a BotId,
    pub target_bot_label: Option<&'a str>,
    pub title: Option<&'a str>,
    pub initial_status: BotRemoteDelegationStatus,
}

pub struct BotRemoteDelegationRepository;

impl BotRemoteDelegationRepository {
    /// Atomically reserves a cross-instance delegation row keyed by
    /// `idempotency_key`. Returns `(record, created)` where `created == false`
    /// indicates an existing delegation matched the same idempotency key.
    pub fn reserve(
        conn: &Connection,
        input: &CreateBotRemoteDelegationInput<'_>,
    ) -> VibexResult<(BotRemoteDelegationRecord, bool)> {
        if let Some(existing) = Self::get_by_idempotency_key(conn, input.idempotency_key)? {
            return Ok((existing, false));
        }
        let now = unix_timestamp_ms();
        conn.execute(
            "INSERT INTO bot_remote_delegations (
                id, bot_id, parent_session_id, item_id, instance_id, instance_label,
                remote_workspace_id, remote_session_id, remote_last_sequence,
                idempotency_key, status, title, summary, last_error,
                last_synced_at_ms, created_at_ms, updated_at_ms,
                delegation_kind, trace_id, target_bot_id, target_bot_label
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, 0, ?8, ?9, ?10, NULL, NULL, ?11, ?11, ?11, 'worker', NULL, NULL, NULL)",
            params![
                input.id,
                input.bot_id.as_str(),
                input.parent_session_id.as_str(),
                input.item_id.map(BotItemId::as_str),
                input.instance_id,
                input.instance_label,
                input.remote_workspace_id.as_str(),
                input.idempotency_key,
                BotRemoteDelegationStatus::Dispatching.as_str(),
                input.title,
                now,
            ],
        )
        .map_err(storage_err(
            "bot_remote_delegation_insert_failed",
            "failed to reserve bot remote delegation",
        ))?;

        let record = Self::get(conn, input.id)?.ok_or_else(|| {
            VibexError::storage(
                "bot_remote_delegation_missing",
                "remote delegation row disappeared after insert",
            )
        })?;
        Ok((record, true))
    }

    /// Reserves a cross-instance Bot-to-Bot collaboration trace/handoff ledger row
    /// in `bot_remote_delegations`, keyed by `idempotency_key` and indexed by `trace_id`.
    pub fn reserve_peer_collaboration(
        conn: &Connection,
        input: &CreatePeerCollaborationLedgerInput<'_>,
    ) -> VibexResult<(BotRemoteDelegationRecord, bool)> {
        if let Some(existing) = Self::get_by_idempotency_key(conn, input.idempotency_key)? {
            return Ok((existing, false));
        }
        let now = unix_timestamp_ms();
        let placeholder_workspace_id =
            WorkspaceId::parse("workspace_peer_collab").unwrap_or_else(|_| WorkspaceId::new());
        conn.execute(
            "INSERT INTO bot_remote_delegations (
                id, bot_id, parent_session_id, item_id, instance_id, instance_label,
                remote_workspace_id, remote_session_id, remote_last_sequence,
                idempotency_key, status, title, summary, last_error,
                last_synced_at_ms, created_at_ms, updated_at_ms,
                delegation_kind, trace_id, target_bot_id, target_bot_label
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, 0, ?8, ?9, ?10, NULL, NULL, ?11, ?11, ?11, ?12, ?13, ?14, ?15)",
            params![
                input.id,
                input.bot_id.as_str(),
                input.parent_session_id.as_str(),
                input.item_id.map(BotItemId::as_str),
                input.instance_id,
                input.instance_label,
                placeholder_workspace_id.as_str(),
                input.idempotency_key,
                input.initial_status.as_str(),
                input.title,
                now,
                input.delegation_kind.as_str(),
                input.trace_id,
                input.target_bot_id.as_str(),
                input.target_bot_label,
            ],
        )
        .map_err(storage_err(
            "bot_remote_delegation_insert_failed",
            "failed to reserve peer collaboration ledger row",
        ))?;

        let record = Self::get(conn, input.id)?.ok_or_else(|| {
            VibexError::storage(
                "bot_remote_delegation_missing",
                "peer collaboration ledger row disappeared after insert",
            )
        })?;
        Ok((record, true))
    }

    pub fn get(conn: &Connection, id: &str) -> VibexResult<Option<BotRemoteDelegationRecord>> {
        let sql = format!(
            "SELECT {REMOTE_DELEGATION_SELECT_COLS} FROM bot_remote_delegations WHERE id = ?1"
        );
        conn.query_row(&sql, params![id], bot_remote_delegation_from_row)
            .optional()
            .map_err(storage_err(
                "bot_remote_delegation_get_failed",
                "failed to load bot remote delegation",
            ))
    }

    pub fn get_by_idempotency_key(
        conn: &Connection,
        idempotency_key: &str,
    ) -> VibexResult<Option<BotRemoteDelegationRecord>> {
        let sql = format!(
            "SELECT {REMOTE_DELEGATION_SELECT_COLS} FROM bot_remote_delegations WHERE idempotency_key = ?1"
        );
        conn.query_row(
            &sql,
            params![idempotency_key],
            bot_remote_delegation_from_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_remote_delegation_get_failed",
            "failed to look up remote delegation by idempotency key",
        ))
    }

    pub fn get_by_trace_id(
        conn: &Connection,
        trace_id: &str,
    ) -> VibexResult<Option<BotRemoteDelegationRecord>> {
        let sql = format!(
            "SELECT {REMOTE_DELEGATION_SELECT_COLS} FROM bot_remote_delegations
             WHERE trace_id = ?1
             ORDER BY updated_at_ms DESC LIMIT 1"
        );
        conn.query_row(&sql, params![trace_id], bot_remote_delegation_from_row)
            .optional()
            .map_err(storage_err(
                "bot_remote_delegation_get_failed",
                "failed to look up remote delegation by trace_id",
            ))
    }

    pub fn get_by_remote_session(
        conn: &Connection,
        instance_id: &str,
        remote_session_id: &VibexSessionId,
    ) -> VibexResult<Option<BotRemoteDelegationRecord>> {
        let sql = format!(
            "SELECT {REMOTE_DELEGATION_SELECT_COLS} FROM bot_remote_delegations
             WHERE instance_id = ?1 AND remote_session_id = ?2
             ORDER BY updated_at_ms DESC LIMIT 1"
        );
        conn.query_row(
            &sql,
            params![instance_id, remote_session_id.as_str()],
            bot_remote_delegation_from_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_remote_delegation_get_failed",
            "failed to look up remote delegation by remote session",
        ))
    }

    pub fn list(
        conn: &Connection,
        bot_id: Option<&BotId>,
        include_terminal: bool,
    ) -> VibexResult<Vec<BotRemoteDelegationRecord>> {
        let mut conditions: Vec<String> = Vec::new();
        if bot_id.is_some() {
            conditions.push("bot_id = ?1".to_string());
        }
        if !include_terminal {
            conditions.push("status NOT IN ('completed', 'failed', 'canceled')".to_string());
        }
        let where_clause = if conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conditions.join(" AND "))
        };
        let sql = format!(
            "SELECT {REMOTE_DELEGATION_SELECT_COLS}
             FROM bot_remote_delegations
             {where_clause}
             ORDER BY updated_at_ms DESC"
        );
        let mut stmt = conn.prepare(&sql).map_err(storage_err(
            "bot_remote_delegation_list_failed",
            "failed to prepare bot remote delegations query",
        ))?;
        let mut out = Vec::new();
        if let Some(bot_id) = bot_id {
            let rows = stmt
                .query_map(params![bot_id.as_str()], bot_remote_delegation_from_row)
                .map_err(storage_err(
                    "bot_remote_delegation_list_failed",
                    "failed to query bot remote delegations",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "bot_remote_delegation_decode_failed",
                    "failed to decode remote delegation row",
                ))?);
            }
        } else {
            let rows = stmt
                .query_map([], bot_remote_delegation_from_row)
                .map_err(storage_err(
                    "bot_remote_delegation_list_failed",
                    "failed to query bot remote delegations",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "bot_remote_delegation_decode_failed",
                    "failed to decode remote delegation row",
                ))?);
            }
        }
        Ok(out)
    }

    pub fn list_active_for_instance(
        conn: &Connection,
        instance_id: &str,
    ) -> VibexResult<Vec<BotRemoteDelegationRecord>> {
        let sql = format!(
            "SELECT {REMOTE_DELEGATION_SELECT_COLS}
             FROM bot_remote_delegations
             WHERE instance_id = ?1
               AND status NOT IN ('completed', 'failed', 'canceled')
             ORDER BY updated_at_ms DESC"
        );
        let mut stmt = conn.prepare(&sql).map_err(storage_err(
            "bot_remote_delegation_list_failed",
            "failed to prepare active remote delegations query",
        ))?;
        let rows = stmt
            .query_map(params![instance_id], bot_remote_delegation_from_row)
            .map_err(storage_err(
                "bot_remote_delegation_list_failed",
                "failed to query active remote delegations",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_remote_delegation_decode_failed",
                "failed to decode active remote delegation row",
            ))?);
        }
        Ok(out)
    }

    pub fn attach_remote_session(
        conn: &Connection,
        id: &str,
        remote_session_id: &VibexSessionId,
        status: BotRemoteDelegationStatus,
    ) -> VibexResult<BotRemoteDelegationRecord> {
        let now = unix_timestamp_ms();
        conn.execute(
            "UPDATE bot_remote_delegations
             SET remote_session_id = ?1, status = ?2, last_synced_at_ms = ?3, updated_at_ms = ?3
             WHERE id = ?4",
            params![remote_session_id.as_str(), status.as_str(), now, id],
        )
        .map_err(storage_err(
            "bot_remote_delegation_update_failed",
            "failed to attach remote session to delegation",
        ))?;
        Self::get(conn, id)?.ok_or_else(|| {
            VibexError::storage(
                "bot_remote_delegation_not_found",
                format!("remote delegation {id} not found"),
            )
        })
    }

    pub fn update_state(
        conn: &Connection,
        id: &str,
        status: BotRemoteDelegationStatus,
        remote_last_sequence: Option<i64>,
        summary: Option<&str>,
        last_error: Option<&str>,
    ) -> VibexResult<BotRemoteDelegationRecord> {
        let now = unix_timestamp_ms();
        conn.execute(
            "UPDATE bot_remote_delegations
             SET status = ?1,
                 remote_last_sequence = COALESCE(?2, remote_last_sequence),
                 summary = COALESCE(?3, summary),
                 last_error = ?4,
                 last_synced_at_ms = ?5,
                 updated_at_ms = ?5
             WHERE id = ?6",
            params![
                status.as_str(),
                remote_last_sequence,
                summary,
                last_error,
                now,
                id,
            ],
        )
        .map_err(storage_err(
            "bot_remote_delegation_update_failed",
            "failed to update remote delegation state",
        ))?;
        Self::get(conn, id)?.ok_or_else(|| {
            VibexError::storage(
                "bot_remote_delegation_not_found",
                format!("remote delegation {id} not found"),
            )
        })
    }

    /// Marks all non-terminal delegations targeting `instance_id` as
    /// `Disconnected` when the peer transport drops, preserving their
    /// `remote_session_id` and `remote_last_sequence` for reconciliation.
    pub fn mark_disconnected_for_instance(
        conn: &Connection,
        instance_id: &str,
    ) -> VibexResult<usize> {
        let now = unix_timestamp_ms();
        let changed = conn
            .execute(
                "UPDATE bot_remote_delegations
                 SET status = ?1, updated_at_ms = ?2
                 WHERE instance_id = ?3
                   AND status IN ('dispatching', 'running', 'blocked_approval')",
                params![
                    BotRemoteDelegationStatus::Disconnected.as_str(),
                    now,
                    instance_id,
                ],
            )
            .map_err(storage_err(
                "bot_remote_delegation_disconnect_failed",
                "failed to mark remote delegations disconnected",
            ))?;
        Ok(changed)
    }
}

fn bot_remote_delegation_from_row(row: &Row<'_>) -> rusqlite::Result<BotRemoteDelegationRecord> {
    let status_raw: String = row.get(10)?;
    let kind_raw: Option<String> = row.get(17)?;
    Ok(BotRemoteDelegationRecord {
        id: row.get(0)?,
        bot_id: parse_id_sql(row.get::<_, String>(1)?, BotId::parse)?,
        parent_session_id: parse_id_sql(row.get::<_, String>(2)?, VibexSessionId::parse)?,
        item_id: parse_optional_id_sql(row.get::<_, Option<String>>(3)?, BotItemId::parse)?,
        instance_id: row.get(4)?,
        instance_label: row.get(5)?,
        remote_workspace_id: parse_id_sql(row.get::<_, String>(6)?, WorkspaceId::parse)?,
        remote_session_id: parse_optional_id_sql(
            row.get::<_, Option<String>>(7)?,
            VibexSessionId::parse,
        )?,
        remote_last_sequence: row.get(8)?,
        idempotency_key: row.get(9)?,
        status: BotRemoteDelegationStatus::parse(&status_raw).unwrap_or_default(),
        title: row.get(11)?,
        summary: row.get(12)?,
        last_error: row.get(13)?,
        last_synced_at_ms: row.get(14)?,
        created_at_ms: row.get(15)?,
        updated_at_ms: row.get(16)?,
        delegation_kind: kind_raw
            .as_deref()
            .and_then(BotRemoteDelegationKind::parse)
            .unwrap_or_default(),
        trace_id: row.get(18)?,
        target_bot_id: parse_optional_id_sql(row.get::<_, Option<String>>(19)?, BotId::parse)?,
        target_bot_label: row.get(20)?,
    })
}

// ---------------------------------------------------------------------------
// BotRemoteApprovalRepository
// ---------------------------------------------------------------------------

pub struct UpsertBotRemoteApprovalInput<'a> {
    pub delegation_id: &'a str,
    pub bot_id: &'a BotId,
    pub instance_id: &'a str,
    pub remote_session_id: &'a VibexSessionId,
    pub remote_request_id: &'a str,
    pub approval_kind: BotRemoteApprovalKind,
    pub payload_json: &'a serde_json::Value,
}

pub struct BotRemoteApprovalRepository;

impl BotRemoteApprovalRepository {
    pub fn upsert_pending(
        conn: &Connection,
        input: &UpsertBotRemoteApprovalInput<'_>,
    ) -> VibexResult<BotRemoteApprovalRecord> {
        let now = unix_timestamp_ms();
        let payload_str = serde_json::to_string(input.payload_json).unwrap_or_else(|_| "{}".into());
        let existing_id: Option<String> = conn
            .query_row(
                "SELECT local_approval_id FROM bot_remote_approvals
                 WHERE instance_id = ?1 AND remote_request_id = ?2",
                params![input.instance_id, input.remote_request_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_err(
                "bot_remote_approval_read_failed",
                "failed to look up existing remote approval",
            ))?;

        let local_approval_id = if let Some(existing_id) = existing_id {
            conn.execute(
                "UPDATE bot_remote_approvals
                 SET payload_json = ?1, status = ?2, updated_at_ms = ?3
                 WHERE local_approval_id = ?4",
                params![
                    payload_str,
                    BotRemoteApprovalStatus::Pending.as_str(),
                    now,
                    existing_id,
                ],
            )
            .map_err(storage_err(
                "bot_remote_approval_update_failed",
                "failed to update remote approval",
            ))?;
            existing_id
        } else {
            let new_id = format!("brap_{}", uuid::Uuid::new_v4().simple());
            conn.execute(
                "INSERT INTO bot_remote_approvals (
                    local_approval_id, delegation_id, bot_id, instance_id,
                    remote_session_id, remote_request_id, approval_kind,
                    payload_json, status, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                params![
                    new_id,
                    input.delegation_id,
                    input.bot_id.as_str(),
                    input.instance_id,
                    input.remote_session_id.as_str(),
                    input.remote_request_id,
                    input.approval_kind.as_str(),
                    payload_str,
                    BotRemoteApprovalStatus::Pending.as_str(),
                    now,
                ],
            )
            .map_err(storage_err(
                "bot_remote_approval_insert_failed",
                "failed to insert remote approval",
            ))?;
            new_id
        };

        Self::get(conn, &local_approval_id)?.ok_or_else(|| {
            VibexError::storage(
                "bot_remote_approval_missing",
                "remote approval row disappeared immediately after write",
            )
        })
    }

    pub fn get(
        conn: &Connection,
        local_approval_id: &str,
    ) -> VibexResult<Option<BotRemoteApprovalRecord>> {
        conn.query_row(
            "SELECT local_approval_id, delegation_id, bot_id, instance_id,
                    remote_session_id, remote_request_id, approval_kind,
                    payload_json, status, created_at_ms, updated_at_ms
             FROM bot_remote_approvals WHERE local_approval_id = ?1",
            params![local_approval_id],
            bot_remote_approval_from_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_remote_approval_get_failed",
            "failed to load remote approval",
        ))
    }

    pub fn list_pending(
        conn: &Connection,
        bot_id: Option<&BotId>,
    ) -> VibexResult<Vec<BotRemoteApprovalRecord>> {
        let mut out = Vec::new();
        if let Some(bot_id) = bot_id {
            let mut stmt = conn
                .prepare(
                    "SELECT local_approval_id, delegation_id, bot_id, instance_id,
                            remote_session_id, remote_request_id, approval_kind,
                            payload_json, status, created_at_ms, updated_at_ms
                     FROM bot_remote_approvals
                     WHERE bot_id = ?1 AND status = 'pending'
                     ORDER BY created_at_ms DESC",
                )
                .map_err(storage_err(
                    "bot_remote_approval_list_failed",
                    "failed to prepare pending remote approvals query",
                ))?;
            let rows = stmt
                .query_map(params![bot_id.as_str()], bot_remote_approval_from_row)
                .map_err(storage_err(
                    "bot_remote_approval_list_failed",
                    "failed to query pending remote approvals",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "bot_remote_approval_decode_failed",
                    "failed to decode remote approval row",
                ))?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT local_approval_id, delegation_id, bot_id, instance_id,
                            remote_session_id, remote_request_id, approval_kind,
                            payload_json, status, created_at_ms, updated_at_ms
                     FROM bot_remote_approvals
                     WHERE status = 'pending'
                     ORDER BY created_at_ms DESC",
                )
                .map_err(storage_err(
                    "bot_remote_approval_list_failed",
                    "failed to prepare pending remote approvals query",
                ))?;
            let rows = stmt
                .query_map([], bot_remote_approval_from_row)
                .map_err(storage_err(
                    "bot_remote_approval_list_failed",
                    "failed to query pending remote approvals",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "bot_remote_approval_decode_failed",
                    "failed to decode remote approval row",
                ))?);
            }
        }
        Ok(out)
    }

    pub fn mark_status(
        conn: &Connection,
        local_approval_id: &str,
        status: BotRemoteApprovalStatus,
    ) -> VibexResult<bool> {
        let now = unix_timestamp_ms();
        let changed = conn
            .execute(
                "UPDATE bot_remote_approvals
                 SET status = ?1, updated_at_ms = ?2
                 WHERE local_approval_id = ?3",
                params![status.as_str(), now, local_approval_id],
            )
            .map_err(storage_err(
                "bot_remote_approval_update_failed",
                "failed to update remote approval status",
            ))?;
        Ok(changed > 0)
    }

    pub fn mark_status_by_remote_request(
        conn: &Connection,
        instance_id: &str,
        remote_request_id: &str,
        status: BotRemoteApprovalStatus,
    ) -> VibexResult<bool> {
        let now = unix_timestamp_ms();
        let changed = conn
            .execute(
                "UPDATE bot_remote_approvals
                 SET status = ?1, updated_at_ms = ?2
                 WHERE instance_id = ?3 AND remote_request_id = ?4 AND status = 'pending'",
                params![status.as_str(), now, instance_id, remote_request_id],
            )
            .map_err(storage_err(
                "bot_remote_approval_update_failed",
                "failed to update remote approval by remote request id",
            ))?;
        Ok(changed > 0)
    }
}

fn bot_remote_approval_from_row(row: &Row<'_>) -> rusqlite::Result<BotRemoteApprovalRecord> {
    let kind_raw: String = row.get(6)?;
    let payload_raw: String = row.get(7)?;
    let status_raw: String = row.get(8)?;
    Ok(BotRemoteApprovalRecord {
        local_approval_id: row.get(0)?,
        delegation_id: row.get(1)?,
        bot_id: parse_id_sql(row.get::<_, String>(2)?, BotId::parse)?,
        instance_id: row.get(3)?,
        remote_session_id: parse_id_sql(row.get::<_, String>(4)?, VibexSessionId::parse)?,
        remote_request_id: row.get(5)?,
        approval_kind: BotRemoteApprovalKind::parse(&kind_raw).unwrap_or_default(),
        payload_json: serde_json::from_str(&payload_raw).unwrap_or(serde_json::Value::Null),
        status: BotRemoteApprovalStatus::parse(&status_raw).unwrap_or_default(),
        created_at_ms: row.get(9)?,
        updated_at_ms: row.get(10)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BotRepository, TimelineRepository, WorkspaceRepository, apply_migrations};
    use vibex_core::{
        AgentId, AgentSession, AgentSessionSafety, AgentSessionState, BotAutonomyPreset, BotAvatar,
        BotExecutionPolicy, BotLookAroundConfig, BotMemoryConfig, BotRecord, BotReplyStyle,
        SessionToolSettings, SessionTransport, WorkspaceMode,
    };

    fn test_db() -> Connection {
        let mut conn = Connection::open_in_memory().expect("open in-memory db");
        conn.pragma_update(None, "foreign_keys", "ON")
            .expect("enable foreign keys");
        apply_migrations(&mut conn).expect("migrations");
        conn
    }

    fn seed_bot_and_session(conn: &mut Connection) -> (BotRecord, VibexSessionId) {
        let now = unix_timestamp_ms();
        let (project, workspace) = WorkspaceRepository::ensure(
            conn,
            "~/tmp/bot-home-peer-test",
            WorkspaceMode::CurrentCheckout,
        )
        .expect("ensure workspace");
        let session_id = VibexSessionId::new();
        let session = AgentSession {
            id: session_id.clone(),
            project_id: project.id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("claude").expect("agent id"),
            title: "Bot Home".to_string(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            transport: SessionTransport::Acp,
            terminal: None,
        };
        TimelineRepository::insert_session_and_append_many(conn, &session, &[])
            .expect("insert session");
        let bot = BotRecord {
            id: BotId::new(),
            slug: "orchestrator".to_string(),
            name: "Orchestrator".to_string(),
            description: String::new(),
            template_id: None,
            avatar: BotAvatar::default(),
            reply_style: BotReplyStyle::default(),
            soul: "You orchestrate work.".to_string(),
            soul_sha256: "abc".to_string(),
            paused: false,
            first_look_completed: true,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::default(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::default(),
            allowed_project_ids: vec![],
            skill_project_ids: vec![],
            home_workspace_id: workspace.id.clone(),
            home_session_id: Some(session_id.clone()),
            accepted_offers: vec![],
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            created_at_ms: now,
            updated_at_ms: now,
            archived_at_ms: None,
        };
        BotRepository::insert(conn, &bot).expect("insert bot");
        (bot, session_id)
    }

    #[test]
    fn peer_grants_delegations_and_approvals_round_trip() {
        let mut conn = test_db();
        let (bot, session_id) = seed_bot_and_session(&mut conn);

        let peer = PeerInstanceRepository::upsert(
            &conn,
            &UpsertPeerInstanceRequest {
                instance_id: "gpu-box".to_string(),
                server_id: "srv_gpu_1".to_string(),
                display_name: "GPU Server".to_string(),
                transport_kind: PeerTransportKind::SshTunnel,
                endpoint_json: serde_json::json!({"host": "gpu.internal"}),
                credential_ref: "cred_gpu".to_string(),
                trust_tier: PeerTrustTier::SameOwner,
                enabled: true,
            },
        )
        .expect("upsert peer");
        assert_eq!(peer.instance_id, "gpu-box");
        assert_eq!(PeerInstanceRepository::list(&conn, true).unwrap().len(), 1);

        let grant = BotRemoteGrantRepository::upsert(
            &conn,
            &SetBotRemoteGrantRequest {
                bot_id: bot.id.clone(),
                instance_id: "gpu-box".to_string(),
                grant_kind: BotRemoteGrantKind::WorkspaceProject,
                target_id: Some("project_train".to_string()),
                allow_code_mutation: true,
            },
        )
        .expect("upsert grant");
        assert!(
            BotRemoteGrantRepository::matching_workspace_project_grant(
                &conn,
                &bot.id,
                "gpu-box",
                Some("project_train"),
            )
            .unwrap()
            .is_some()
        );
        assert!(
            BotRemoteGrantRepository::matching_workspace_project_grant(
                &conn,
                &bot.id,
                "gpu-box",
                Some("project_other"),
            )
            .unwrap()
            .is_none()
        );

        let remote_ws = WorkspaceId::new();
        let (delegation, created) = BotRemoteDelegationRepository::reserve(
            &conn,
            &CreateBotRemoteDelegationInput {
                id: "rdel_1",
                bot_id: &bot.id,
                parent_session_id: &session_id,
                item_id: None,
                instance_id: "gpu-box",
                instance_label: Some("GPU Server"),
                remote_workspace_id: &remote_ws,
                idempotency_key: "idem_1",
                title: Some("Run benchmark"),
            },
        )
        .expect("reserve");
        assert!(created);
        let (dup, created_again) = BotRemoteDelegationRepository::reserve(
            &conn,
            &CreateBotRemoteDelegationInput {
                id: "rdel_2",
                bot_id: &bot.id,
                parent_session_id: &session_id,
                item_id: None,
                instance_id: "gpu-box",
                instance_label: Some("GPU Server"),
                remote_workspace_id: &remote_ws,
                idempotency_key: "idem_1",
                title: Some("Run benchmark"),
            },
        )
        .expect("reserve dup");
        assert!(!created_again);
        assert_eq!(dup.id, delegation.id);

        let remote_sid = VibexSessionId::new();
        let attached = BotRemoteDelegationRepository::attach_remote_session(
            &conn,
            &delegation.id,
            &remote_sid,
            BotRemoteDelegationStatus::Running,
        )
        .expect("attach");
        assert_eq!(attached.remote_session_id, Some(remote_sid.clone()));

        let approval = BotRemoteApprovalRepository::upsert_pending(
            &conn,
            &UpsertBotRemoteApprovalInput {
                delegation_id: &delegation.id,
                bot_id: &bot.id,
                instance_id: "gpu-box",
                remote_session_id: &remote_sid,
                remote_request_id: "perm_remote_1",
                approval_kind: BotRemoteApprovalKind::Permission,
                payload_json: &serde_json::json!({"tool": "bash", "command": "nvidia-smi"}),
            },
        )
        .expect("upsert approval");
        assert_eq!(
            BotRemoteApprovalRepository::list_pending(&conn, Some(&bot.id))
                .unwrap()
                .len(),
            1
        );
        assert!(
            BotRemoteApprovalRepository::mark_status(
                &conn,
                &approval.local_approval_id,
                BotRemoteApprovalStatus::Resolved,
            )
            .unwrap()
        );
        assert!(
            BotRemoteApprovalRepository::list_pending(&conn, Some(&bot.id))
                .unwrap()
                .is_empty()
        );

        let disconnected =
            BotRemoteDelegationRepository::mark_disconnected_for_instance(&conn, "gpu-box")
                .unwrap();
        assert_eq!(disconnected, 1);
        assert_eq!(
            BotRemoteDelegationRepository::get(&conn, &delegation.id)
                .unwrap()
                .unwrap()
                .status,
            BotRemoteDelegationStatus::Disconnected
        );
        assert!(BotRemoteGrantRepository::remove(&conn, &grant.id).unwrap());
    }
}
