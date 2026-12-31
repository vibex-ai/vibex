//! Persistence for Phase 1 cross-instance Bot orchestration in `vibex.db`
//! (schema migration 106).
//!
//! Stores runtime-owned peer instance registrations (`peer_instances`),
//! explicit Bot remote allowlist grants (`bot_remote_grants`), cross-instance
//! delegated worker ledger entries (`bot_remote_delegations`), and mirrored
//! remote approval requests for Approval Bubbling (`bot_remote_approvals`).

use crate::CachedConnectionExt as _;
use rusqlite::{Connection, OptionalExtension, Row, params};
use vibex_core::{
    BotId, BotItemId, BotPeerInboundCollaborationRecord, BotPeerLinkOverride, BotPeerLinkPreset,
    BotRemoteApprovalKind, BotRemoteApprovalRecord, BotRemoteApprovalStatus,
    BotRemoteDelegationKind, BotRemoteDelegationRecord, BotRemoteDelegationStatus, BotRemoteGrant,
    BotRemoteGrantKind, BotRoomSharedItemRecord, BotRoomSharedItemStatus, PeerCollaborationMode,
    PeerCollaborationPhase, PeerCollaborationTurnRecord, PeerConsensusProposal, PeerInstanceRecord,
    PeerTransportKind, PeerTrustTier, ProjectId, SetBotRemoteGrantRequest,
    UpsertBotPeerLinkOverrideRequest, UpsertPeerInstanceRequest, VibexError, VibexResult,
    VibexSessionId, WorkspaceId, normalize_peer_instance_id, unix_timestamp_ms,
};

use crate::{AppliedMigrations, parse_id_sql, parse_optional_id_sql, storage_err};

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
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 106;
    const NAME: &str = "bot_cross_instance_orchestration";
    if migrations.contains(VERSION) {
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

    migrations.record(VERSION, NAME);
    Ok(())
}

const PEER_LINK_COLLABORATION_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS bot_peer_link_overrides (
    id TEXT PRIMARY KEY,
    bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    instance_id TEXT NOT NULL REFERENCES peer_instances(instance_id) ON DELETE CASCADE,
    preset TEXT NOT NULL,
    allowed_project_ids_json TEXT,
    allowed_memory_topics_json TEXT,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE (bot_id, instance_id)
);

CREATE INDEX IF NOT EXISTS idx_bot_peer_link_overrides_bot
    ON bot_peer_link_overrides(bot_id, instance_id);

CREATE TABLE IF NOT EXISTS bot_peer_inbound_collaborations (
    id TEXT PRIMARY KEY,
    origin_instance_id TEXT NOT NULL,
    origin_bot_id TEXT NOT NULL,
    origin_bot_name TEXT NOT NULL,
    target_bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    peer_consult_session_id TEXT REFERENCES agent_sessions(session_id) ON DELETE SET NULL,
    linked_item_id TEXT REFERENCES bot_items(id) ON DELETE SET NULL,
    trace_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    mode TEXT NOT NULL,
    effective_preset TEXT NOT NULL,
    phase TEXT NOT NULL,
    round_index INTEGER NOT NULL DEFAULT 1,
    max_rounds INTEGER NOT NULL DEFAULT 5,
    title TEXT NOT NULL,
    request_body TEXT NOT NULL,
    draft_reply TEXT,
    final_reply TEXT,
    redaction_warning TEXT,
    turns_json TEXT NOT NULL DEFAULT '[]',
    consensus_json TEXT,
    expires_at_ms INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE (origin_instance_id, idempotency_key)
);

CREATE INDEX IF NOT EXISTS idx_peer_inbound_target_phase
    ON bot_peer_inbound_collaborations(target_bot_id, phase, updated_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_peer_inbound_origin_trace
    ON bot_peer_inbound_collaborations(origin_instance_id, trace_id);

CREATE TABLE IF NOT EXISTS bot_room_shared_items (
    id TEXT PRIMARY KEY,
    room_id TEXT NOT NULL REFERENCES bot_rooms(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    assignee_instance_id TEXT,
    assignee_bot_id TEXT,
    assignee_label TEXT,
    status TEXT NOT NULL DEFAULT 'open',
    linked_pr_url TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_bot_room_shared_items_room
    ON bot_room_shared_items(room_id, updated_at_ms DESC);
"#;

fn ensure_peer_link_collaboration_columns(conn: &Connection) -> VibexResult<()> {
    let additions = [
        (
            "bots",
            "peer_link_preset",
            "ALTER TABLE bots ADD COLUMN peer_link_preset TEXT NOT NULL DEFAULT 'off'",
        ),
        (
            "peer_instances",
            "default_peer_link_preset",
            "ALTER TABLE peer_instances ADD COLUMN default_peer_link_preset TEXT NOT NULL DEFAULT 'review_before_send'",
        ),
        (
            "peer_instances",
            "confirm_before_autonomous_ask",
            "ALTER TABLE peer_instances ADD COLUMN confirm_before_autonomous_ask INTEGER NOT NULL DEFAULT 1",
        ),
        (
            "bot_remote_delegations",
            "collab_phase",
            "ALTER TABLE bot_remote_delegations ADD COLUMN collab_phase TEXT",
        ),
        (
            "bot_remote_delegations",
            "round_index",
            "ALTER TABLE bot_remote_delegations ADD COLUMN round_index INTEGER NOT NULL DEFAULT 1",
        ),
        (
            "bot_remote_delegations",
            "max_rounds",
            "ALTER TABLE bot_remote_delegations ADD COLUMN max_rounds INTEGER NOT NULL DEFAULT 1",
        ),
        (
            "bot_remote_delegations",
            "turns_json",
            "ALTER TABLE bot_remote_delegations ADD COLUMN turns_json TEXT NOT NULL DEFAULT '[]'",
        ),
        (
            "bot_remote_delegations",
            "consensus_json",
            "ALTER TABLE bot_remote_delegations ADD COLUMN consensus_json TEXT",
        ),
        (
            "bot_remote_delegations",
            "expires_at_ms",
            "ALTER TABLE bot_remote_delegations ADD COLUMN expires_at_ms INTEGER",
        ),
    ];
    for (table, col, ddl) in additions {
        if !table_has_column(conn, table, col)? {
            conn.execute(ddl, []).map_err(storage_err(
                "migration_apply_failed",
                "failed to add bot peer link collaboration column",
            ))?;
        }
    }
    Ok(())
}

pub(crate) fn apply_bot_peer_link_collaboration(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 111;
    const NAME: &str = "bot_peer_link_collaboration";
    if migrations.contains(VERSION) {
        ensure_peer_link_collaboration_columns(conn)?;
        return Ok(());
    }

    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start bot peer link collaboration migration transaction",
    ))?;

    ensure_peer_link_collaboration_columns(&tx)?;
    tx.execute_batch(PEER_LINK_COLLABORATION_SCHEMA_SQL)
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to create bot peer link collaboration tables",
        ))?;

    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record bot peer link collaboration migration",
    ))?;

    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit bot peer link collaboration migration",
    ))?;

    migrations.record(VERSION, NAME);
    Ok(())
}

const PEER_DIRECT_CHAT_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS bot_peer_direct_messages (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    remote_bot_id TEXT NOT NULL,
    remote_bot_name TEXT NOT NULL DEFAULT '',
    trace_id TEXT NOT NULL UNIQUE,
    idempotency_key TEXT NOT NULL UNIQUE,
    prompt_text TEXT NOT NULL,
    phase TEXT NOT NULL DEFAULT 'dispatching',
    reply_text TEXT,
    error_text TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_bot_peer_direct_messages_thread
    ON bot_peer_direct_messages(instance_id, remote_bot_id, created_at_ms ASC);
"#;

pub(crate) fn apply_bot_peer_direct_messages(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 114;
    const NAME: &str = "bot_peer_direct_messages";
    if migrations.contains(VERSION) {
        conn.execute_batch(PEER_DIRECT_CHAT_SCHEMA_SQL)
            .map_err(storage_err(
                "migration_apply_failed",
                "failed to ensure bot peer direct messages table",
            ))?;
        return Ok(());
    }

    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start bot peer direct messages migration transaction",
    ))?;
    tx.execute_batch(PEER_DIRECT_CHAT_SCHEMA_SQL)
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to create bot peer direct messages table",
        ))?;
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record bot peer direct messages migration",
    ))?;
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit bot peer direct messages migration",
    ))?;
    migrations.record(VERSION, NAME);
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
            .query_row_cached(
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

        conn.execute_cached(
            "INSERT INTO peer_instances (
                instance_id, server_id, display_name, transport_kind,
                endpoint_json, credential_ref, trust_tier,
                default_peer_link_preset, confirm_before_autonomous_ask,
                enabled, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(instance_id) DO UPDATE SET
                server_id = excluded.server_id,
                display_name = excluded.display_name,
                transport_kind = excluded.transport_kind,
                endpoint_json = excluded.endpoint_json,
                credential_ref = excluded.credential_ref,
                trust_tier = excluded.trust_tier,
                default_peer_link_preset = excluded.default_peer_link_preset,
                confirm_before_autonomous_ask = excluded.confirm_before_autonomous_ask,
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
                request.default_peer_link_preset.as_str(),
                if request.confirm_before_autonomous_ask {
                    1i64
                } else {
                    0i64
                },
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
        conn.query_row_cached(
            "SELECT instance_id, server_id, display_name, transport_kind,
                    endpoint_json, credential_ref, trust_tier, enabled,
                    created_at_ms, updated_at_ms,
                    default_peer_link_preset, confirm_before_autonomous_ask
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
                    created_at_ms, updated_at_ms,
                    default_peer_link_preset, confirm_before_autonomous_ask
             FROM peer_instances WHERE enabled = 1 ORDER BY updated_at_ms DESC, instance_id ASC"
        } else {
            "SELECT instance_id, server_id, display_name, transport_kind,
                    endpoint_json, credential_ref, trust_tier, enabled,
                    created_at_ms, updated_at_ms,
                    default_peer_link_preset, confirm_before_autonomous_ask
             FROM peer_instances ORDER BY updated_at_ms DESC, instance_id ASC"
        };
        let mut stmt = conn.prepare_cached(sql).map_err(storage_err(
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

    /// Updates a persisted peer's `display_name` when it is still blank or a
    /// raw `instance_id` / `server_id` placeholder, preserving any explicit
    /// operator rename.
    pub fn update_display_name_if_placeholder(
        conn: &Connection,
        instance_id: &str,
        display_name: &str,
        now_ms: i64,
    ) -> VibexResult<bool> {
        let trimmed = display_name.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let Some(existing) = Self::get(conn, instance_id)? else {
            return Ok(false);
        };
        let cur = existing.display_name.trim();
        let is_placeholder = cur.is_empty()
            || cur.eq_ignore_ascii_case(&existing.instance_id)
            || (!existing.server_id.trim().is_empty()
                && cur.eq_ignore_ascii_case(&existing.server_id));
        if !is_placeholder || cur == trimmed {
            return Ok(false);
        }
        let changed = conn
            .execute_cached(
                "UPDATE peer_instances SET display_name = ?2, updated_at_ms = ?3 WHERE instance_id = ?1",
                params![existing.instance_id, trimmed, now_ms],
            )
            .map_err(storage_err(
                "peer_instance_rename_failed",
                "failed to update peer instance display name",
            ))?;
        Ok(changed > 0)
    }

    pub fn remove(conn: &Connection, instance_id: &str) -> VibexResult<bool> {
        let changed = conn
            .execute_cached(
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
    let default_preset_raw: Option<String> = row.get(10)?;
    let confirm_auto: Option<i64> = row.get(11)?;
    Ok(PeerInstanceRecord {
        instance_id: row.get(0)?,
        server_id: row.get(1)?,
        display_name: row.get(2)?,
        transport_kind: PeerTransportKind::parse(&transport_raw).unwrap_or_default(),
        endpoint_json: serde_json::from_str(&endpoint_raw).unwrap_or(serde_json::Value::Null),
        credential_ref: row.get(5)?,
        trust_tier: PeerTrustTier::parse(&trust_raw).unwrap_or_default(),
        default_peer_link_preset: default_preset_raw
            .as_deref()
            .and_then(BotPeerLinkPreset::parse)
            .unwrap_or(BotPeerLinkPreset::ReviewBeforeSend),
        confirm_before_autonomous_ask: confirm_auto.unwrap_or(1) != 0,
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
            .query_row_cached(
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
            conn.execute_cached(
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
            conn.execute_cached(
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
        conn.query_row_cached(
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
            .prepare_cached(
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
            .execute_cached(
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
    delegation_kind, trace_id, target_bot_id, target_bot_label,
    collab_phase, round_index, max_rounds, turns_json, consensus_json, expires_at_ms";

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
        conn.execute_cached(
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
        let default_expires_at_ms = now.saturating_add(24 * 60 * 60 * 1000);
        let placeholder_workspace_id =
            WorkspaceId::parse("workspace_peer_collab").unwrap_or_else(|_| WorkspaceId::new());
        conn.execute_cached(
            "INSERT INTO bot_remote_delegations (
                id, bot_id, parent_session_id, item_id, instance_id, instance_label,
                remote_workspace_id, remote_session_id, remote_last_sequence,
                idempotency_key, status, title, summary, last_error,
                last_synced_at_ms, created_at_ms, updated_at_ms,
                delegation_kind, trace_id, target_bot_id, target_bot_label,
                collab_phase, expires_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, 0, ?8, ?9, ?10, NULL, NULL, ?11, ?11, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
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
                PeerCollaborationPhase::Dispatching.as_str(),
                default_expires_at_ms,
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
        conn.query_row_cached_fixed_sql(&sql, params![id], bot_remote_delegation_from_row)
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
        conn.query_row_cached_fixed_sql(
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
        conn.query_row_cached_fixed_sql(&sql, params![trace_id], bot_remote_delegation_from_row)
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
        conn.query_row_cached_fixed_sql(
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
        let mut stmt = conn.prepare_cached(&sql).map_err(storage_err(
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
        conn.execute_cached(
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
        conn.execute_cached(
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

    /// Updates durable peer-collaboration progress (status, typed phase, round,
    /// summary, and error) for an outbound collaboration ticket.
    #[allow(clippy::too_many_arguments)]
    pub fn update_collaboration_progress(
        conn: &Connection,
        id: &str,
        status: BotRemoteDelegationStatus,
        collab_phase: Option<PeerCollaborationPhase>,
        round_index: Option<u8>,
        summary: Option<&str>,
        last_error: Option<&str>,
    ) -> VibexResult<BotRemoteDelegationRecord> {
        let now = unix_timestamp_ms();
        conn.execute_cached(
            "UPDATE bot_remote_delegations
             SET status = ?1,
                 collab_phase = COALESCE(?2, collab_phase),
                 round_index = COALESCE(?3, round_index),
                 summary = COALESCE(?4, summary),
                 last_error = ?5,
                 last_synced_at_ms = ?6,
                 updated_at_ms = ?6
             WHERE id = ?7",
            params![
                status.as_str(),
                collab_phase.map(PeerCollaborationPhase::as_str),
                round_index.map(i64::from),
                summary,
                last_error,
                now,
                id,
            ],
        )
        .map_err(storage_err(
            "bot_remote_delegation_update_failed",
            "failed to update peer collaboration delegation progress",
        ))?;
        Self::get(conn, id)?.ok_or_else(|| {
            VibexError::storage(
                "bot_remote_delegation_not_found",
                format!("remote delegation {id} not found"),
            )
        })
    }

    /// Configures multi-turn negotiation metadata (`max_rounds` and optional initial turns)
    /// on a reserved peer collaboration ticket.
    pub fn configure_negotiation(
        conn: &Connection,
        id: &str,
        max_rounds: u8,
        turns: Option<&[PeerCollaborationTurnRecord]>,
    ) -> VibexResult<BotRemoteDelegationRecord> {
        let now = unix_timestamp_ms();
        let turns_json = turns
            .map(serde_json::to_string)
            .transpose()
            .map_err(|err| {
                VibexError::validation(
                    "bot_remote_delegation_turns_invalid",
                    format!("failed to serialize delegation turns: {err}"),
                )
            })?;
        conn.execute_cached(
            "UPDATE bot_remote_delegations
             SET max_rounds = ?1,
                 turns_json = COALESCE(?2, turns_json),
                 updated_at_ms = ?3
             WHERE id = ?4",
            params![i64::from(max_rounds.max(1)), turns_json, now, id],
        )
        .map_err(storage_err(
            "bot_remote_delegation_update_failed",
            "failed to configure peer negotiation metadata",
        ))?;
        Self::get(conn, id)?.ok_or_else(|| {
            VibexError::storage(
                "bot_remote_delegation_not_found",
                format!("remote delegation {id} not found"),
            )
        })
    }

    /// Persists multi-turn negotiation transcript (`turns`), `consensus`, phase,
    /// round index, and summary on an initiator-side peer collaboration ticket.
    #[allow(clippy::too_many_arguments)]
    pub fn update_collaboration_negotiation(
        conn: &Connection,
        id: &str,
        status: BotRemoteDelegationStatus,
        collab_phase: Option<PeerCollaborationPhase>,
        round_index: Option<u8>,
        turns: Option<&[PeerCollaborationTurnRecord]>,
        consensus: Option<&PeerConsensusProposal>,
        summary: Option<&str>,
        last_error: Option<&str>,
    ) -> VibexResult<BotRemoteDelegationRecord> {
        let now = unix_timestamp_ms();
        let turns_json = turns
            .map(serde_json::to_string)
            .transpose()
            .map_err(|err| {
                VibexError::validation(
                    "bot_remote_delegation_turns_invalid",
                    format!("failed to serialize delegation turns: {err}"),
                )
            })?;
        let consensus_json = consensus
            .map(serde_json::to_string)
            .transpose()
            .map_err(|err| {
                VibexError::validation(
                    "bot_remote_delegation_consensus_invalid",
                    format!("failed to serialize delegation consensus: {err}"),
                )
            })?;
        conn.execute_cached(
            "UPDATE bot_remote_delegations
             SET status = ?1,
                 collab_phase = COALESCE(?2, collab_phase),
                 round_index = COALESCE(?3, round_index),
                 turns_json = COALESCE(?4, turns_json),
                 consensus_json = COALESCE(?5, consensus_json),
                 summary = COALESCE(?6, summary),
                 last_error = ?7,
                 last_synced_at_ms = ?8,
                 updated_at_ms = ?8
             WHERE id = ?9",
            params![
                status.as_str(),
                collab_phase.map(PeerCollaborationPhase::as_str),
                round_index.map(i64::from),
                turns_json,
                consensus_json,
                summary,
                last_error,
                now,
                id,
            ],
        )
        .map_err(storage_err(
            "bot_remote_delegation_update_failed",
            "failed to update peer collaboration negotiation state",
        ))?;
        Self::get(conn, id)?.ok_or_else(|| {
            VibexError::storage(
                "bot_remote_delegation_not_found",
                format!("remote delegation {id} not found"),
            )
        })
    }

    /// Atomically transitions a non-terminal outbound peer collaboration ticket
    /// to a terminal state. Returns `Ok(Some(updated))` strictly for the winning
    /// caller and `Ok(None)` if the ticket was already terminal (single-wake CAS
    /// guard across concurrent `bot_events.v1`, callback, and reconcile paths).
    #[allow(clippy::too_many_arguments)]
    pub fn redeem_peer_collaboration_if_active(
        conn: &Connection,
        id: &str,
        status: BotRemoteDelegationStatus,
        collab_phase: PeerCollaborationPhase,
        round_index: Option<u8>,
        summary: Option<&str>,
        last_error: Option<&str>,
    ) -> VibexResult<Option<BotRemoteDelegationRecord>> {
        let now = unix_timestamp_ms();
        let changed = conn
            .execute_cached(
                "UPDATE bot_remote_delegations
                 SET status = ?1,
                     collab_phase = ?2,
                     round_index = COALESCE(?3, round_index),
                     summary = COALESCE(?4, summary),
                     last_error = ?5,
                     last_synced_at_ms = ?6,
                     updated_at_ms = ?6
                 WHERE id = ?7
                   AND status NOT IN ('completed', 'failed', 'canceled')",
                params![
                    status.as_str(),
                    collab_phase.as_str(),
                    round_index.map(i64::from),
                    summary,
                    last_error,
                    now,
                    id,
                ],
            )
            .map_err(storage_err(
                "bot_remote_delegation_redeem_failed",
                "failed to atomically redeem peer collaboration ticket",
            ))?;
        if changed == 0 {
            return Ok(None);
        }
        Self::get(conn, id)
    }

    /// Expires non-terminal outbound peer collaboration tickets whose `expires_at_ms`
    /// has passed, returning the newly expired rows.
    pub fn expire_stale_peer_collaborations(
        conn: &Connection,
        now_ms: i64,
    ) -> VibexResult<Vec<BotRemoteDelegationRecord>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id FROM bot_remote_delegations
                 WHERE delegation_kind IN ('peer_consult', 'peer_handoff', 'peer_status')
                   AND status NOT IN ('completed', 'failed', 'canceled')
                   AND expires_at_ms IS NOT NULL
                   AND expires_at_ms <= ?1",
            )
            .map_err(storage_err(
                "bot_remote_delegation_expire_query_failed",
                "failed to query expired peer collaboration tickets",
            ))?;
        let ids: Vec<String> = stmt
            .query_map(params![now_ms], |row| row.get::<_, String>(0))
            .map_err(storage_err(
                "bot_remote_delegation_expire_query_failed",
                "failed to read expired peer collaboration ticket ids",
            ))?
            .filter_map(Result::ok)
            .collect();
        let mut expired = Vec::new();
        for id in ids {
            if let Some(updated) = Self::redeem_peer_collaboration_if_active(
                conn,
                &id,
                BotRemoteDelegationStatus::Failed,
                PeerCollaborationPhase::Expired,
                None,
                None,
                Some("Peer collaboration timed out before receiving a final reply."),
            )? {
                expired.push(updated);
            }
        }
        Ok(expired)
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
            .execute_cached(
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

    /// Cancels all non-terminal delegations targeting `instance_id` (used when
    /// disconnecting a Bot peer link), returning the newly canceled rows.
    pub fn cancel_active_for_instance(
        conn: &Connection,
        instance_id: &str,
        reason: &str,
    ) -> VibexResult<Vec<BotRemoteDelegationRecord>> {
        let now = unix_timestamp_ms();
        let mut stmt = conn
            .prepare_cached(
                "SELECT id FROM bot_remote_delegations
                 WHERE instance_id = ?1
                   AND status NOT IN ('completed', 'failed', 'canceled')",
            )
            .map_err(storage_err(
                "bot_remote_delegation_cancel_query_failed",
                "failed to query active remote delegations for instance",
            ))?;
        let ids: Vec<String> = stmt
            .query_map(params![instance_id], |row| row.get::<_, String>(0))
            .map_err(storage_err(
                "bot_remote_delegation_cancel_query_failed",
                "failed to decode active remote delegation ids",
            ))?
            .filter_map(Result::ok)
            .collect();
        let mut canceled = Vec::new();
        for id in ids {
            let changed = conn
                .execute_cached(
                    "UPDATE bot_remote_delegations
                     SET status = ?2,
                         collab_phase = CASE
                             WHEN collab_phase IS NOT NULL THEN ?3
                             ELSE NULL
                         END,
                         last_error = ?4,
                         last_synced_at_ms = ?5,
                         updated_at_ms = ?5
                     WHERE id = ?1
                       AND status NOT IN ('completed', 'failed', 'canceled')",
                    params![
                        id,
                        BotRemoteDelegationStatus::Canceled.as_str(),
                        PeerCollaborationPhase::Canceled.as_str(),
                        reason,
                        now,
                    ],
                )
                .map_err(storage_err(
                    "bot_remote_delegation_cancel_failed",
                    "failed to cancel active remote delegation",
                ))?;
            if changed > 0
                && let Some(rec) = Self::get(conn, &id)?
            {
                canceled.push(rec);
            }
        }
        Ok(canceled)
    }
}

fn bot_remote_delegation_from_row(row: &Row<'_>) -> rusqlite::Result<BotRemoteDelegationRecord> {
    let status_raw: String = row.get(10)?;
    let kind_raw: Option<String> = row.get(17)?;
    let collab_phase_raw: Option<String> = row.get(21)?;
    let round_index_i64: Option<i64> = row.get(22)?;
    let max_rounds_i64: Option<i64> = row.get(23)?;
    let turns_raw: Option<String> = row.get(24)?;
    let consensus_raw: Option<String> = row.get(25)?;
    let expires_at_ms: Option<i64> = row.get(26)?;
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
        collab_phase: collab_phase_raw
            .as_deref()
            .and_then(PeerCollaborationPhase::parse),
        round_index: u8::try_from(round_index_i64.unwrap_or(1).clamp(1, 255)).unwrap_or(1),
        max_rounds: u8::try_from(max_rounds_i64.unwrap_or(1).clamp(1, 255)).unwrap_or(1),
        turns: turns_raw
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Vec<PeerCollaborationTurnRecord>>(raw).ok())
            .unwrap_or_default(),
        consensus: consensus_raw
            .as_deref()
            .and_then(|raw| serde_json::from_str::<PeerConsensusProposal>(raw).ok()),
        expires_at_ms,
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
            .query_row_cached(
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
            conn.execute_cached(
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
            conn.execute_cached(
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
        conn.query_row_cached(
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
                .prepare_cached(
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
                .prepare_cached(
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
            .execute_cached(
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
            .execute_cached(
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

    pub fn mark_remote_gone_for_instance(
        conn: &Connection,
        instance_id: &str,
    ) -> VibexResult<usize> {
        let now = unix_timestamp_ms();
        let changed = conn
            .execute_cached(
                "UPDATE bot_remote_approvals
                 SET status = ?1, updated_at_ms = ?2
                 WHERE instance_id = ?3 AND status = 'pending'",
                params![
                    BotRemoteApprovalStatus::RemoteGone.as_str(),
                    now,
                    instance_id
                ],
            )
            .map_err(storage_err(
                "bot_remote_approval_remote_gone_failed",
                "failed to mark pending remote approvals as remote_gone",
            ))?;
        Ok(changed)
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

// ---------------------------------------------------------------------------
// BotPeerLinkOverrideRepository (Migration 111)
// ---------------------------------------------------------------------------

pub struct BotPeerLinkOverrideRepository;

impl BotPeerLinkOverrideRepository {
    pub fn upsert(
        conn: &Connection,
        request: &UpsertBotPeerLinkOverrideRequest,
    ) -> VibexResult<BotPeerLinkOverride> {
        let instance_id = normalize_peer_instance_id(&request.instance_id)
            .map_err(|msg| VibexError::validation("peer_instance_id_invalid", msg))?
            .ok_or_else(|| {
                VibexError::validation(
                    "peer_instance_id_invalid",
                    "local authority does not use peer link overrides",
                )
            })?;
        let now = unix_timestamp_ms();
        let existing_id: Option<String> = conn
            .query_row_cached(
                "SELECT id FROM bot_peer_link_overrides WHERE bot_id = ?1 AND instance_id = ?2",
                params![request.bot_id.as_str(), instance_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_err(
                "peer_link_override_lookup_failed",
                "failed to query existing bot peer link override",
            ))?;
        let id = existing_id.unwrap_or_else(|| format!("bplo_{}", uuid::Uuid::new_v4().simple()));
        let allowed_projects_json = request
            .allowed_project_ids
            .as_ref()
            .map(|ids| {
                serde_json::to_string(
                    &ids.iter()
                        .map(|id| id.as_str().to_string())
                        .collect::<Vec<_>>(),
                )
            })
            .transpose()
            .map_err(|err| {
                VibexError::validation(
                    "peer_link_override_invalid",
                    format!("failed to encode allowed_project_ids: {err}"),
                )
            })?;
        let allowed_topics_json = request
            .allowed_memory_topics
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|err| {
                VibexError::validation(
                    "peer_link_override_invalid",
                    format!("failed to encode allowed_memory_topics: {err}"),
                )
            })?;
        conn.execute_cached(
            "INSERT INTO bot_peer_link_overrides (
                id, bot_id, instance_id, preset,
                allowed_project_ids_json, allowed_memory_topics_json, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(bot_id, instance_id) DO UPDATE SET
                preset = excluded.preset,
                allowed_project_ids_json = excluded.allowed_project_ids_json,
                allowed_memory_topics_json = excluded.allowed_memory_topics_json,
                updated_at_ms = excluded.updated_at_ms",
            params![
                id,
                request.bot_id.as_str(),
                instance_id,
                request.preset.as_str(),
                allowed_projects_json,
                allowed_topics_json,
                now,
            ],
        )
        .map_err(storage_err(
            "peer_link_override_upsert_failed",
            "failed to upsert bot peer link override",
        ))?;
        Self::get(conn, &request.bot_id, &instance_id)?.ok_or_else(|| {
            VibexError::storage(
                "peer_link_override_missing",
                "bot peer link override disappeared after upsert",
            )
        })
    }

    pub fn get(
        conn: &Connection,
        bot_id: &BotId,
        instance_id: &str,
    ) -> VibexResult<Option<BotPeerLinkOverride>> {
        conn.query_row_cached(
            "SELECT id, bot_id, instance_id, preset,
                    allowed_project_ids_json, allowed_memory_topics_json, updated_at_ms
             FROM bot_peer_link_overrides
             WHERE bot_id = ?1 AND instance_id = ?2",
            params![bot_id.as_str(), instance_id],
            bot_peer_link_override_from_row,
        )
        .optional()
        .map_err(storage_err(
            "peer_link_override_get_failed",
            "failed to load bot peer link override",
        ))
    }

    pub fn list_for_bot(
        conn: &Connection,
        bot_id: &BotId,
    ) -> VibexResult<Vec<BotPeerLinkOverride>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, bot_id, instance_id, preset,
                        allowed_project_ids_json, allowed_memory_topics_json, updated_at_ms
                 FROM bot_peer_link_overrides
                 WHERE bot_id = ?1
                 ORDER BY updated_at_ms DESC, instance_id ASC",
            )
            .map_err(storage_err(
                "peer_link_override_list_failed",
                "failed to prepare bot peer link overrides query",
            ))?;
        let rows = stmt
            .query_map(params![bot_id.as_str()], bot_peer_link_override_from_row)
            .map_err(storage_err(
                "peer_link_override_list_failed",
                "failed to query bot peer link overrides",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "peer_link_override_decode_failed",
                "failed to decode bot peer link override row",
            ))?);
        }
        Ok(out)
    }

    pub fn remove(conn: &Connection, bot_id: &BotId, instance_id: &str) -> VibexResult<bool> {
        let changed = conn
            .execute_cached(
                "DELETE FROM bot_peer_link_overrides WHERE bot_id = ?1 AND instance_id = ?2",
                params![bot_id.as_str(), instance_id],
            )
            .map_err(storage_err(
                "peer_link_override_delete_failed",
                "failed to delete bot peer link override",
            ))?;
        Ok(changed > 0)
    }
}

fn bot_peer_link_override_from_row(row: &Row<'_>) -> rusqlite::Result<BotPeerLinkOverride> {
    let preset_raw: String = row.get(3)?;
    let projects_raw: Option<String> = row.get(4)?;
    let topics_raw: Option<String> = row.get(5)?;
    let allowed_project_ids = projects_raw
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok())
        .map(|items| {
            items
                .into_iter()
                .filter_map(|s| ProjectId::parse(s).ok())
                .collect::<Vec<_>>()
        });
    let allowed_memory_topics = topics_raw
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok());
    Ok(BotPeerLinkOverride {
        id: row.get(0)?,
        bot_id: parse_id_sql(row.get::<_, String>(1)?, BotId::parse)?,
        instance_id: row.get(2)?,
        preset: BotPeerLinkPreset::parse(&preset_raw).unwrap_or(BotPeerLinkPreset::Off),
        allowed_project_ids,
        allowed_memory_topics,
        updated_at_ms: row.get(6)?,
    })
}

// ---------------------------------------------------------------------------
// BotPeerInboundCollaborationRepository (Migration 111)
// ---------------------------------------------------------------------------

const PEER_INBOUND_COLLAB_SELECT_COLS: &str =
    "id, origin_instance_id, origin_bot_id, origin_bot_name, target_bot_id,
     peer_consult_session_id, linked_item_id, trace_id, idempotency_key,
     mode, effective_preset, phase, round_index, max_rounds, title, request_body,
     draft_reply, final_reply, redaction_warning, turns_json, consensus_json,
     expires_at_ms, created_at_ms, updated_at_ms";

pub struct CreatePeerInboundCollaborationInput<'a> {
    pub id: &'a str,
    pub origin_instance_id: &'a str,
    pub origin_bot_id: &'a BotId,
    pub origin_bot_name: &'a str,
    pub target_bot_id: &'a BotId,
    pub peer_consult_session_id: Option<&'a VibexSessionId>,
    pub linked_item_id: Option<&'a BotItemId>,
    pub trace_id: &'a str,
    pub idempotency_key: &'a str,
    pub mode: PeerCollaborationMode,
    pub effective_preset: BotPeerLinkPreset,
    pub phase: PeerCollaborationPhase,
    pub round_index: u8,
    pub max_rounds: u8,
    pub title: &'a str,
    pub request_body: &'a str,
    pub expires_at_ms: i64,
}

pub struct BotPeerInboundCollaborationRepository;

impl BotPeerInboundCollaborationRepository {
    /// Atomically reserves an inbound peer collaboration keyed by
    /// `(origin_instance_id, idempotency_key)`. Returns `(record, created)`.
    pub fn reserve(
        conn: &Connection,
        input: &CreatePeerInboundCollaborationInput<'_>,
    ) -> VibexResult<(BotPeerInboundCollaborationRecord, bool)> {
        if let Some(existing) =
            Self::get_by_origin_and_key(conn, input.origin_instance_id, input.idempotency_key)?
        {
            return Ok((existing, false));
        }
        let now = unix_timestamp_ms();
        conn.execute_cached(
            "INSERT INTO bot_peer_inbound_collaborations (
                id, origin_instance_id, origin_bot_id, origin_bot_name, target_bot_id,
                peer_consult_session_id, linked_item_id, trace_id, idempotency_key,
                mode, effective_preset, phase, round_index, max_rounds, title, request_body,
                draft_reply, final_reply, redaction_warning, turns_json, consensus_json,
                expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                NULL, NULL, NULL, '[]', NULL,
                ?17, ?18, ?18
             )",
            params![
                input.id,
                input.origin_instance_id,
                input.origin_bot_id.as_str(),
                input.origin_bot_name,
                input.target_bot_id.as_str(),
                input.peer_consult_session_id.map(VibexSessionId::as_str),
                input.linked_item_id.map(BotItemId::as_str),
                input.trace_id,
                input.idempotency_key,
                input.mode.as_str(),
                input.effective_preset.as_str(),
                input.phase.as_str(),
                i64::from(input.round_index.max(1)),
                i64::from(input.max_rounds.max(1)),
                input.title,
                input.request_body,
                input.expires_at_ms,
                now,
            ],
        )
        .map_err(storage_err(
            "peer_inbound_collab_insert_failed",
            "failed to reserve inbound peer collaboration",
        ))?;
        let record = Self::get(conn, input.id)?.ok_or_else(|| {
            VibexError::storage(
                "peer_inbound_collab_missing",
                "inbound peer collaboration disappeared after insert",
            )
        })?;
        Ok((record, true))
    }

    pub fn get(
        conn: &Connection,
        id: &str,
    ) -> VibexResult<Option<BotPeerInboundCollaborationRecord>> {
        let sql = format!(
            "SELECT {PEER_INBOUND_COLLAB_SELECT_COLS}
             FROM bot_peer_inbound_collaborations
             WHERE id = ?1"
        );
        conn.query_row_cached_fixed_sql(&sql, params![id], peer_inbound_collab_from_row)
            .optional()
            .map_err(storage_err(
                "peer_inbound_collab_get_failed",
                "failed to load inbound peer collaboration",
            ))
    }

    pub fn get_by_origin_and_key(
        conn: &Connection,
        origin_instance_id: &str,
        idempotency_key: &str,
    ) -> VibexResult<Option<BotPeerInboundCollaborationRecord>> {
        let sql = format!(
            "SELECT {PEER_INBOUND_COLLAB_SELECT_COLS}
             FROM bot_peer_inbound_collaborations
             WHERE origin_instance_id = ?1 AND idempotency_key = ?2"
        );
        conn.query_row_cached_fixed_sql(
            &sql,
            params![origin_instance_id, idempotency_key],
            peer_inbound_collab_from_row,
        )
        .optional()
        .map_err(storage_err(
            "peer_inbound_collab_lookup_failed",
            "failed to look up inbound peer collaboration by origin and idempotency key",
        ))
    }

    pub fn get_by_origin_and_trace(
        conn: &Connection,
        origin_instance_id: &str,
        trace_id: &str,
    ) -> VibexResult<Option<BotPeerInboundCollaborationRecord>> {
        let sql = format!(
            "SELECT {PEER_INBOUND_COLLAB_SELECT_COLS}
             FROM bot_peer_inbound_collaborations
             WHERE origin_instance_id = ?1 AND trace_id = ?2
             ORDER BY updated_at_ms DESC LIMIT 1"
        );
        conn.query_row_cached_fixed_sql(
            &sql,
            params![origin_instance_id, trace_id],
            peer_inbound_collab_from_row,
        )
        .optional()
        .map_err(storage_err(
            "peer_inbound_collab_lookup_failed",
            "failed to look up inbound peer collaboration by origin and trace_id",
        ))
    }

    pub fn list_for_bot(
        conn: &Connection,
        target_bot_id: &BotId,
        include_terminal: bool,
    ) -> VibexResult<Vec<BotPeerInboundCollaborationRecord>> {
        let sql = if include_terminal {
            format!(
                "SELECT {PEER_INBOUND_COLLAB_SELECT_COLS}
                 FROM bot_peer_inbound_collaborations
                 WHERE target_bot_id = ?1
                 ORDER BY updated_at_ms DESC"
            )
        } else {
            format!(
                "SELECT {PEER_INBOUND_COLLAB_SELECT_COLS}
                 FROM bot_peer_inbound_collaborations
                 WHERE target_bot_id = ?1
                   AND phase NOT IN ('completed', 'declined', 'canceled', 'expired', 'failed')
                 ORDER BY updated_at_ms DESC"
            )
        };
        let mut stmt = conn.prepare_cached(&sql).map_err(storage_err(
            "peer_inbound_collab_list_failed",
            "failed to prepare inbound peer collaborations query",
        ))?;
        let rows = stmt
            .query_map(
                params![target_bot_id.as_str()],
                peer_inbound_collab_from_row,
            )
            .map_err(storage_err(
                "peer_inbound_collab_list_failed",
                "failed to query inbound peer collaborations",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "peer_inbound_collab_decode_failed",
                "failed to decode inbound peer collaboration row",
            ))?);
        }
        Ok(out)
    }

    pub fn attach_peer_consult_session(
        conn: &Connection,
        id: &str,
        session_id: &VibexSessionId,
    ) -> VibexResult<BotPeerInboundCollaborationRecord> {
        let now = unix_timestamp_ms();
        conn.execute_cached(
            "UPDATE bot_peer_inbound_collaborations
             SET peer_consult_session_id = ?2, updated_at_ms = ?3
             WHERE id = ?1",
            params![id, session_id.as_str(), now],
        )
        .map_err(storage_err(
            "peer_inbound_collab_update_failed",
            "failed to attach peer consult session to inbound collaboration",
        ))?;
        Self::get(conn, id)?.ok_or_else(|| {
            VibexError::storage(
                "peer_inbound_collab_not_found",
                format!("inbound peer collaboration {id} not found"),
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_state(
        conn: &Connection,
        id: &str,
        phase: PeerCollaborationPhase,
        linked_item_id: Option<&BotItemId>,
        draft_reply: Option<&str>,
        final_reply: Option<&str>,
        redaction_warning: Option<&str>,
        round_index: Option<u8>,
        turns: Option<&[PeerCollaborationTurnRecord]>,
        consensus: Option<&PeerConsensusProposal>,
    ) -> VibexResult<BotPeerInboundCollaborationRecord> {
        let now = unix_timestamp_ms();
        let turns_json = turns
            .map(serde_json::to_string)
            .transpose()
            .map_err(|err| {
                VibexError::validation(
                    "peer_inbound_turns_invalid",
                    format!("failed to serialize collaboration turns: {err}"),
                )
            })?;
        let consensus_json = consensus
            .map(serde_json::to_string)
            .transpose()
            .map_err(|err| {
                VibexError::validation(
                    "peer_inbound_consensus_invalid",
                    format!("failed to serialize collaboration consensus: {err}"),
                )
            })?;
        conn.execute_cached(
            "UPDATE bot_peer_inbound_collaborations
             SET phase = ?2,
                 linked_item_id = COALESCE(?3, linked_item_id),
                 draft_reply = COALESCE(?4, draft_reply),
                 final_reply = COALESCE(?5, final_reply),
                 redaction_warning = CASE
                     WHEN ?6 IS NOT NULL THEN NULLIF(?6, '')
                     WHEN ?2 IN ('awaiting_consensus_approval', 'completed', 'declined', 'canceled', 'expired', 'failed') THEN NULL
                     ELSE redaction_warning
                 END,
                 round_index = COALESCE(?7, round_index),
                 turns_json = COALESCE(?8, turns_json),
                 consensus_json = COALESCE(?9, consensus_json),
                 updated_at_ms = ?10
             WHERE id = ?1",
            params![
                id,
                phase.as_str(),
                linked_item_id.map(BotItemId::as_str),
                draft_reply,
                final_reply,
                redaction_warning,
                round_index.map(i64::from),
                turns_json,
                consensus_json,
                now,
            ],
        )
        .map_err(storage_err(
            "peer_inbound_collab_update_failed",
            "failed to update inbound peer collaboration state",
        ))?;
        Self::get(conn, id)?.ok_or_else(|| {
            VibexError::storage(
                "peer_inbound_collab_not_found",
                format!("inbound peer collaboration {id} not found"),
            )
        })
    }

    pub fn get_by_peer_consult_session(
        conn: &Connection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<BotPeerInboundCollaborationRecord>> {
        let sql = format!(
            "SELECT {PEER_INBOUND_COLLAB_SELECT_COLS}
             FROM bot_peer_inbound_collaborations
             WHERE peer_consult_session_id = ?1
               AND phase NOT IN ('completed', 'declined', 'canceled', 'expired', 'failed')
             ORDER BY updated_at_ms DESC LIMIT 1"
        );
        conn.query_row_cached_fixed_sql(
            &sql,
            params![session_id.as_str()],
            peer_inbound_collab_from_row,
        )
        .optional()
        .map_err(storage_err(
            "peer_inbound_collab_lookup_failed",
            "failed to look up inbound peer collaboration by peer consult session",
        ))
    }

    pub fn get_by_linked_item(
        conn: &Connection,
        item_id: &BotItemId,
    ) -> VibexResult<Option<BotPeerInboundCollaborationRecord>> {
        let sql = format!(
            "SELECT {PEER_INBOUND_COLLAB_SELECT_COLS}
             FROM bot_peer_inbound_collaborations
             WHERE linked_item_id = ?1
             ORDER BY updated_at_ms DESC LIMIT 1"
        );
        conn.query_row_cached_fixed_sql(
            &sql,
            params![item_id.as_str()],
            peer_inbound_collab_from_row,
        )
        .optional()
        .map_err(storage_err(
            "peer_inbound_collab_lookup_failed",
            "failed to look up inbound peer collaboration by linked item",
        ))
    }

    /// Marks non-terminal inbound peer collaborations whose `expires_at_ms <= now_ms`
    /// as `Expired` and returns the newly expired records.
    pub fn expire_stale(
        conn: &Connection,
        now_ms: i64,
    ) -> VibexResult<Vec<BotPeerInboundCollaborationRecord>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id FROM bot_peer_inbound_collaborations
                 WHERE phase NOT IN ('completed', 'declined', 'canceled', 'expired', 'failed')
                   AND expires_at_ms <= ?1",
            )
            .map_err(storage_err(
                "peer_inbound_collab_expire_query_failed",
                "failed to query expired inbound peer collaborations",
            ))?;
        let ids: Vec<String> = stmt
            .query_map(params![now_ms], |row| row.get::<_, String>(0))
            .map_err(storage_err(
                "peer_inbound_collab_expire_query_failed",
                "failed to read expired inbound peer collaboration ids",
            ))?
            .filter_map(Result::ok)
            .collect();
        let mut expired = Vec::new();
        for id in ids {
            let changed = conn
                .execute_cached(
                    "UPDATE bot_peer_inbound_collaborations
                     SET phase = ?2, updated_at_ms = ?3
                     WHERE id = ?1
                       AND phase NOT IN ('completed', 'declined', 'canceled', 'expired', 'failed')",
                    params![id, PeerCollaborationPhase::Expired.as_str(), now_ms],
                )
                .map_err(storage_err(
                    "peer_inbound_collab_expire_update_failed",
                    "failed to expire inbound peer collaboration",
                ))?;
            if changed > 0
                && let Some(rec) = Self::get(conn, &id)?
            {
                expired.push(rec);
            }
        }
        Ok(expired)
    }

    /// Cancels all non-terminal inbound peer collaborations originating from
    /// `origin_instance_id` (used when disconnecting a Bot peer link),
    /// returning the newly canceled records so linked `NeedsYou` items can be
    /// canceled as well.
    pub fn cancel_active_for_origin(
        conn: &Connection,
        origin_instance_id: &str,
        reason: &str,
    ) -> VibexResult<Vec<BotPeerInboundCollaborationRecord>> {
        let now = unix_timestamp_ms();
        let mut stmt = conn
            .prepare_cached(
                "SELECT id FROM bot_peer_inbound_collaborations
                 WHERE origin_instance_id = ?1
                   AND phase NOT IN ('completed', 'declined', 'canceled', 'expired', 'failed')",
            )
            .map_err(storage_err(
                "peer_inbound_collab_cancel_query_failed",
                "failed to query active inbound peer collaborations for origin",
            ))?;
        let ids: Vec<String> = stmt
            .query_map(params![origin_instance_id], |row| row.get::<_, String>(0))
            .map_err(storage_err(
                "peer_inbound_collab_cancel_query_failed",
                "failed to decode active inbound peer collaboration ids",
            ))?
            .filter_map(Result::ok)
            .collect();
        let mut canceled = Vec::new();
        for id in ids {
            let changed = conn
                .execute_cached(
                    "UPDATE bot_peer_inbound_collaborations
                     SET phase = ?2,
                         final_reply = ?3,
                         updated_at_ms = ?4
                     WHERE id = ?1
                       AND phase NOT IN ('completed', 'declined', 'canceled', 'expired', 'failed')",
                    params![id, PeerCollaborationPhase::Canceled.as_str(), reason, now,],
                )
                .map_err(storage_err(
                    "peer_inbound_collab_cancel_failed",
                    "failed to cancel active inbound peer collaboration",
                ))?;
            if changed > 0
                && let Some(rec) = Self::get(conn, &id)?
            {
                canceled.push(rec);
            }
        }
        Ok(canceled)
    }
}

fn peer_inbound_collab_from_row(
    row: &Row<'_>,
) -> rusqlite::Result<BotPeerInboundCollaborationRecord> {
    let mode_raw: String = row.get(9)?;
    let preset_raw: String = row.get(10)?;
    let phase_raw: String = row.get(11)?;
    let round_index_i64: i64 = row.get(12)?;
    let max_rounds_i64: i64 = row.get(13)?;
    let turns_raw: String = row.get(19)?;
    let consensus_raw: Option<String> = row.get(20)?;
    Ok(BotPeerInboundCollaborationRecord {
        id: row.get(0)?,
        origin_instance_id: row.get(1)?,
        origin_bot_id: parse_id_sql(row.get::<_, String>(2)?, BotId::parse)?,
        origin_bot_name: row.get(3)?,
        target_bot_id: parse_id_sql(row.get::<_, String>(4)?, BotId::parse)?,
        peer_consult_session_id: parse_optional_id_sql(
            row.get::<_, Option<String>>(5)?,
            VibexSessionId::parse,
        )?,
        linked_item_id: parse_optional_id_sql(row.get::<_, Option<String>>(6)?, BotItemId::parse)?,
        trace_id: row.get(7)?,
        idempotency_key: row.get(8)?,
        mode: PeerCollaborationMode::parse(&mode_raw).unwrap_or_default(),
        effective_preset: BotPeerLinkPreset::parse(&preset_raw).unwrap_or(BotPeerLinkPreset::Off),
        phase: PeerCollaborationPhase::parse(&phase_raw).unwrap_or_default(),
        round_index: u8::try_from(round_index_i64.clamp(1, 255)).unwrap_or(1),
        max_rounds: u8::try_from(max_rounds_i64.clamp(1, 255)).unwrap_or(5),
        title: row.get(14)?,
        request_body: row.get(15)?,
        draft_reply: row.get(16)?,
        final_reply: row.get(17)?,
        redaction_warning: row.get(18)?,
        turns: serde_json::from_str::<Vec<PeerCollaborationTurnRecord>>(&turns_raw)
            .unwrap_or_default(),
        consensus: consensus_raw
            .as_deref()
            .and_then(|raw| serde_json::from_str::<PeerConsensusProposal>(raw).ok()),
        expires_at_ms: row.get(21)?,
        created_at_ms: row.get(22)?,
        updated_at_ms: row.get(23)?,
    })
}

// ---------------------------------------------------------------------------
// BotRoomSharedItemRepository (Migration 111)
// ---------------------------------------------------------------------------

pub struct BotRoomSharedItemRepository;

impl BotRoomSharedItemRepository {
    #[allow(clippy::too_many_arguments)]
    pub fn upsert(
        conn: &Connection,
        id: Option<&str>,
        room_id: &str,
        title: &str,
        assignee_instance_id: Option<&str>,
        assignee_bot_id: Option<&BotId>,
        assignee_label: Option<&str>,
        status: BotRoomSharedItemStatus,
        linked_pr_url: Option<&str>,
    ) -> VibexResult<BotRoomSharedItemRecord> {
        let now = unix_timestamp_ms();
        let item_id = id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("brsi_{}", uuid::Uuid::new_v4().simple()));
        conn.execute_cached(
            "INSERT INTO bot_room_shared_items (
                id, room_id, title, assignee_instance_id, assignee_bot_id,
                assignee_label, status, linked_pr_url, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                assignee_instance_id = excluded.assignee_instance_id,
                assignee_bot_id = excluded.assignee_bot_id,
                assignee_label = excluded.assignee_label,
                status = excluded.status,
                linked_pr_url = COALESCE(excluded.linked_pr_url, bot_room_shared_items.linked_pr_url),
                updated_at_ms = excluded.updated_at_ms",
            params![
                item_id,
                room_id,
                title.trim(),
                assignee_instance_id,
                assignee_bot_id.map(BotId::as_str),
                assignee_label,
                status.as_str(),
                linked_pr_url,
                now,
            ],
        )
        .map_err(storage_err(
            "bot_room_shared_item_upsert_failed",
            "failed to upsert bot room shared checklist item",
        ))?;
        Self::get(conn, &item_id)?.ok_or_else(|| {
            VibexError::storage(
                "bot_room_shared_item_missing",
                "bot room shared item disappeared after upsert",
            )
        })
    }

    pub fn get(conn: &Connection, id: &str) -> VibexResult<Option<BotRoomSharedItemRecord>> {
        conn.query_row_cached(
            "SELECT id, room_id, title, assignee_instance_id, assignee_bot_id,
                    assignee_label, status, linked_pr_url, created_at_ms, updated_at_ms
             FROM bot_room_shared_items WHERE id = ?1",
            params![id],
            bot_room_shared_item_from_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_room_shared_item_get_failed",
            "failed to load bot room shared item",
        ))
    }

    pub fn list_for_room(
        conn: &Connection,
        room_id: &str,
    ) -> VibexResult<Vec<BotRoomSharedItemRecord>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, room_id, title, assignee_instance_id, assignee_bot_id,
                        assignee_label, status, linked_pr_url, created_at_ms, updated_at_ms
                 FROM bot_room_shared_items
                 WHERE room_id = ?1
                 ORDER BY updated_at_ms DESC, id ASC",
            )
            .map_err(storage_err(
                "bot_room_shared_item_list_failed",
                "failed to prepare bot room shared items query",
            ))?;
        let rows = stmt
            .query_map(params![room_id], bot_room_shared_item_from_row)
            .map_err(storage_err(
                "bot_room_shared_item_list_failed",
                "failed to query bot room shared items",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_room_shared_item_decode_failed",
                "failed to decode bot room shared item row",
            ))?);
        }
        Ok(out)
    }

    pub fn delete(conn: &Connection, id: &str) -> VibexResult<bool> {
        let changed = conn
            .execute_cached(
                "DELETE FROM bot_room_shared_items WHERE id = ?1",
                params![id],
            )
            .map_err(storage_err(
                "bot_room_shared_item_delete_failed",
                "failed to delete bot room shared item",
            ))?;
        Ok(changed > 0)
    }
}

fn bot_room_shared_item_from_row(row: &Row<'_>) -> rusqlite::Result<BotRoomSharedItemRecord> {
    let status_raw: String = row.get(6)?;
    Ok(BotRoomSharedItemRecord {
        id: row.get(0)?,
        room_id: row.get(1)?,
        title: row.get(2)?,
        assignee_instance_id: row.get(3)?,
        assignee_bot_id: parse_optional_id_sql(row.get::<_, Option<String>>(4)?, BotId::parse)?,
        assignee_label: row.get(5)?,
        status: BotRoomSharedItemStatus::parse(&status_raw).unwrap_or_default(),
        linked_pr_url: row.get(7)?,
        created_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
    })
}

// ---------------------------------------------------------------------------
// BotPeerDirectMessageRepository (Migration 114)
// ---------------------------------------------------------------------------

pub struct BotPeerDirectMessageRepository;

impl BotPeerDirectMessageRepository {
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        conn: &Connection,
        id: &str,
        instance_id: &str,
        remote_bot_id: &BotId,
        remote_bot_name: &str,
        trace_id: &str,
        idempotency_key: &str,
        prompt_text: &str,
        phase: PeerCollaborationPhase,
    ) -> VibexResult<vibex_core::PeerDirectChatMessage> {
        let now_ms = unix_timestamp_ms();
        conn.execute_cached(
            "INSERT INTO bot_peer_direct_messages (
                id, instance_id, remote_bot_id, remote_bot_name,
                trace_id, idempotency_key, prompt_text, phase,
                reply_text, error_text, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, NULL, ?9, ?10)",
            params![
                id,
                instance_id,
                remote_bot_id.as_str(),
                remote_bot_name.trim(),
                trace_id,
                idempotency_key,
                prompt_text,
                phase.as_str(),
                now_ms,
                now_ms,
            ],
        )
        .map_err(storage_err(
            "peer_direct_message_insert_failed",
            "failed to store direct peer Bot message",
        ))?;
        Self::get_by_id(conn, id)?.ok_or_else(|| {
            VibexError::storage(
                "peer_direct_message_missing",
                "direct peer Bot message disappeared after insert",
            )
        })
    }

    pub fn get_by_id(
        conn: &Connection,
        id: &str,
    ) -> VibexResult<Option<vibex_core::PeerDirectChatMessage>> {
        conn.query_row_cached(
            "SELECT id, instance_id, remote_bot_id, remote_bot_name,
                    trace_id, idempotency_key, prompt_text, phase,
                    reply_text, error_text, created_at_ms, updated_at_ms
             FROM bot_peer_direct_messages WHERE id = ?1",
            params![id],
            peer_direct_message_from_row,
        )
        .optional()
        .map_err(storage_err(
            "peer_direct_message_get_failed",
            "failed to load direct peer Bot message",
        ))
    }

    pub fn get_by_idempotency_key(
        conn: &Connection,
        key: &str,
    ) -> VibexResult<Option<vibex_core::PeerDirectChatMessage>> {
        conn.query_row_cached(
            "SELECT id, instance_id, remote_bot_id, remote_bot_name,
                    trace_id, idempotency_key, prompt_text, phase,
                    reply_text, error_text, created_at_ms, updated_at_ms
             FROM bot_peer_direct_messages WHERE idempotency_key = ?1",
            params![key],
            peer_direct_message_from_row,
        )
        .optional()
        .map_err(storage_err(
            "peer_direct_message_get_failed",
            "failed to load direct peer Bot message by idempotency key",
        ))
    }

    pub fn get_by_trace_id(
        conn: &Connection,
        trace_id: &str,
    ) -> VibexResult<Option<vibex_core::PeerDirectChatMessage>> {
        conn.query_row_cached(
            "SELECT id, instance_id, remote_bot_id, remote_bot_name,
                    trace_id, idempotency_key, prompt_text, phase,
                    reply_text, error_text, created_at_ms, updated_at_ms
             FROM bot_peer_direct_messages WHERE trace_id = ?1",
            params![trace_id],
            peer_direct_message_from_row,
        )
        .optional()
        .map_err(storage_err(
            "peer_direct_message_get_failed",
            "failed to load direct peer Bot message by trace id",
        ))
    }

    pub fn list_thread(
        conn: &Connection,
        instance_id: &str,
        remote_bot_id: &BotId,
    ) -> VibexResult<Vec<vibex_core::PeerDirectChatMessage>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, instance_id, remote_bot_id, remote_bot_name,
                        trace_id, idempotency_key, prompt_text, phase,
                        reply_text, error_text, created_at_ms, updated_at_ms
                 FROM bot_peer_direct_messages
                 WHERE instance_id = ?1 AND remote_bot_id = ?2
                 ORDER BY created_at_ms ASC, id ASC",
            )
            .map_err(storage_err(
                "peer_direct_message_list_failed",
                "failed to prepare direct peer Bot messages query",
            ))?;
        let rows = stmt
            .query_map(
                params![instance_id, remote_bot_id.as_str()],
                peer_direct_message_from_row,
            )
            .map_err(storage_err(
                "peer_direct_message_list_failed",
                "failed to query direct peer Bot messages",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "peer_direct_message_decode_failed",
                "failed to decode direct peer Bot message row",
            ))?);
        }
        Ok(out)
    }

    pub fn list_active_for_instance(
        conn: &Connection,
        instance_id: &str,
    ) -> VibexResult<Vec<vibex_core::PeerDirectChatMessage>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, instance_id, remote_bot_id, remote_bot_name,
                        trace_id, idempotency_key, prompt_text, phase,
                        reply_text, error_text, created_at_ms, updated_at_ms
                 FROM bot_peer_direct_messages
                 WHERE instance_id = ?1
                   AND phase NOT IN ('completed', 'declined', 'canceled', 'expired', 'failed')
                 ORDER BY created_at_ms ASC, id ASC",
            )
            .map_err(storage_err(
                "peer_direct_message_list_active_failed",
                "failed to prepare active direct peer Bot messages query",
            ))?;
        let rows = stmt
            .query_map(params![instance_id], peer_direct_message_from_row)
            .map_err(storage_err(
                "peer_direct_message_list_active_failed",
                "failed to query active direct peer Bot messages",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "peer_direct_message_decode_failed",
                "failed to decode direct peer Bot message row",
            ))?);
        }
        Ok(out)
    }

    pub fn list_active(conn: &Connection) -> VibexResult<Vec<vibex_core::PeerDirectChatMessage>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, instance_id, remote_bot_id, remote_bot_name,
                        trace_id, idempotency_key, prompt_text, phase,
                        reply_text, error_text, created_at_ms, updated_at_ms
                 FROM bot_peer_direct_messages
                 WHERE phase NOT IN ('completed', 'declined', 'canceled', 'expired', 'failed')
                 ORDER BY created_at_ms ASC, id ASC",
            )
            .map_err(storage_err(
                "peer_direct_message_list_active_failed",
                "failed to prepare active direct peer Bot messages query",
            ))?;
        let rows = stmt
            .query_map([], peer_direct_message_from_row)
            .map_err(storage_err(
                "peer_direct_message_list_active_failed",
                "failed to query active direct peer Bot messages",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "peer_direct_message_decode_failed",
                "failed to decode direct peer Bot message row",
            ))?);
        }
        Ok(out)
    }

    pub fn update_status(
        conn: &Connection,
        id: &str,
        phase: PeerCollaborationPhase,
        reply_text: Option<&str>,
        error_text: Option<&str>,
    ) -> VibexResult<Option<vibex_core::PeerDirectChatMessage>> {
        let now_ms = unix_timestamp_ms();
        let changed = conn
            .execute_cached(
                "UPDATE bot_peer_direct_messages
                 SET phase = ?2,
                     reply_text = COALESCE(?3, reply_text),
                     error_text = COALESCE(?4, error_text),
                     updated_at_ms = ?5
                 WHERE id = ?1",
                params![id, phase.as_str(), reply_text, error_text, now_ms],
            )
            .map_err(storage_err(
                "peer_direct_message_update_failed",
                "failed to update direct peer Bot message status",
            ))?;
        if changed == 0 {
            return Ok(None);
        }
        Self::get_by_id(conn, id)
    }

    pub fn clear_thread(
        conn: &Connection,
        instance_id: &str,
        remote_bot_id: &BotId,
    ) -> VibexResult<usize> {
        conn.execute_cached(
            "DELETE FROM bot_peer_direct_messages WHERE instance_id = ?1 AND remote_bot_id = ?2",
            params![instance_id, remote_bot_id.as_str()],
        )
        .map_err(storage_err(
            "peer_direct_message_clear_failed",
            "failed to clear direct peer Bot messages",
        ))
    }
}

fn peer_direct_message_from_row(
    row: &Row<'_>,
) -> rusqlite::Result<vibex_core::PeerDirectChatMessage> {
    let remote_bot_raw: String = row.get(2)?;
    let phase_raw: String = row.get(7)?;
    let remote_bot_id = BotId::parse(&remote_bot_raw).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            2,
            rusqlite::types::Type::Text,
            format!("invalid remote_bot_id '{remote_bot_raw}'").into(),
        )
    })?;
    let phase = PeerCollaborationPhase::parse(&phase_raw).unwrap_or(PeerCollaborationPhase::Failed);
    Ok(vibex_core::PeerDirectChatMessage {
        id: row.get(0)?,
        instance_id: row.get(1)?,
        remote_bot_id,
        remote_bot_name: row.get(3)?,
        trace_id: row.get(4)?,
        idempotency_key: row.get(5)?,
        prompt_text: row.get(6)?,
        phase,
        reply_text: row.get(8)?,
        error_text: row.get(9)?,
        created_at_ms: row.get(10)?,
        updated_at_ms: row.get(11)?,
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
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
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
            peer_link_preset: BotPeerLinkPreset::Off,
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
                default_peer_link_preset: BotPeerLinkPreset::ReviewBeforeSend,
                confirm_before_autonomous_ask: true,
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

    #[test]
    fn peer_link_presets_overrides_inbound_collabs_and_room_items_round_trip() {
        let mut conn = test_db();
        let (bot, session_id) = seed_bot_and_session(&mut conn);

        // Default Bot peer_link_preset is Off and updates durably.
        assert_eq!(bot.peer_link_preset, BotPeerLinkPreset::Off);
        let updated_bot = BotRepository::set_peer_link_preset(
            &conn,
            &bot.id,
            BotPeerLinkPreset::ReviewBeforeSend,
        )
        .expect("set peer link preset");
        assert_eq!(
            updated_bot.peer_link_preset,
            BotPeerLinkPreset::ReviewBeforeSend
        );

        let peer = PeerInstanceRepository::upsert(
            &conn,
            &UpsertPeerInstanceRequest {
                instance_id: "colleague-wang".to_string(),
                server_id: "srv_wang_1".to_string(),
                display_name: "Wang".to_string(),
                transport_kind: PeerTransportKind::Direct,
                endpoint_json: serde_json::json!({"url": "https://192.168.1.50:9443"}),
                credential_ref: "dev_wang".to_string(),
                trust_tier: PeerTrustTier::RestrictedPeer,
                default_peer_link_preset: BotPeerLinkPreset::RelayOnly,
                confirm_before_autonomous_ask: true,
                enabled: true,
            },
        )
        .expect("upsert colleague peer");
        assert_eq!(peer.trust_tier, PeerTrustTier::RestrictedPeer);
        assert_eq!(peer.default_peer_link_preset, BotPeerLinkPreset::RelayOnly);
        assert!(peer.confirm_before_autonomous_ask);

        // Per-colleague override round trip.
        let ov = BotPeerLinkOverrideRepository::upsert(
            &conn,
            &UpsertBotPeerLinkOverrideRequest {
                bot_id: bot.id.clone(),
                instance_id: "colleague-wang".to_string(),
                preset: BotPeerLinkPreset::TrustedAuto,
                allowed_project_ids: None,
                allowed_memory_topics: Some(vec!["auth-v2".to_string()]),
            },
        )
        .expect("upsert override");
        assert_eq!(ov.preset, BotPeerLinkPreset::TrustedAuto);
        assert_eq!(ov.allowed_memory_topics, Some(vec!["auth-v2".to_string()]));
        assert_eq!(
            BotPeerLinkOverrideRepository::list_for_bot(&conn, &bot.id)
                .unwrap()
                .len(),
            1
        );

        // Inbound collaboration durable state machine + idempotency + origin isolation.
        let origin_bot = BotId::new();
        let (inbound, created) = BotPeerInboundCollaborationRepository::reserve(
            &conn,
            &CreatePeerInboundCollaborationInput {
                id: "pic_1",
                origin_instance_id: "colleague-wang",
                origin_bot_id: &origin_bot,
                origin_bot_name: "WangBot",
                target_bot_id: &bot.id,
                peer_consult_session_id: Some(&session_id),
                linked_item_id: None,
                trace_id: "trace-colleague-1",
                idempotency_key: "idem-colleague-1",
                mode: PeerCollaborationMode::Consult,
                effective_preset: BotPeerLinkPreset::ReviewBeforeSend,
                phase: PeerCollaborationPhase::Running,
                round_index: 1,
                max_rounds: 5,
                title: "Auth v2 schema freeze",
                request_body: "Is refresh_token finalized?",
                expires_at_ms: unix_timestamp_ms() + 86_400_000,
            },
        )
        .expect("reserve inbound");
        assert!(created);
        assert_eq!(inbound.phase, PeerCollaborationPhase::Running);

        // Duplicate idempotency_key returns same row.
        let (dup, created_again) = BotPeerInboundCollaborationRepository::reserve(
            &conn,
            &CreatePeerInboundCollaborationInput {
                id: "pic_2",
                origin_instance_id: "colleague-wang",
                origin_bot_id: &origin_bot,
                origin_bot_name: "WangBot",
                target_bot_id: &bot.id,
                peer_consult_session_id: None,
                linked_item_id: None,
                trace_id: "trace-colleague-1",
                idempotency_key: "idem-colleague-1",
                mode: PeerCollaborationMode::Consult,
                effective_preset: BotPeerLinkPreset::ReviewBeforeSend,
                phase: PeerCollaborationPhase::Running,
                round_index: 1,
                max_rounds: 5,
                title: "Auth v2 schema freeze",
                request_body: "Is refresh_token finalized?",
                expires_at_ms: unix_timestamp_ms() + 86_400_000,
            },
        )
        .expect("reserve dup");
        assert!(!created_again);
        assert_eq!(dup.id, inbound.id);

        // Tenant lookup isolation: another peer cannot see colleague-wang's trace.
        assert!(
            BotPeerInboundCollaborationRepository::get_by_origin_and_trace(
                &conn,
                "other-colleague",
                "trace-colleague-1",
            )
            .unwrap()
            .is_none()
        );
        assert!(
            BotPeerInboundCollaborationRepository::get_by_origin_and_trace(
                &conn,
                "colleague-wang",
                "trace-colleague-1",
            )
            .unwrap()
            .is_some()
        );

        let drafted = BotPeerInboundCollaborationRepository::update_state(
            &conn,
            &inbound.id,
            PeerCollaborationPhase::DraftReady,
            None,
            Some("Draft reply with [REDACTED 20 chars]"),
            None,
            Some("Possible secret detected"),
            Some(1),
            None,
            None,
        )
        .expect("update state");
        assert_eq!(drafted.phase, PeerCollaborationPhase::DraftReady);
        assert_eq!(
            drafted.redaction_warning.as_deref(),
            Some("Possible secret detected")
        );

        // M2: expiry sweep transitions stale inbound row cleanly.
        let expired =
            BotPeerInboundCollaborationRepository::expire_stale(&conn, drafted.expires_at_ms + 1)
                .expect("expire stale inbound");
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].id, inbound.id);
        assert_eq!(expired[0].phase, PeerCollaborationPhase::Expired);

        // M2: atomic single-redemption CAS on outbound peer collaboration tickets.
        let (ticket, created) = BotRemoteDelegationRepository::reserve_peer_collaboration(
            &conn,
            &CreatePeerCollaborationLedgerInput {
                id: "brc_cas_1",
                bot_id: &bot.id,
                parent_session_id: &session_id,
                item_id: None,
                instance_id: "colleague-wang",
                instance_label: Some("Wang"),
                delegation_kind: BotRemoteDelegationKind::PeerConsult,
                trace_id: "trace-cas-1",
                idempotency_key: "idem-cas-1",
                target_bot_id: &origin_bot,
                target_bot_label: Some("WangBot"),
                title: Some("CAS ticket"),
                initial_status: BotRemoteDelegationStatus::Running,
            },
        )
        .expect("reserve cas ticket");
        assert!(created);
        assert!(ticket.expires_at_ms.is_some());
        let first_redeem = BotRemoteDelegationRepository::redeem_peer_collaboration_if_active(
            &conn,
            &ticket.id,
            BotRemoteDelegationStatus::Completed,
            PeerCollaborationPhase::Completed,
            Some(1),
            Some("Final answer"),
            None,
        )
        .expect("first redeem");
        assert!(first_redeem.is_some());
        let second_redeem = BotRemoteDelegationRepository::redeem_peer_collaboration_if_active(
            &conn,
            &ticket.id,
            BotRemoteDelegationStatus::Completed,
            PeerCollaborationPhase::Completed,
            Some(1),
            Some("Duplicate callback"),
            None,
        )
        .expect("second redeem");
        assert!(
            second_redeem.is_none(),
            "second redemption must be rejected atomically"
        );

        assert!(BotPeerLinkOverrideRepository::remove(&conn, &bot.id, "colleague-wang").unwrap());
    }
}
