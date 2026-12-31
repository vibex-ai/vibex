//! SQLite schema migration (`v115`) and durable repository for third-party
//! hosted Cloud Assistants inside Vibex Bot Space.

use crate::CachedConnectionExt as _;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use vibex_core::{
    AgentSession, BotId, BotItemId, BotSessionLink, BotWaitId,
    CLOUD_ASSISTANT_SEEN_RETENTION_LIMIT, CloudAssistantAccountId, CloudAssistantAccountRecord,
    CloudAssistantApprovalOption, CloudAssistantApprovalTicket, CloudAssistantApprovalTicketStatus,
    CloudAssistantConnectionState, CloudAssistantConnectorId, CloudAssistantConversationRecord,
    CloudAssistantHandoffGrant, CloudAssistantHandoffOrigin, CloudAssistantHandoffPhase,
    CloudAssistantHandoffRecord, TimelineItemId, VibexError, VibexResult, VibexSessionId,
    unix_timestamp_ms,
};

use crate::{AppliedMigrations, BotSessionRepository, SessionRepository, storage_err};

const CLOUD_ASSISTANTS_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS cloud_assistant_accounts (
    account_id              TEXT PRIMARY KEY,
    connector_id            TEXT NOT NULL,
    bot_id                  TEXT NOT NULL UNIQUE REFERENCES bots(id) ON DELETE CASCADE,
    remote_account_id       TEXT NOT NULL,
    display_name            TEXT,
    account_email           TEXT,
    accent_color            TEXT,
    secret_ref              TEXT,
    connection_state        TEXT NOT NULL,
    state_detail            TEXT,
    receive_proactive       INTEGER NOT NULL DEFAULT 1,
    last_synced_at_ms       INTEGER,
    connector_meta_json     TEXT NOT NULL DEFAULT '{}',
    created_at_ms           INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    UNIQUE(connector_id, remote_account_id)
);

CREATE INDEX IF NOT EXISTS idx_cloud_assistant_accounts_state
    ON cloud_assistant_accounts(connection_state, updated_at_ms DESC);

CREATE TABLE IF NOT EXISTS cloud_assistant_conversations (
    account_id              TEXT NOT NULL REFERENCES cloud_assistant_accounts(account_id) ON DELETE CASCADE,
    remote_conversation_id  TEXT NOT NULL,
    session_id              TEXT NOT NULL UNIQUE REFERENCES agent_sessions(session_id) ON DELETE CASCADE,
    title                   TEXT NOT NULL DEFAULT '',
    is_primary              INTEGER NOT NULL DEFAULT 0,
    initial_imported        INTEGER NOT NULL DEFAULT 0,
    asking_in_flight        INTEGER NOT NULL DEFAULT 0,
    active_handoff_id       TEXT,
    remote_cursor           TEXT,
    last_used_at_ms         INTEGER NOT NULL,
    last_polled_at_ms       INTEGER,
    archived                INTEGER NOT NULL DEFAULT 0,
    created_at_ms           INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    PRIMARY KEY (account_id, remote_conversation_id)
);

CREATE INDEX IF NOT EXISTS idx_cloud_assistant_conversations_used
    ON cloud_assistant_conversations(account_id, archived, last_used_at_ms DESC);

CREATE TABLE IF NOT EXISTS cloud_assistant_seen_messages (
    account_id              TEXT NOT NULL REFERENCES cloud_assistant_accounts(account_id) ON DELETE CASCADE,
    remote_conversation_id  TEXT NOT NULL,
    remote_message_id       TEXT NOT NULL,
    timeline_item_id        TEXT NOT NULL,
    content_hash            TEXT NOT NULL,
    is_streaming            INTEGER NOT NULL DEFAULT 0,
    seen_seq                INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    PRIMARY KEY (account_id, remote_conversation_id, remote_message_id)
);

CREATE INDEX IF NOT EXISTS idx_cloud_assistant_seen_seq
    ON cloud_assistant_seen_messages(account_id, remote_conversation_id, seen_seq DESC);

CREATE TABLE IF NOT EXISTS cloud_assistant_pending_echoes (
    echo_id                 TEXT PRIMARY KEY,
    account_id              TEXT NOT NULL REFERENCES cloud_assistant_accounts(account_id) ON DELETE CASCADE,
    remote_conversation_id  TEXT NOT NULL,
    timeline_item_id        TEXT NOT NULL,
    client_ref              TEXT,
    normalized_text_sha256  TEXT NOT NULL,
    created_at_ms           INTEGER NOT NULL,
    expires_at_ms           INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_cloud_assistant_pending_echoes_conv
    ON cloud_assistant_pending_echoes(account_id, remote_conversation_id, expires_at_ms DESC);

CREATE TABLE IF NOT EXISTS cloud_assistant_approval_tickets (
    ticket_id               TEXT PRIMARY KEY,
    account_id              TEXT NOT NULL REFERENCES cloud_assistant_accounts(account_id) ON DELETE CASCADE,
    remote_conversation_id  TEXT NOT NULL,
    remote_ask_id           TEXT NOT NULL,
    remote_ask_kind         TEXT NOT NULL DEFAULT '',
    bot_item_id             TEXT,
    handoff_id              TEXT,
    title                   TEXT NOT NULL,
    detail                  TEXT NOT NULL DEFAULT '',
    options_json            TEXT NOT NULL DEFAULT '[]',
    external_url            TEXT,
    once_only               INTEGER NOT NULL DEFAULT 0,
    status                  TEXT NOT NULL,
    created_at_ms           INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    UNIQUE(account_id, remote_conversation_id, remote_ask_id)
);

CREATE INDEX IF NOT EXISTS idx_cloud_assistant_approvals_pending
    ON cloud_assistant_approval_tickets(status, account_id, created_at_ms ASC);

CREATE TABLE IF NOT EXISTS cloud_assistant_handoffs (
    handoff_id              TEXT PRIMARY KEY,
    idempotency_key         TEXT NOT NULL UNIQUE,
    source_bot_id           TEXT,
    source_session_id       TEXT NOT NULL,
    source_room_id          TEXT,
    source_origin           TEXT NOT NULL,
    target_account_id       TEXT NOT NULL REFERENCES cloud_assistant_accounts(account_id) ON DELETE CASCADE,
    target_bot_id           TEXT NOT NULL,
    remote_conversation_id  TEXT,
    title                   TEXT NOT NULL,
    outbound_prompt         TEXT NOT NULL,
    outbound_summary        TEXT NOT NULL DEFAULT '',
    redaction_warning       INTEGER NOT NULL DEFAULT 0,
    phase                   TEXT NOT NULL,
    result_summary          TEXT,
    failure_code            TEXT,
    failure_message         TEXT,
    bot_wait_id             TEXT,
    expires_at_ms           INTEGER NOT NULL,
    redeemed_at_ms          INTEGER,
    created_at_ms           INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_cloud_assistant_handoffs_active
    ON cloud_assistant_handoffs(phase, target_account_id, updated_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_cloud_assistant_handoffs_source
    ON cloud_assistant_handoffs(source_bot_id, updated_at_ms DESC);

CREATE TABLE IF NOT EXISTS cloud_assistant_handoff_grants (
    source_bot_id           TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    target_account_id       TEXT NOT NULL REFERENCES cloud_assistant_accounts(account_id) ON DELETE CASCADE,
    auto_approve_handoff    INTEGER NOT NULL DEFAULT 0,
    allow_in_routines       INTEGER NOT NULL DEFAULT 0,
    max_routine_runs_day    INTEGER NOT NULL DEFAULT 5,
    granted_at_ms           INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    PRIMARY KEY (source_bot_id, target_account_id)
);
"#;

fn table_has_column(conn: &Connection, table: &str, column: &str) -> VibexResult<bool> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&sql).map_err(storage_err(
        "migration_check_failed",
        "failed to inspect table columns for cloud assistant migration",
    ))?;
    let mut rows = stmt.query([]).map_err(storage_err(
        "migration_check_failed",
        "failed to query table_info for cloud assistant migration",
    ))?;
    while let Some(row) = rows.next().map_err(storage_err(
        "migration_check_failed",
        "failed to iterate table_info rows",
    ))? {
        let name: String = row.get(1).map_err(storage_err(
            "migration_check_failed",
            "failed to read column name",
        ))?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn apply_cloud_assistants(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 115;
    const NAME: &str = "cloud_assistants_phase1";

    let has_backing_kind = table_has_column(conn, "bots", "backing_kind")?;
    let has_cloud_account_id = table_has_column(conn, "bots", "cloud_assistant_account_id")?;
    if migrations.contains(VERSION) && has_backing_kind && has_cloud_account_id {
        conn.execute_batch(CLOUD_ASSISTANTS_SCHEMA_SQL)
            .map_err(storage_err(
                "migration_apply_failed",
                "failed to ensure cloud assistant tables",
            ))?;
        return Ok(());
    }

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage_err(
            "migration_transaction_failed",
            "failed to start cloud assistants migration transaction",
        ))?;

    if !has_backing_kind {
        tx.execute(
            "ALTER TABLE bots ADD COLUMN backing_kind TEXT NOT NULL DEFAULT 'local_runtime'",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add backing_kind column to bots",
        ))?;
    }
    if !has_cloud_account_id {
        tx.execute(
            "ALTER TABLE bots ADD COLUMN cloud_assistant_account_id TEXT NULL",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add cloud_assistant_account_id column to bots",
        ))?;
    }
    tx.execute_batch(CLOUD_ASSISTANTS_SCHEMA_SQL)
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to create cloud assistant tables",
        ))?;
    tx.execute(
        "INSERT OR IGNORE INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record cloud assistants migration",
    ))?;
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit cloud assistants migration",
    ))?;
    migrations.record(VERSION, NAME);
    Ok(())
}

pub(crate) fn apply_cloud_assistants_phase2(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 116;
    const NAME: &str = "cloud_assistants_phase2";

    let has_plugin_id = table_has_column(conn, "cloud_assistant_accounts", "plugin_id")?;
    let has_plugin_version = table_has_column(conn, "cloud_assistant_accounts", "plugin_version")?;
    let has_handoff_source_room_id =
        table_has_column(conn, "cloud_assistant_handoffs", "source_room_id")?;
    if migrations.contains(VERSION)
        && has_plugin_id
        && has_plugin_version
        && has_handoff_source_room_id
    {
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_cloud_assistant_accounts_plugin
                ON cloud_assistant_accounts(plugin_id, connection_state)",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to ensure cloud assistant plugin index",
        ))?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_cloud_assistant_handoffs_room
                ON cloud_assistant_handoffs(source_room_id, updated_at_ms DESC)",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to ensure cloud assistant room handoff index",
        ))?;
        return Ok(());
    }

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage_err(
            "migration_transaction_failed",
            "failed to start cloud assistants phase 2 migration transaction",
        ))?;

    if !has_plugin_id {
        tx.execute(
            "ALTER TABLE cloud_assistant_accounts ADD COLUMN plugin_id TEXT NULL",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add plugin_id column to cloud_assistant_accounts",
        ))?;
    }
    if !has_plugin_version {
        tx.execute(
            "ALTER TABLE cloud_assistant_accounts ADD COLUMN plugin_version TEXT NULL",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add plugin_version column to cloud_assistant_accounts",
        ))?;
    }
    if !has_handoff_source_room_id {
        tx.execute(
            "ALTER TABLE cloud_assistant_handoffs ADD COLUMN source_room_id TEXT NULL",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add source_room_id column to cloud_assistant_handoffs",
        ))?;
    }
    tx.execute(
        "CREATE INDEX IF NOT EXISTS idx_cloud_assistant_accounts_plugin
            ON cloud_assistant_accounts(plugin_id, connection_state)",
        [],
    )
    .map_err(storage_err(
        "migration_apply_failed",
        "failed to create cloud assistant plugin index",
    ))?;
    tx.execute(
        "CREATE INDEX IF NOT EXISTS idx_cloud_assistant_handoffs_room
            ON cloud_assistant_handoffs(source_room_id, updated_at_ms DESC)",
        [],
    )
    .map_err(storage_err(
        "migration_apply_failed",
        "failed to create cloud assistant room handoff index",
    ))?;
    tx.execute(
        "INSERT OR IGNORE INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record cloud assistants phase 2 migration",
    ))?;
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit cloud assistants phase 2 migration",
    ))?;
    migrations.record(VERSION, NAME);
    Ok(())
}

/// Seen remote message row for deterministic deduplication & streaming diffing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudAssistantSeenMessageRecord {
    pub account_id: CloudAssistantAccountId,
    pub remote_conversation_id: String,
    pub remote_message_id: String,
    pub timeline_item_id: TimelineItemId,
    pub content_hash: String,
    pub is_streaming: bool,
    pub seen_seq: i64,
    pub updated_at_ms: i64,
}

/// Pending outbound echo row preventing duplicate user bubbles on cloud read-back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudAssistantPendingEchoRecord {
    pub echo_id: String,
    pub account_id: CloudAssistantAccountId,
    pub remote_conversation_id: String,
    pub timeline_item_id: TimelineItemId,
    pub client_ref: Option<String>,
    pub normalized_text_sha256: String,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
}

fn parse_id_sql<T>(raw: String, parse: fn(String) -> VibexResult<T>) -> rusqlite::Result<T> {
    parse(raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                err.to_string(),
            )),
        )
    })
}

fn parse_opt_id_sql<T>(
    raw: Option<String>,
    parse: fn(String) -> VibexResult<T>,
) -> rusqlite::Result<Option<T>> {
    match raw {
        Some(value) => Ok(Some(parse_id_sql(value, parse)?)),
        None => Ok(None),
    }
}

fn map_account_row(row: &Row<'_>) -> rusqlite::Result<CloudAssistantAccountRecord> {
    Ok(CloudAssistantAccountRecord {
        account_id: parse_id_sql(row.get("account_id")?, CloudAssistantAccountId::parse)?,
        connector_id: parse_id_sql(row.get("connector_id")?, CloudAssistantConnectorId::parse)?,
        plugin_id: row.get("plugin_id")?,
        plugin_version: row.get("plugin_version")?,
        bot_id: parse_id_sql(row.get("bot_id")?, BotId::parse)?,
        remote_account_id: row.get("remote_account_id")?,
        display_name: row.get("display_name")?,
        account_email: row.get("account_email")?,
        accent_color: row.get("accent_color")?,
        secret_ref: row.get("secret_ref")?,
        connection_state: CloudAssistantConnectionState::from_db_str(
            &row.get::<_, String>("connection_state")?,
        ),
        state_detail: row.get("state_detail")?,
        receive_proactive: row.get::<_, i64>("receive_proactive")? != 0,
        last_synced_at_ms: row.get("last_synced_at_ms")?,
        connector_meta_json: row.get("connector_meta_json")?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_conversation_row(row: &Row<'_>) -> rusqlite::Result<CloudAssistantConversationRecord> {
    Ok(CloudAssistantConversationRecord {
        account_id: parse_id_sql(row.get("account_id")?, CloudAssistantAccountId::parse)?,
        remote_conversation_id: row.get("remote_conversation_id")?,
        session_id: parse_id_sql(row.get("session_id")?, VibexSessionId::parse)?,
        title: row.get("title")?,
        is_primary: row.get::<_, i64>("is_primary")? != 0,
        initial_imported: row.get::<_, i64>("initial_imported")? != 0,
        asking_in_flight: row.get::<_, i64>("asking_in_flight")? != 0,
        active_handoff_id: row.get("active_handoff_id")?,
        remote_cursor: row.get("remote_cursor")?,
        last_used_at_ms: row.get("last_used_at_ms")?,
        last_polled_at_ms: row.get("last_polled_at_ms")?,
        archived: row.get::<_, i64>("archived")? != 0,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_seen_row(row: &Row<'_>) -> rusqlite::Result<CloudAssistantSeenMessageRecord> {
    Ok(CloudAssistantSeenMessageRecord {
        account_id: parse_id_sql(row.get("account_id")?, CloudAssistantAccountId::parse)?,
        remote_conversation_id: row.get("remote_conversation_id")?,
        remote_message_id: row.get("remote_message_id")?,
        timeline_item_id: parse_id_sql(row.get("timeline_item_id")?, TimelineItemId::parse)?,
        content_hash: row.get("content_hash")?,
        is_streaming: row.get::<_, i64>("is_streaming")? != 0,
        seen_seq: row.get("seen_seq")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_echo_row(row: &Row<'_>) -> rusqlite::Result<CloudAssistantPendingEchoRecord> {
    Ok(CloudAssistantPendingEchoRecord {
        echo_id: row.get("echo_id")?,
        account_id: parse_id_sql(row.get("account_id")?, CloudAssistantAccountId::parse)?,
        remote_conversation_id: row.get("remote_conversation_id")?,
        timeline_item_id: parse_id_sql(row.get("timeline_item_id")?, TimelineItemId::parse)?,
        client_ref: row.get("client_ref")?,
        normalized_text_sha256: row.get("normalized_text_sha256")?,
        created_at_ms: row.get("created_at_ms")?,
        expires_at_ms: row.get("expires_at_ms")?,
    })
}

fn map_approval_row(row: &Row<'_>) -> rusqlite::Result<CloudAssistantApprovalTicket> {
    let options_raw: String = row.get("options_json")?;
    let options: Vec<CloudAssistantApprovalOption> =
        serde_json::from_str(&options_raw).unwrap_or_default();
    Ok(CloudAssistantApprovalTicket {
        ticket_id: row.get("ticket_id")?,
        account_id: parse_id_sql(row.get("account_id")?, CloudAssistantAccountId::parse)?,
        remote_conversation_id: row.get("remote_conversation_id")?,
        remote_ask_id: row.get("remote_ask_id")?,
        remote_ask_kind: row.get("remote_ask_kind")?,
        bot_item_id: parse_opt_id_sql(row.get("bot_item_id")?, BotItemId::parse)?,
        handoff_id: row.get("handoff_id")?,
        title: row.get("title")?,
        detail: row.get("detail")?,
        options,
        external_url: row.get("external_url")?,
        once_only: row.get::<_, i64>("once_only")? != 0,
        status: CloudAssistantApprovalTicketStatus::from_db_str(&row.get::<_, String>("status")?),
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_handoff_row(row: &Row<'_>) -> rusqlite::Result<CloudAssistantHandoffRecord> {
    Ok(CloudAssistantHandoffRecord {
        handoff_id: row.get("handoff_id")?,
        idempotency_key: row.get("idempotency_key")?,
        source_bot_id: parse_opt_id_sql(row.get("source_bot_id")?, BotId::parse)?,
        source_session_id: parse_id_sql(row.get("source_session_id")?, VibexSessionId::parse)?,
        source_room_id: row.get("source_room_id")?,
        source_origin: CloudAssistantHandoffOrigin::from_db_str(
            &row.get::<_, String>("source_origin")?,
        ),
        target_account_id: parse_id_sql(
            row.get("target_account_id")?,
            CloudAssistantAccountId::parse,
        )?,
        target_bot_id: parse_id_sql(row.get("target_bot_id")?, BotId::parse)?,
        remote_conversation_id: row.get("remote_conversation_id")?,
        title: row.get("title")?,
        outbound_prompt: row.get("outbound_prompt")?,
        outbound_summary: row.get("outbound_summary")?,
        redaction_warning: row.get::<_, i64>("redaction_warning")? != 0,
        phase: CloudAssistantHandoffPhase::from_db_str(&row.get::<_, String>("phase")?),
        result_summary: row.get("result_summary")?,
        failure_code: row.get("failure_code")?,
        failure_message: row.get("failure_message")?,
        bot_wait_id: parse_opt_id_sql(row.get("bot_wait_id")?, BotWaitId::parse)?,
        expires_at_ms: row.get("expires_at_ms")?,
        redeemed_at_ms: row.get("redeemed_at_ms")?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_grant_row(row: &Row<'_>) -> rusqlite::Result<CloudAssistantHandoffGrant> {
    Ok(CloudAssistantHandoffGrant {
        source_bot_id: parse_id_sql(row.get("source_bot_id")?, BotId::parse)?,
        target_account_id: parse_id_sql(
            row.get("target_account_id")?,
            CloudAssistantAccountId::parse,
        )?,
        auto_approve_handoff: row.get::<_, i64>("auto_approve_handoff")? != 0,
        allow_in_routines: row.get::<_, i64>("allow_in_routines")? != 0,
        max_routine_runs_day: u32::try_from(row.get::<_, i64>("max_routine_runs_day")?.max(0))
            .unwrap_or(5),
        granted_at_ms: row.get("granted_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

pub struct CloudAssistantRepository;

impl CloudAssistantRepository {
    // --- Accounts ---

    pub fn insert_account(
        conn: &mut Connection,
        record: &CloudAssistantAccountRecord,
    ) -> VibexResult<()> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start cloud assistant account insert transaction",
            ))?;
        tx.execute_cached(
            "INSERT INTO cloud_assistant_accounts (
                account_id, connector_id, plugin_id, plugin_version, bot_id, remote_account_id,
                display_name, account_email, accent_color, secret_ref, connection_state,
                state_detail, receive_proactive, last_synced_at_ms, connector_meta_json,
                created_at_ms, updated_at_ms
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10, ?11,
                ?12, ?13, ?14, ?15,
                ?16, ?17
            )",
            params![
                record.account_id.as_str(),
                record.connector_id.as_str(),
                record.plugin_id,
                record.plugin_version,
                record.bot_id.as_str(),
                record.remote_account_id,
                record.display_name,
                record.account_email,
                record.accent_color,
                record.secret_ref,
                record.connection_state.as_db_str(),
                record.state_detail,
                i64::from(record.receive_proactive),
                record.last_synced_at_ms,
                record.connector_meta_json,
                record.created_at_ms,
                record.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "cloud_assistant_account_insert_failed",
            "failed to insert cloud assistant account",
        ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit cloud assistant account insert",
        ))
    }

    pub fn get_account(
        conn: &Connection,
        account_id: &CloudAssistantAccountId,
    ) -> VibexResult<Option<CloudAssistantAccountRecord>> {
        conn.query_row_cached(
            "SELECT * FROM cloud_assistant_accounts WHERE account_id = ?1",
            params![account_id.as_str()],
            map_account_row,
        )
        .optional()
        .map_err(storage_err(
            "cloud_assistant_account_get_failed",
            "failed to load cloud assistant account",
        ))
    }

    pub fn get_account_by_bot_id(
        conn: &Connection,
        bot_id: &BotId,
    ) -> VibexResult<Option<CloudAssistantAccountRecord>> {
        conn.query_row_cached(
            "SELECT * FROM cloud_assistant_accounts WHERE bot_id = ?1",
            params![bot_id.as_str()],
            map_account_row,
        )
        .optional()
        .map_err(storage_err(
            "cloud_assistant_account_get_by_bot_failed",
            "failed to load cloud assistant account by bot id",
        ))
    }

    pub fn find_account_by_remote(
        conn: &Connection,
        connector_id: &CloudAssistantConnectorId,
        remote_account_id: &str,
    ) -> VibexResult<Option<CloudAssistantAccountRecord>> {
        conn.query_row_cached(
            "SELECT * FROM cloud_assistant_accounts
             WHERE connector_id = ?1 AND remote_account_id = ?2",
            params![connector_id.as_str(), remote_account_id],
            map_account_row,
        )
        .optional()
        .map_err(storage_err(
            "cloud_assistant_account_find_failed",
            "failed to look up cloud assistant account by remote identity",
        ))
    }

    pub fn list_accounts(conn: &Connection) -> VibexResult<Vec<CloudAssistantAccountRecord>> {
        let mut stmt = conn
            .prepare_cached("SELECT * FROM cloud_assistant_accounts ORDER BY created_at_ms ASC")
            .map_err(storage_err(
                "cloud_assistant_account_list_failed",
                "failed to prepare cloud assistant account list",
            ))?;
        let rows = stmt.query_map([], map_account_row).map_err(storage_err(
            "cloud_assistant_account_list_failed",
            "failed to query cloud assistant accounts",
        ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "cloud_assistant_account_decode_failed",
                "failed to decode cloud assistant account",
            ))?);
        }
        Ok(out)
    }

    pub fn list_accounts_by_plugin(
        conn: &Connection,
        plugin_id: &str,
    ) -> VibexResult<Vec<CloudAssistantAccountRecord>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT * FROM cloud_assistant_accounts
                 WHERE plugin_id = ?1
                 ORDER BY created_at_ms ASC",
            )
            .map_err(storage_err(
                "cloud_assistant_account_list_by_plugin_failed",
                "failed to prepare cloud assistant account list by plugin",
            ))?;
        let rows = stmt
            .query_map(params![plugin_id], map_account_row)
            .map_err(storage_err(
                "cloud_assistant_account_list_by_plugin_failed",
                "failed to query cloud assistant accounts by plugin",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "cloud_assistant_account_decode_failed",
                "failed to decode cloud assistant account",
            ))?);
        }
        Ok(out)
    }

    pub fn list_plugin_accounts(
        conn: &Connection,
    ) -> VibexResult<Vec<CloudAssistantAccountRecord>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT * FROM cloud_assistant_accounts
                 WHERE plugin_id IS NOT NULL
                 ORDER BY created_at_ms ASC",
            )
            .map_err(storage_err(
                "cloud_assistant_plugin_account_list_failed",
                "failed to prepare plugin cloud assistant account list",
            ))?;
        let rows = stmt.query_map([], map_account_row).map_err(storage_err(
            "cloud_assistant_plugin_account_list_failed",
            "failed to query plugin cloud assistant accounts",
        ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "cloud_assistant_account_decode_failed",
                "failed to decode cloud assistant account",
            ))?);
        }
        Ok(out)
    }

    /// Atomically transitions all Cloud Assistant accounts owned by `plugin_id`
    /// whose current state matches `from_states` (or all accounts when `None`)
    /// into `next_state`. Returns only the accounts that actually changed.
    pub fn transition_plugin_accounts_state(
        conn: &mut Connection,
        plugin_id: &str,
        from_states: Option<&[CloudAssistantConnectionState]>,
        next_state: CloudAssistantConnectionState,
        detail: Option<&str>,
        plugin_version: Option<&str>,
    ) -> VibexResult<Vec<CloudAssistantAccountRecord>> {
        let now = unix_timestamp_ms();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start plugin cloud assistant state transition transaction",
            ))?;
        let existing = {
            let mut stmt = tx
                .prepare_cached(
                    "SELECT * FROM cloud_assistant_accounts
                     WHERE plugin_id = ?1
                     ORDER BY created_at_ms ASC",
                )
                .map_err(storage_err(
                    "cloud_assistant_plugin_transition_failed",
                    "failed to query plugin cloud assistant accounts in transition",
                ))?;
            let rows = stmt
                .query_map(params![plugin_id], map_account_row)
                .map_err(storage_err(
                    "cloud_assistant_plugin_transition_failed",
                    "failed to map plugin cloud assistant accounts in transition",
                ))?;
            let mut records = Vec::new();
            for row in rows {
                records.push(row.map_err(storage_err(
                    "cloud_assistant_account_decode_failed",
                    "failed to decode cloud assistant account",
                ))?);
            }
            records
        };

        let mut updated_records = Vec::new();
        for mut record in existing {
            if let Some(allowed) = from_states
                && !allowed.contains(&record.connection_state)
            {
                continue;
            }
            let version_changed = plugin_version
                .is_some_and(|version| record.plugin_version.as_deref() != Some(version));
            let state_changed = record.connection_state != next_state;
            let detail_changed = record.state_detail.as_deref() != detail;
            if !state_changed && !detail_changed && !version_changed {
                continue;
            }
            tx.execute_cached(
                "UPDATE cloud_assistant_accounts SET
                    connection_state = ?2,
                    state_detail = ?3,
                    plugin_version = COALESCE(?4, plugin_version),
                    updated_at_ms = ?5
                 WHERE account_id = ?1",
                params![
                    record.account_id.as_str(),
                    next_state.as_db_str(),
                    detail,
                    plugin_version,
                    now,
                ],
            )
            .map_err(storage_err(
                "cloud_assistant_plugin_transition_failed",
                "failed to update plugin cloud assistant account state",
            ))?;
            record.connection_state = next_state;
            record.state_detail = detail.map(ToOwned::to_owned);
            if let Some(version) = plugin_version {
                record.plugin_version = Some(version.to_string());
            }
            record.updated_at_ms = now;
            updated_records.push(record);
        }

        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit plugin cloud assistant state transition",
        ))?;
        Ok(updated_records)
    }

    pub fn update_account(
        conn: &mut Connection,
        record: &CloudAssistantAccountRecord,
    ) -> VibexResult<()> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start cloud assistant account update transaction",
            ))?;
        let changed = tx
            .execute_cached(
                "UPDATE cloud_assistant_accounts SET
                    plugin_id = ?2,
                    plugin_version = ?3,
                    display_name = ?4,
                    account_email = ?5,
                    accent_color = ?6,
                    secret_ref = ?7,
                    connection_state = ?8,
                    state_detail = ?9,
                    receive_proactive = ?10,
                    last_synced_at_ms = ?11,
                    connector_meta_json = ?12,
                    updated_at_ms = ?13
                 WHERE account_id = ?1",
                params![
                    record.account_id.as_str(),
                    record.plugin_id,
                    record.plugin_version,
                    record.display_name,
                    record.account_email,
                    record.accent_color,
                    record.secret_ref,
                    record.connection_state.as_db_str(),
                    record.state_detail,
                    i64::from(record.receive_proactive),
                    record.last_synced_at_ms,
                    record.connector_meta_json,
                    record.updated_at_ms,
                ],
            )
            .map_err(storage_err(
                "cloud_assistant_account_update_failed",
                "failed to update cloud assistant account",
            ))?;
        if changed == 0 {
            return Err(VibexError::storage(
                "cloud_assistant_account_not_found",
                "cloud assistant account not found",
            ));
        }
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit cloud assistant account update",
        ))
    }

    pub fn update_account_state(
        conn: &mut Connection,
        account_id: &CloudAssistantAccountId,
        state: CloudAssistantConnectionState,
        detail: Option<&str>,
        synced_at_ms: Option<i64>,
    ) -> VibexResult<Option<CloudAssistantAccountRecord>> {
        let now = unix_timestamp_ms();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start cloud assistant state update transaction",
            ))?;
        let changed = tx
            .execute_cached(
                "UPDATE cloud_assistant_accounts SET
                    connection_state = ?2,
                    state_detail = ?3,
                    last_synced_at_ms = COALESCE(?4, last_synced_at_ms),
                    updated_at_ms = ?5
                 WHERE account_id = ?1",
                params![
                    account_id.as_str(),
                    state.as_db_str(),
                    detail,
                    synced_at_ms,
                    now,
                ],
            )
            .map_err(storage_err(
                "cloud_assistant_state_update_failed",
                "failed to update cloud assistant connection state",
            ))?;
        if changed == 0 {
            return Ok(None);
        }
        let updated = tx
            .query_row_cached(
                "SELECT * FROM cloud_assistant_accounts WHERE account_id = ?1",
                params![account_id.as_str()],
                map_account_row,
            )
            .optional()
            .map_err(storage_err(
                "cloud_assistant_account_get_failed",
                "failed to reload cloud assistant account after state update",
            ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit cloud assistant state update",
        ))?;
        Ok(updated)
    }

    pub fn delete_account(
        conn: &mut Connection,
        account_id: &CloudAssistantAccountId,
    ) -> VibexResult<bool> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start cloud assistant delete transaction",
            ))?;
        let removed = tx
            .execute_cached(
                "DELETE FROM cloud_assistant_accounts WHERE account_id = ?1",
                params![account_id.as_str()],
            )
            .map_err(storage_err(
                "cloud_assistant_account_delete_failed",
                "failed to delete cloud assistant account",
            ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit cloud assistant delete",
        ))?;
        Ok(removed > 0)
    }

    // --- Conversations ---

    pub fn upsert_conversation(
        conn: &mut Connection,
        record: &CloudAssistantConversationRecord,
    ) -> VibexResult<()> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start cloud assistant conversation upsert",
            ))?;
        tx.execute_cached(
            "INSERT INTO cloud_assistant_conversations (
                account_id, remote_conversation_id, session_id, title, is_primary,
                initial_imported, asking_in_flight, active_handoff_id, remote_cursor,
                last_used_at_ms, last_polled_at_ms, archived, created_at_ms, updated_at_ms
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13, ?14
            )
            ON CONFLICT(account_id, remote_conversation_id) DO UPDATE SET
                title = excluded.title,
                is_primary = excluded.is_primary,
                initial_imported = excluded.initial_imported,
                asking_in_flight = excluded.asking_in_flight,
                active_handoff_id = excluded.active_handoff_id,
                remote_cursor = excluded.remote_cursor,
                last_used_at_ms = excluded.last_used_at_ms,
                last_polled_at_ms = excluded.last_polled_at_ms,
                archived = excluded.archived,
                updated_at_ms = excluded.updated_at_ms",
            params![
                record.account_id.as_str(),
                record.remote_conversation_id,
                record.session_id.as_str(),
                record.title,
                i64::from(record.is_primary),
                i64::from(record.initial_imported),
                i64::from(record.asking_in_flight),
                record.active_handoff_id,
                record.remote_cursor,
                record.last_used_at_ms,
                record.last_polled_at_ms,
                i64::from(record.archived),
                record.created_at_ms,
                record.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "cloud_assistant_conversation_upsert_failed",
            "failed to upsert cloud assistant conversation",
        ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit cloud assistant conversation upsert",
        ))
    }

    /// Atomically ensures a mirrored Cloud Assistant conversation row together
    /// with its backing `agent_sessions` and `bot_sessions(kind = 'cloud_mirror')`
    /// rows inside a single `BEGIN IMMEDIATE` transaction.
    ///
    /// If another caller concurrently materialized `(account_id, remote_conversation_id)`
    /// first (with a non-deleted session), returns `(existing_session, existing_conv, false)`
    /// without inserting any orphan `agent_sessions` or `bot_sessions` row.
    pub fn ensure_cloud_mirror_session(
        conn: &mut Connection,
        session: &AgentSession,
        bot_link: &BotSessionLink,
        conv: &CloudAssistantConversationRecord,
    ) -> VibexResult<(AgentSession, CloudAssistantConversationRecord, bool)> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start atomic cloud mirror session creation transaction",
            ))?;
        if let Some(existing_conv) = tx
            .query_row_cached(
                "SELECT * FROM cloud_assistant_conversations
                 WHERE account_id = ?1 AND remote_conversation_id = ?2",
                params![conv.account_id.as_str(), conv.remote_conversation_id],
                map_conversation_row,
            )
            .optional()
            .map_err(storage_err(
                "cloud_assistant_conversation_get_failed",
                "failed to check existing cloud assistant conversation",
            ))?
            && let Some(existing_session) = SessionRepository::get(&tx, &existing_conv.session_id)?
            && existing_session.deleted_at_ms.is_none()
        {
            tx.commit().map_err(storage_err(
                "cloud_assistant_tx_commit_failed",
                "failed to commit existing cloud mirror lookup",
            ))?;
            return Ok((existing_session, existing_conv, false));
        }

        SessionRepository::insert(&tx, session)?;
        debug_assert_eq!(bot_link.session_id, session.id);
        BotSessionRepository::link(&tx, bot_link)?;
        tx.execute_cached(
            "INSERT INTO cloud_assistant_conversations (
                account_id, remote_conversation_id, session_id, title, is_primary,
                initial_imported, asking_in_flight, active_handoff_id, remote_cursor,
                last_used_at_ms, last_polled_at_ms, archived, created_at_ms, updated_at_ms
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13, ?14
            )
            ON CONFLICT(account_id, remote_conversation_id) DO UPDATE SET
                session_id = excluded.session_id,
                title = excluded.title,
                is_primary = excluded.is_primary,
                initial_imported = excluded.initial_imported,
                asking_in_flight = excluded.asking_in_flight,
                active_handoff_id = excluded.active_handoff_id,
                remote_cursor = excluded.remote_cursor,
                last_used_at_ms = excluded.last_used_at_ms,
                last_polled_at_ms = excluded.last_polled_at_ms,
                archived = excluded.archived,
                updated_at_ms = excluded.updated_at_ms",
            params![
                conv.account_id.as_str(),
                conv.remote_conversation_id,
                conv.session_id.as_str(),
                conv.title,
                i64::from(conv.is_primary),
                i64::from(conv.initial_imported),
                i64::from(conv.asking_in_flight),
                conv.active_handoff_id,
                conv.remote_cursor,
                conv.last_used_at_ms,
                conv.last_polled_at_ms,
                i64::from(conv.archived),
                conv.created_at_ms,
                conv.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "cloud_assistant_conversation_upsert_failed",
            "failed to insert cloud assistant conversation atomically",
        ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit atomic cloud mirror session creation",
        ))?;
        Ok((session.clone(), conv.clone(), true))
    }

    pub fn get_conversation(
        conn: &Connection,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
    ) -> VibexResult<Option<CloudAssistantConversationRecord>> {
        conn.query_row_cached(
            "SELECT * FROM cloud_assistant_conversations
             WHERE account_id = ?1 AND remote_conversation_id = ?2",
            params![account_id.as_str(), remote_conversation_id],
            map_conversation_row,
        )
        .optional()
        .map_err(storage_err(
            "cloud_assistant_conversation_get_failed",
            "failed to load cloud assistant conversation",
        ))
    }

    pub fn get_conversation_by_session(
        conn: &Connection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<CloudAssistantConversationRecord>> {
        conn.query_row_cached(
            "SELECT * FROM cloud_assistant_conversations WHERE session_id = ?1",
            params![session_id.as_str()],
            map_conversation_row,
        )
        .optional()
        .map_err(storage_err(
            "cloud_assistant_conversation_get_failed",
            "failed to load cloud assistant conversation by session",
        ))
    }

    pub fn list_conversations_for_account(
        conn: &Connection,
        account_id: &CloudAssistantAccountId,
        include_archived: bool,
    ) -> VibexResult<Vec<CloudAssistantConversationRecord>> {
        let sql = if include_archived {
            "SELECT * FROM cloud_assistant_conversations
             WHERE account_id = ?1
             ORDER BY is_primary DESC, last_used_at_ms DESC"
        } else {
            "SELECT * FROM cloud_assistant_conversations
             WHERE account_id = ?1 AND archived = 0
             ORDER BY is_primary DESC, last_used_at_ms DESC"
        };
        let mut stmt = conn.prepare_cached(sql).map_err(storage_err(
            "cloud_assistant_conversation_list_failed",
            "failed to prepare cloud assistant conversation list",
        ))?;
        let rows = stmt
            .query_map(params![account_id.as_str()], map_conversation_row)
            .map_err(storage_err(
                "cloud_assistant_conversation_list_failed",
                "failed to query cloud assistant conversations",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "cloud_assistant_conversation_decode_failed",
                "failed to decode cloud assistant conversation",
            ))?);
        }
        Ok(out)
    }

    pub fn list_watch_candidates(
        conn: &Connection,
        account_id: &CloudAssistantAccountId,
        since_ms: i64,
        limit: usize,
    ) -> VibexResult<Vec<CloudAssistantConversationRecord>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT * FROM cloud_assistant_conversations
                 WHERE account_id = ?1
                   AND archived = 0
                   AND (is_primary = 1 OR initial_imported = 1 OR asking_in_flight = 1 OR active_handoff_id IS NOT NULL)
                   AND (is_primary = 1 OR asking_in_flight = 1 OR active_handoff_id IS NOT NULL OR last_used_at_ms >= ?2)
                 ORDER BY asking_in_flight DESC, last_used_at_ms DESC
                 LIMIT ?3",
            )
            .map_err(storage_err(
                "cloud_assistant_watch_list_failed",
                "failed to prepare cloud assistant watch list",
            ))?;
        let rows = stmt
            .query_map(
                params![
                    account_id.as_str(),
                    since_ms,
                    i64::try_from(limit).unwrap_or(6)
                ],
                map_conversation_row,
            )
            .map_err(storage_err(
                "cloud_assistant_watch_list_failed",
                "failed to query cloud assistant watch list",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "cloud_assistant_watch_decode_failed",
                "failed to decode cloud assistant watch row",
            ))?);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_conversation_sync_flags(
        conn: &mut Connection,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
        initial_imported: Option<bool>,
        asking_in_flight: Option<bool>,
        active_handoff_id: Option<Option<&str>>,
        last_used_at_ms: Option<i64>,
        last_polled_at_ms: Option<i64>,
    ) -> VibexResult<()> {
        let now = unix_timestamp_ms();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start cloud conversation flag update",
            ))?;
        if let Some(val) = initial_imported {
            tx.execute_cached(
                "UPDATE cloud_assistant_conversations
                 SET initial_imported = ?3, updated_at_ms = ?4
                 WHERE account_id = ?1 AND remote_conversation_id = ?2",
                params![
                    account_id.as_str(),
                    remote_conversation_id,
                    i64::from(val),
                    now
                ],
            )
            .map_err(storage_err(
                "cloud_assistant_conversation_update_failed",
                "failed to update initial_imported",
            ))?;
        }
        if let Some(val) = asking_in_flight {
            tx.execute_cached(
                "UPDATE cloud_assistant_conversations
                 SET asking_in_flight = ?3, updated_at_ms = ?4
                 WHERE account_id = ?1 AND remote_conversation_id = ?2",
                params![
                    account_id.as_str(),
                    remote_conversation_id,
                    i64::from(val),
                    now
                ],
            )
            .map_err(storage_err(
                "cloud_assistant_conversation_update_failed",
                "failed to update asking_in_flight",
            ))?;
        }
        if let Some(handoff_opt) = active_handoff_id {
            tx.execute_cached(
                "UPDATE cloud_assistant_conversations
                 SET active_handoff_id = ?3, updated_at_ms = ?4
                 WHERE account_id = ?1 AND remote_conversation_id = ?2",
                params![
                    account_id.as_str(),
                    remote_conversation_id,
                    handoff_opt,
                    now
                ],
            )
            .map_err(storage_err(
                "cloud_assistant_conversation_update_failed",
                "failed to update active_handoff_id",
            ))?;
        }
        if let Some(used_at) = last_used_at_ms {
            tx.execute_cached(
                "UPDATE cloud_assistant_conversations
                 SET last_used_at_ms = ?3, updated_at_ms = ?4
                 WHERE account_id = ?1 AND remote_conversation_id = ?2",
                params![account_id.as_str(), remote_conversation_id, used_at, now],
            )
            .map_err(storage_err(
                "cloud_assistant_conversation_update_failed",
                "failed to update last_used_at_ms",
            ))?;
        }
        if let Some(polled_at) = last_polled_at_ms {
            tx.execute_cached(
                "UPDATE cloud_assistant_conversations
                 SET last_polled_at_ms = ?3, updated_at_ms = ?4
                 WHERE account_id = ?1 AND remote_conversation_id = ?2",
                params![account_id.as_str(), remote_conversation_id, polled_at, now],
            )
            .map_err(storage_err(
                "cloud_assistant_conversation_update_failed",
                "failed to update last_polled_at_ms",
            ))?;
        }
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit cloud conversation flags",
        ))
    }

    /// Updates durable metadata (title, monotonic `last_used_at_ms`, and/or
    /// `archived` flag) for a single mirrored Cloud Assistant conversation.
    pub fn update_conversation_metadata(
        conn: &mut Connection,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
        title: Option<&str>,
        last_used_at_ms: Option<i64>,
        archived: Option<bool>,
    ) -> VibexResult<bool> {
        if title.is_none() && last_used_at_ms.is_none() && archived.is_none() {
            return Ok(false);
        }
        let now = unix_timestamp_ms();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start cloud conversation metadata update",
            ))?;
        let mut changed_total = 0usize;
        if let Some(next_title) = title {
            changed_total += tx
                .execute_cached(
                    "UPDATE cloud_assistant_conversations
                     SET title = ?3, updated_at_ms = ?4
                     WHERE account_id = ?1
                       AND remote_conversation_id = ?2
                       AND title <> ?3",
                    params![account_id.as_str(), remote_conversation_id, next_title, now],
                )
                .map_err(storage_err(
                    "cloud_assistant_conversation_update_failed",
                    "failed to update cloud conversation title",
                ))?;
        }
        if let Some(next_used) = last_used_at_ms {
            changed_total += tx
                .execute_cached(
                    "UPDATE cloud_assistant_conversations
                     SET last_used_at_ms = MAX(last_used_at_ms, ?3), updated_at_ms = ?4
                     WHERE account_id = ?1
                       AND remote_conversation_id = ?2
                       AND last_used_at_ms < ?3",
                    params![account_id.as_str(), remote_conversation_id, next_used, now],
                )
                .map_err(storage_err(
                    "cloud_assistant_conversation_update_failed",
                    "failed to update cloud conversation last_used_at_ms",
                ))?;
        }
        if let Some(next_archived) = archived {
            let flag = i64::from(next_archived);
            changed_total += tx
                .execute_cached(
                    "UPDATE cloud_assistant_conversations
                     SET archived = ?3, updated_at_ms = ?4
                     WHERE account_id = ?1
                       AND remote_conversation_id = ?2
                       AND archived <> ?3",
                    params![account_id.as_str(), remote_conversation_id, flag, now],
                )
                .map_err(storage_err(
                    "cloud_assistant_conversation_update_failed",
                    "failed to update cloud conversation archived flag",
                ))?;
        }
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit cloud conversation metadata update",
        ))?;
        Ok(changed_total > 0)
    }

    /// Synchronizes `cloud_assistant_conversations.archived` for `session_id`
    /// when a mirrored Cloud Assistant topic is archived or restored locally.
    pub fn set_conversation_archived_by_session(
        conn: &mut Connection,
        session_id: &VibexSessionId,
        archived: bool,
    ) -> VibexResult<bool> {
        let now = unix_timestamp_ms();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start cloud conversation archive update",
            ))?;
        let changed = tx
            .execute_cached(
                "UPDATE cloud_assistant_conversations
                 SET archived = ?2, updated_at_ms = ?3
                 WHERE session_id = ?1",
                params![session_id.as_str(), i64::from(archived), now],
            )
            .map_err(storage_err(
                "cloud_assistant_conversation_update_failed",
                "failed to update cloud conversation archived flag by session",
            ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit cloud conversation archive update",
        ))?;
        Ok(changed > 0)
    }

    /// Clears local mirror state for one conversation without deleting remote history.
    pub fn delete_conversation_mirror_by_session(
        conn: &mut Connection,
        session_id: &VibexSessionId,
    ) -> VibexResult<bool> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start cloud conversation mirror delete",
            ))?;
        let conv = tx
            .query_row_cached(
                "SELECT account_id, remote_conversation_id
                 FROM cloud_assistant_conversations WHERE session_id = ?1",
                params![session_id.as_str()],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(storage_err(
                "cloud_assistant_conversation_get_failed",
                "failed to query cloud conversation for local delete",
            ))?;
        let Some((account_id, remote_conv_id)) = conv else {
            return Ok(false);
        };
        tx.execute_cached(
            "DELETE FROM cloud_assistant_seen_messages
             WHERE account_id = ?1 AND remote_conversation_id = ?2",
            params![account_id, remote_conv_id],
        )
        .map_err(storage_err(
            "cloud_assistant_seen_delete_failed",
            "failed to clear seen messages for conversation mirror",
        ))?;
        tx.execute_cached(
            "DELETE FROM cloud_assistant_pending_echoes
             WHERE account_id = ?1 AND remote_conversation_id = ?2",
            params![account_id, remote_conv_id],
        )
        .map_err(storage_err(
            "cloud_assistant_echo_delete_failed",
            "failed to clear pending echoes for conversation mirror",
        ))?;
        tx.execute_cached(
            "DELETE FROM cloud_assistant_conversations WHERE session_id = ?1",
            params![session_id.as_str()],
        )
        .map_err(storage_err(
            "cloud_assistant_conversation_delete_failed",
            "failed to delete conversation mirror",
        ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit conversation mirror delete",
        ))?;
        Ok(true)
    }

    // --- Seen Messages ---

    pub fn get_seen_message(
        conn: &Connection,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
        remote_message_id: &str,
    ) -> VibexResult<Option<CloudAssistantSeenMessageRecord>> {
        conn.query_row_cached(
            "SELECT * FROM cloud_assistant_seen_messages
             WHERE account_id = ?1
               AND remote_conversation_id = ?2
               AND remote_message_id = ?3",
            params![
                account_id.as_str(),
                remote_conversation_id,
                remote_message_id
            ],
            map_seen_row,
        )
        .optional()
        .map_err(storage_err(
            "cloud_assistant_seen_get_failed",
            "failed to read seen cloud message",
        ))
    }

    pub fn count_seen_messages(
        conn: &Connection,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
    ) -> VibexResult<usize> {
        let count: i64 = conn
            .query_row_cached(
                "SELECT COUNT(*) FROM cloud_assistant_seen_messages
                 WHERE account_id = ?1 AND remote_conversation_id = ?2",
                params![account_id.as_str(), remote_conversation_id],
                |row| row.get(0),
            )
            .map_err(storage_err(
                "cloud_assistant_seen_count_failed",
                "failed to count seen cloud messages",
            ))?;
        Ok(usize::try_from(count.max(0)).unwrap_or(0))
    }

    pub fn upsert_seen_message(
        conn: &mut Connection,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
        remote_message_id: &str,
        timeline_item_id: &TimelineItemId,
        content_hash: &str,
        is_streaming: bool,
    ) -> VibexResult<()> {
        Self::upsert_seen_message_with_limit(
            conn,
            account_id,
            remote_conversation_id,
            remote_message_id,
            timeline_item_id,
            content_hash,
            is_streaming,
            CLOUD_ASSISTANT_SEEN_RETENTION_LIMIT,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_seen_message_with_limit(
        conn: &mut Connection,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
        remote_message_id: &str,
        timeline_item_id: &TimelineItemId,
        content_hash: &str,
        is_streaming: bool,
        retention_limit: usize,
    ) -> VibexResult<()> {
        let now = unix_timestamp_ms();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start seen cloud message transaction",
            ))?;
        let next_seq: i64 = tx
            .query_row_cached(
                "SELECT COALESCE(MAX(seen_seq), 0) + 1
                 FROM cloud_assistant_seen_messages
                 WHERE account_id = ?1 AND remote_conversation_id = ?2",
                params![account_id.as_str(), remote_conversation_id],
                |row| row.get(0),
            )
            .map_err(storage_err(
                "cloud_assistant_seen_seq_failed",
                "failed to compute seen_seq",
            ))?;
        tx.execute_cached(
            "INSERT INTO cloud_assistant_seen_messages (
                account_id, remote_conversation_id, remote_message_id,
                timeline_item_id, content_hash, is_streaming, seen_seq, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(account_id, remote_conversation_id, remote_message_id) DO UPDATE SET
                timeline_item_id = excluded.timeline_item_id,
                content_hash = excluded.content_hash,
                is_streaming = excluded.is_streaming,
                seen_seq = excluded.seen_seq,
                updated_at_ms = excluded.updated_at_ms",
            params![
                account_id.as_str(),
                remote_conversation_id,
                remote_message_id,
                timeline_item_id.as_str(),
                content_hash,
                i64::from(is_streaming),
                next_seq,
                now,
            ],
        )
        .map_err(storage_err(
            "cloud_assistant_seen_upsert_failed",
            "failed to upsert seen cloud message",
        ))?;

        let keep = i64::try_from(retention_limit.max(1)).unwrap_or(1_000);
        tx.execute_cached(
            "DELETE FROM cloud_assistant_seen_messages
             WHERE account_id = ?1
               AND remote_conversation_id = ?2
               AND remote_message_id NOT IN (
                   SELECT remote_message_id FROM cloud_assistant_seen_messages
                   WHERE account_id = ?1 AND remote_conversation_id = ?2
                   ORDER BY seen_seq DESC
                   LIMIT ?3
               )",
            params![account_id.as_str(), remote_conversation_id, keep],
        )
        .map_err(storage_err(
            "cloud_assistant_seen_prune_failed",
            "failed to prune seen cloud messages",
        ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit seen cloud message upsert",
        ))
    }

    // --- Pending Echoes ---

    pub fn insert_pending_echo(
        conn: &mut Connection,
        echo: &CloudAssistantPendingEchoRecord,
    ) -> VibexResult<()> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start pending echo insert",
            ))?;
        tx.execute_cached(
            "INSERT INTO cloud_assistant_pending_echoes (
                echo_id, account_id, remote_conversation_id, timeline_item_id,
                client_ref, normalized_text_sha256, created_at_ms, expires_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                echo.echo_id,
                echo.account_id.as_str(),
                echo.remote_conversation_id,
                echo.timeline_item_id.as_str(),
                echo.client_ref,
                echo.normalized_text_sha256,
                echo.created_at_ms,
                echo.expires_at_ms,
            ],
        )
        .map_err(storage_err(
            "cloud_assistant_echo_insert_failed",
            "failed to insert pending echo",
        ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit pending echo insert",
        ))
    }

    pub fn match_and_consume_pending_echo(
        conn: &mut Connection,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
        client_ref: Option<&str>,
        normalized_text_sha256: &str,
        now_ms: i64,
    ) -> VibexResult<Option<CloudAssistantPendingEchoRecord>> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start pending echo match transaction",
            ))?;
        tx.execute_cached(
            "DELETE FROM cloud_assistant_pending_echoes WHERE expires_at_ms <= ?1",
            params![now_ms],
        )
        .map_err(storage_err(
            "cloud_assistant_echo_prune_failed",
            "failed to prune expired pending echoes",
        ))?;

        let matched = if let Some(cref) = client_ref.filter(|v| !v.is_empty()) {
            tx.query_row_cached(
                "SELECT * FROM cloud_assistant_pending_echoes
                 WHERE account_id = ?1
                   AND remote_conversation_id = ?2
                   AND client_ref = ?3
                 ORDER BY created_at_ms ASC
                 LIMIT 1",
                params![account_id.as_str(), remote_conversation_id, cref],
                map_echo_row,
            )
            .optional()
            .map_err(storage_err(
                "cloud_assistant_echo_query_failed",
                "failed to query pending echo by client_ref",
            ))?
        } else {
            None
        };

        let matched = match matched {
            Some(found) => Some(found),
            None => tx
                .query_row_cached(
                    "SELECT * FROM cloud_assistant_pending_echoes
                     WHERE account_id = ?1
                       AND remote_conversation_id = ?2
                       AND normalized_text_sha256 = ?3
                     ORDER BY created_at_ms ASC
                     LIMIT 1",
                    params![
                        account_id.as_str(),
                        remote_conversation_id,
                        normalized_text_sha256
                    ],
                    map_echo_row,
                )
                .optional()
                .map_err(storage_err(
                    "cloud_assistant_echo_query_failed",
                    "failed to query pending echo by text hash",
                ))?,
        };

        if let Some(ref echo) = matched {
            tx.execute_cached(
                "DELETE FROM cloud_assistant_pending_echoes WHERE echo_id = ?1",
                params![echo.echo_id],
            )
            .map_err(storage_err(
                "cloud_assistant_echo_delete_failed",
                "failed to consume matched pending echo",
            ))?;
        }
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit pending echo consumption",
        ))?;
        Ok(matched)
    }

    pub fn delete_pending_echo(conn: &mut Connection, echo_id: &str) -> VibexResult<()> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start pending echo delete",
            ))?;
        tx.execute_cached(
            "DELETE FROM cloud_assistant_pending_echoes WHERE echo_id = ?1",
            params![echo_id],
        )
        .map_err(storage_err(
            "cloud_assistant_echo_delete_failed",
            "failed to delete pending echo",
        ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit pending echo delete",
        ))
    }

    // --- Approval Tickets ---

    pub fn upsert_approval_ticket(
        conn: &mut Connection,
        ticket: &CloudAssistantApprovalTicket,
    ) -> VibexResult<CloudAssistantApprovalTicket> {
        let options_json = serde_json::to_string(&ticket.options).map_err(|err| {
            VibexError::storage(
                "cloud_assistant_approval_encode_failed",
                format!("failed to encode approval options: {err}"),
            )
        })?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start cloud approval upsert",
            ))?;
        tx.execute_cached(
            "INSERT INTO cloud_assistant_approval_tickets (
                ticket_id, account_id, remote_conversation_id, remote_ask_id,
                remote_ask_kind, bot_item_id, handoff_id, title, detail,
                options_json, external_url, once_only, status,
                created_at_ms, updated_at_ms
            ) VALUES (
                ?1, ?2, ?3, ?4,
                ?5, ?6, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13,
                ?14, ?15
            )
            ON CONFLICT(account_id, remote_conversation_id, remote_ask_id) DO UPDATE SET
                remote_ask_kind = excluded.remote_ask_kind,
                title = excluded.title,
                detail = excluded.detail,
                options_json = excluded.options_json,
                external_url = excluded.external_url,
                once_only = MAX(cloud_assistant_approval_tickets.once_only, excluded.once_only),
                updated_at_ms = excluded.updated_at_ms",
            params![
                ticket.ticket_id,
                ticket.account_id.as_str(),
                ticket.remote_conversation_id,
                ticket.remote_ask_id,
                ticket.remote_ask_kind,
                ticket.bot_item_id.as_ref().map(BotItemId::as_str),
                ticket.handoff_id,
                ticket.title,
                ticket.detail,
                options_json,
                ticket.external_url,
                i64::from(ticket.once_only),
                ticket.status.as_db_str(),
                ticket.created_at_ms,
                ticket.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "cloud_assistant_approval_upsert_failed",
            "failed to upsert cloud approval ticket",
        ))?;
        let stored = tx
            .query_row_cached(
                "SELECT * FROM cloud_assistant_approval_tickets
                 WHERE account_id = ?1 AND remote_conversation_id = ?2 AND remote_ask_id = ?3",
                params![
                    ticket.account_id.as_str(),
                    ticket.remote_conversation_id,
                    ticket.remote_ask_id
                ],
                map_approval_row,
            )
            .map_err(storage_err(
                "cloud_assistant_approval_get_failed",
                "failed to read upserted cloud approval ticket",
            ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit cloud approval upsert",
        ))?;
        Ok(stored)
    }

    pub fn get_approval_ticket(
        conn: &Connection,
        ticket_id: &str,
    ) -> VibexResult<Option<CloudAssistantApprovalTicket>> {
        conn.query_row_cached(
            "SELECT * FROM cloud_assistant_approval_tickets WHERE ticket_id = ?1",
            params![ticket_id],
            map_approval_row,
        )
        .optional()
        .map_err(storage_err(
            "cloud_assistant_approval_get_failed",
            "failed to load cloud approval ticket",
        ))
    }

    pub fn list_pending_approval_tickets(
        conn: &Connection,
        account_id: Option<&CloudAssistantAccountId>,
    ) -> VibexResult<Vec<CloudAssistantApprovalTicket>> {
        let mut out = Vec::new();
        if let Some(acc) = account_id {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT * FROM cloud_assistant_approval_tickets
                     WHERE status = 'pending' AND account_id = ?1
                     ORDER BY created_at_ms ASC",
                )
                .map_err(storage_err(
                    "cloud_assistant_approval_list_failed",
                    "failed to prepare pending approval list",
                ))?;
            let rows = stmt
                .query_map(params![acc.as_str()], map_approval_row)
                .map_err(storage_err(
                    "cloud_assistant_approval_list_failed",
                    "failed to query pending approvals",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "cloud_assistant_approval_decode_failed",
                    "failed to decode approval ticket",
                ))?);
            }
        } else {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT * FROM cloud_assistant_approval_tickets
                     WHERE status = 'pending'
                     ORDER BY created_at_ms ASC",
                )
                .map_err(storage_err(
                    "cloud_assistant_approval_list_failed",
                    "failed to prepare pending approval list",
                ))?;
            let rows = stmt.query_map([], map_approval_row).map_err(storage_err(
                "cloud_assistant_approval_list_failed",
                "failed to query pending approvals",
            ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "cloud_assistant_approval_decode_failed",
                    "failed to decode approval ticket",
                ))?);
            }
        }
        Ok(out)
    }

    pub fn list_pending_approval_tickets_for_conversation(
        conn: &Connection,
        account_id: &CloudAssistantAccountId,
        remote_conversation_id: &str,
    ) -> VibexResult<Vec<CloudAssistantApprovalTicket>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT * FROM cloud_assistant_approval_tickets
                 WHERE status = 'pending'
                   AND account_id = ?1
                   AND remote_conversation_id = ?2
                 ORDER BY created_at_ms ASC",
            )
            .map_err(storage_err(
                "cloud_assistant_approval_list_failed",
                "failed to prepare conversation approval list",
            ))?;
        let rows = stmt
            .query_map(
                params![account_id.as_str(), remote_conversation_id],
                map_approval_row,
            )
            .map_err(storage_err(
                "cloud_assistant_approval_list_failed",
                "failed to query conversation approvals",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "cloud_assistant_approval_decode_failed",
                "failed to decode conversation approval ticket",
            ))?);
        }
        Ok(out)
    }

    /// Atomically transitions a `pending` approval ticket to a terminal status.
    /// Returns `Ok(None)` if the ticket was already claimed/resolved.
    pub fn resolve_approval_ticket_cas(
        conn: &mut Connection,
        ticket_id: &str,
        next_status: CloudAssistantApprovalTicketStatus,
    ) -> VibexResult<Option<CloudAssistantApprovalTicket>> {
        let now = unix_timestamp_ms();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start approval CAS resolution",
            ))?;
        let changed = tx
            .execute_cached(
                "UPDATE cloud_assistant_approval_tickets
                 SET status = ?2, updated_at_ms = ?3
                 WHERE ticket_id = ?1 AND status = 'pending'",
                params![ticket_id, next_status.as_db_str(), now],
            )
            .map_err(storage_err(
                "cloud_assistant_approval_resolve_failed",
                "failed to update cloud approval ticket status",
            ))?;
        if changed == 0 {
            return Ok(None);
        }
        let updated = tx
            .query_row_cached(
                "SELECT * FROM cloud_assistant_approval_tickets WHERE ticket_id = ?1",
                params![ticket_id],
                map_approval_row,
            )
            .optional()
            .map_err(storage_err(
                "cloud_assistant_approval_get_failed",
                "failed to load resolved approval ticket",
            ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit approval CAS resolution",
        ))?;
        Ok(updated)
    }

    // --- Handoffs ---

    pub fn insert_handoff(
        conn: &mut Connection,
        record: &CloudAssistantHandoffRecord,
    ) -> VibexResult<()> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start handoff insert transaction",
            ))?;
        tx.execute_cached(
            "INSERT INTO cloud_assistant_handoffs (
                handoff_id, idempotency_key, source_bot_id, source_session_id,
                source_room_id, source_origin, target_account_id, target_bot_id,
                remote_conversation_id, title, outbound_prompt, outbound_summary,
                redaction_warning, phase, result_summary, failure_code,
                failure_message, bot_wait_id, expires_at_ms, redeemed_at_ms,
                created_at_ms, updated_at_ms
            ) VALUES (
                ?1, ?2, ?3, ?4,
                ?5, ?6, ?7, ?8,
                ?9, ?10, ?11, ?12,
                ?13, ?14, ?15, ?16,
                ?17, ?18, ?19, ?20,
                ?21, ?22
            )",
            params![
                record.handoff_id,
                record.idempotency_key,
                record.source_bot_id.as_ref().map(BotId::as_str),
                record.source_session_id.as_str(),
                record.source_room_id,
                record.source_origin.as_db_str(),
                record.target_account_id.as_str(),
                record.target_bot_id.as_str(),
                record.remote_conversation_id,
                record.title,
                record.outbound_prompt,
                record.outbound_summary,
                i64::from(record.redaction_warning),
                record.phase.as_db_str(),
                record.result_summary,
                record.failure_code,
                record.failure_message,
                record.bot_wait_id.as_ref().map(BotWaitId::as_str),
                record.expires_at_ms,
                record.redeemed_at_ms,
                record.created_at_ms,
                record.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "cloud_assistant_handoff_insert_failed",
            "failed to insert cloud assistant handoff",
        ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit cloud assistant handoff insert",
        ))
    }

    pub fn get_handoff(
        conn: &Connection,
        handoff_id: &str,
    ) -> VibexResult<Option<CloudAssistantHandoffRecord>> {
        conn.query_row_cached(
            "SELECT * FROM cloud_assistant_handoffs WHERE handoff_id = ?1",
            params![handoff_id],
            map_handoff_row,
        )
        .optional()
        .map_err(storage_err(
            "cloud_assistant_handoff_get_failed",
            "failed to load cloud assistant handoff",
        ))
    }

    pub fn get_handoff_by_idempotency_key(
        conn: &Connection,
        idempotency_key: &str,
    ) -> VibexResult<Option<CloudAssistantHandoffRecord>> {
        conn.query_row_cached(
            "SELECT * FROM cloud_assistant_handoffs WHERE idempotency_key = ?1",
            params![idempotency_key],
            map_handoff_row,
        )
        .optional()
        .map_err(storage_err(
            "cloud_assistant_handoff_get_failed",
            "failed to load cloud assistant handoff by idempotency key",
        ))
    }

    /// Finds the most recently used active non-primary remote conversation
    /// dedicated to `(target_account_id, source_room_id)` so multi-conversation
    /// Cloud Assistants maintain room continuity without touching `primary` DM.
    pub fn find_latest_room_conversation_id(
        conn: &Connection,
        target_account_id: &CloudAssistantAccountId,
        source_room_id: &str,
    ) -> VibexResult<Option<String>> {
        conn.query_row_cached(
            "SELECT h.remote_conversation_id
             FROM cloud_assistant_handoffs h
             INNER JOIN cloud_assistant_conversations c
               ON c.account_id = h.target_account_id
              AND c.remote_conversation_id = h.remote_conversation_id
             WHERE h.target_account_id = ?1
               AND h.source_room_id = ?2
               AND h.remote_conversation_id IS NOT NULL
               AND h.remote_conversation_id != ?3
               AND c.archived = 0
             ORDER BY h.updated_at_ms DESC
             LIMIT 1",
            params![
                target_account_id.as_str(),
                source_room_id,
                vibex_core::CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            ],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(storage_err(
            "cloud_assistant_room_conv_lookup_failed",
            "failed to look up dedicated room conversation for cloud assistant",
        ))
    }

    pub fn list_expired_active_handoffs(
        conn: &Connection,
        now_ms: i64,
    ) -> VibexResult<Vec<CloudAssistantHandoffRecord>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT * FROM cloud_assistant_handoffs
                 WHERE redeemed_at_ms IS NULL
                   AND phase IN ('awaiting_consent', 'dispatching', 'running', 'awaiting_approval')
                   AND expires_at_ms <= ?1
                 ORDER BY expires_at_ms ASC",
            )
            .map_err(storage_err(
                "cloud_assistant_handoff_list_failed",
                "failed to prepare expired handoff query",
            ))?;
        let rows = stmt
            .query_map(params![now_ms], map_handoff_row)
            .map_err(storage_err(
                "cloud_assistant_handoff_list_failed",
                "failed to query expired handoffs",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "cloud_assistant_handoff_decode_failed",
                "failed to decode expired handoff row",
            ))?);
        }
        Ok(out)
    }

    pub fn update_timeline_item_payload(
        conn: &mut Connection,
        session_id: &VibexSessionId,
        timeline_item_id: &TimelineItemId,
        payload: &vibex_core::TimelinePayload,
    ) -> VibexResult<Option<vibex_core::TimelineItem>> {
        let now = unix_timestamp_ms();
        let payload_json = crate::json_to_db(payload)?;
        let kind_db = crate::enum_to_db(&payload.kind())?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start timeline payload update transaction",
            ))?;
        let changed = tx
            .execute_cached(
                "UPDATE agent_timeline_items
                 SET kind = ?3,
                     payload_json = ?4,
                     timestamp_ms = ?5
                 WHERE session_id = ?1 AND timeline_item_id = ?2",
                params![
                    session_id.as_str(),
                    timeline_item_id.as_str(),
                    kind_db,
                    payload_json,
                    now,
                ],
            )
            .map_err(storage_err(
                "cloud_assistant_timeline_update_failed",
                "failed to update mirrored timeline item payload",
            ))?;
        if changed == 0 {
            return Ok(None);
        }
        let updated = tx
            .query_row_cached(
                "SELECT session_id, sequence, timeline_item_id, kind, source, timestamp_ms,
                        correlation_id, provider_correlation_id, payload_json, redaction_state,
                        execution_attribution_json
                 FROM agent_timeline_items
                 WHERE session_id = ?1 AND timeline_item_id = ?2",
                params![session_id.as_str(), timeline_item_id.as_str()],
                crate::map_timeline_item,
            )
            .optional()
            .map_err(storage_err(
                "cloud_assistant_timeline_get_failed",
                "failed to reload updated mirrored timeline item",
            ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit mirrored timeline item update",
        ))?;
        Ok(updated)
    }

    pub fn count_active_handoffs_for_account(
        conn: &Connection,
        account_id: &CloudAssistantAccountId,
    ) -> VibexResult<u32> {
        let count: i64 = conn
            .query_row_cached(
                "SELECT COUNT(*) FROM cloud_assistant_handoffs
                 WHERE target_account_id = ?1
                   AND redeemed_at_ms IS NULL
                   AND phase IN ('awaiting_consent', 'dispatching', 'running', 'awaiting_approval')",
                params![account_id.as_str()],
                |row| row.get(0),
            )
            .map_err(storage_err(
                "cloud_assistant_handoff_count_failed",
                "failed to count active handoffs",
            ))?;
        Ok(u32::try_from(count.max(0)).unwrap_or(0))
    }

    pub fn count_pending_approvals_for_account(
        conn: &Connection,
        account_id: &CloudAssistantAccountId,
    ) -> VibexResult<u32> {
        let count: i64 = conn
            .query_row_cached(
                "SELECT COUNT(*) FROM cloud_assistant_approval_tickets
                 WHERE account_id = ?1 AND status = 'pending'",
                params![account_id.as_str()],
                |row| row.get(0),
            )
            .map_err(storage_err(
                "cloud_assistant_approval_count_failed",
                "failed to count pending approvals",
            ))?;
        Ok(u32::try_from(count.max(0)).unwrap_or(0))
    }

    /// Counts scheduled-routine handoffs dispatched from `source_bot_id` to
    /// `target_account_id` since `since_ms` (excluding declined/canceled before
    /// dispatch), used to enforce the daily routine delegation quota.
    pub fn count_routine_handoffs_since(
        conn: &Connection,
        source_bot_id: &BotId,
        target_account_id: &CloudAssistantAccountId,
        since_ms: i64,
    ) -> VibexResult<u32> {
        let count: i64 = conn
            .query_row_cached(
                "SELECT COUNT(*) FROM cloud_assistant_handoffs
                 WHERE source_bot_id = ?1
                   AND target_account_id = ?2
                   AND source_origin = 'routine_run'
                   AND created_at_ms >= ?3
                   AND phase != 'declined'",
                params![source_bot_id.as_str(), target_account_id.as_str(), since_ms],
                |row| row.get(0),
            )
            .map_err(storage_err(
                "cloud_assistant_routine_count_failed",
                "failed to count daily routine cloud handoffs",
            ))?;
        Ok(u32::try_from(count.max(0)).unwrap_or(0))
    }

    pub fn list_handoffs_for_session(
        conn: &Connection,
        source_session_id: &VibexSessionId,
    ) -> VibexResult<Vec<CloudAssistantHandoffRecord>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT * FROM cloud_assistant_handoffs
                 WHERE source_session_id = ?1
                 ORDER BY created_at_ms ASC",
            )
            .map_err(storage_err(
                "cloud_assistant_session_handoffs_failed",
                "failed to prepare session cloud handoffs query",
            ))?;
        let rows = stmt
            .query_map(params![source_session_id.as_str()], map_handoff_row)
            .map_err(storage_err(
                "cloud_assistant_session_handoffs_failed",
                "failed to query session cloud handoffs",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "cloud_assistant_handoff_decode_failed",
                "failed to decode cloud handoff row",
            ))?);
        }
        Ok(out)
    }

    pub fn list_handoffs(
        conn: &Connection,
        bot_id: Option<&BotId>,
        active_only: bool,
    ) -> VibexResult<Vec<CloudAssistantHandoffRecord>> {
        let mut out = Vec::new();
        let active_filter = if active_only {
            "phase IN ('awaiting_consent', 'dispatching', 'running', 'awaiting_approval')"
        } else {
            "1 = 1"
        };
        if let Some(bid) = bot_id {
            let sql = format!(
                "SELECT * FROM cloud_assistant_handoffs
                 WHERE {active_filter} AND (source_bot_id = ?1 OR target_bot_id = ?1)
                 ORDER BY updated_at_ms DESC"
            );
            let mut stmt = conn.prepare(&sql).map_err(storage_err(
                "cloud_assistant_handoff_list_failed",
                "failed to prepare handoff list",
            ))?;
            let rows = stmt
                .query_map(params![bid.as_str()], map_handoff_row)
                .map_err(storage_err(
                    "cloud_assistant_handoff_list_failed",
                    "failed to query handoffs",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "cloud_assistant_handoff_decode_failed",
                    "failed to decode handoff row",
                ))?);
            }
        } else {
            let sql = format!(
                "SELECT * FROM cloud_assistant_handoffs
                 WHERE {active_filter}
                 ORDER BY updated_at_ms DESC"
            );
            let mut stmt = conn.prepare(&sql).map_err(storage_err(
                "cloud_assistant_handoff_list_failed",
                "failed to prepare handoff list",
            ))?;
            let rows = stmt.query_map([], map_handoff_row).map_err(storage_err(
                "cloud_assistant_handoff_list_failed",
                "failed to query handoffs",
            ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "cloud_assistant_handoff_decode_failed",
                    "failed to decode handoff row",
                ))?);
            }
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_handoff_progress(
        conn: &mut Connection,
        handoff_id: &str,
        phase: CloudAssistantHandoffPhase,
        remote_conversation_id: Option<&str>,
        outbound_prompt: Option<&str>,
        bot_wait_id: Option<&BotWaitId>,
        failure_code: Option<&str>,
        failure_message: Option<&str>,
    ) -> VibexResult<Option<CloudAssistantHandoffRecord>> {
        let now = unix_timestamp_ms();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start handoff update transaction",
            ))?;
        let changed = tx
            .execute_cached(
                "UPDATE cloud_assistant_handoffs SET
                    phase = ?2,
                    remote_conversation_id = COALESCE(?3, remote_conversation_id),
                    outbound_prompt = COALESCE(?4, outbound_prompt),
                    bot_wait_id = COALESCE(?5, bot_wait_id),
                    failure_code = COALESCE(?6, failure_code),
                    failure_message = COALESCE(?7, failure_message),
                    updated_at_ms = ?8
                 WHERE handoff_id = ?1 AND redeemed_at_ms IS NULL",
                params![
                    handoff_id,
                    phase.as_db_str(),
                    remote_conversation_id,
                    outbound_prompt,
                    bot_wait_id.map(BotWaitId::as_str),
                    failure_code,
                    failure_message,
                    now,
                ],
            )
            .map_err(storage_err(
                "cloud_assistant_handoff_update_failed",
                "failed to update handoff phase",
            ))?;
        if changed == 0 {
            return Ok(None);
        }
        let updated = tx
            .query_row_cached(
                "SELECT * FROM cloud_assistant_handoffs WHERE handoff_id = ?1",
                params![handoff_id],
                map_handoff_row,
            )
            .optional()
            .map_err(storage_err(
                "cloud_assistant_handoff_get_failed",
                "failed to reload handoff after update",
            ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit handoff update",
        ))?;
        Ok(updated)
    }

    /// Atomically redeems an unredeemed handoff ticket into a terminal phase.
    /// Guarantees terminal wake fires at most once across races/restarts.
    pub fn redeem_handoff_cas(
        conn: &mut Connection,
        handoff_id: &str,
        terminal_phase: CloudAssistantHandoffPhase,
        result_summary: Option<&str>,
        failure_code: Option<&str>,
        failure_message: Option<&str>,
    ) -> VibexResult<Option<CloudAssistantHandoffRecord>> {
        if !terminal_phase.is_terminal() {
            return Err(VibexError::validation(
                "cloud_assistant_handoff_phase_not_terminal",
                "redeem_handoff_cas requires a terminal phase",
            ));
        }
        let now = unix_timestamp_ms();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start handoff CAS redemption",
            ))?;
        let changed = tx
            .execute_cached(
                "UPDATE cloud_assistant_handoffs SET
                    phase = ?2,
                    result_summary = COALESCE(?3, result_summary),
                    failure_code = COALESCE(?4, failure_code),
                    failure_message = COALESCE(?5, failure_message),
                    redeemed_at_ms = ?6,
                    updated_at_ms = ?6
                 WHERE handoff_id = ?1 AND redeemed_at_ms IS NULL",
                params![
                    handoff_id,
                    terminal_phase.as_db_str(),
                    result_summary,
                    failure_code,
                    failure_message,
                    now,
                ],
            )
            .map_err(storage_err(
                "cloud_assistant_handoff_redeem_failed",
                "failed to redeem cloud assistant handoff",
            ))?;
        if changed == 0 {
            return Ok(None);
        }
        let updated = tx
            .query_row_cached(
                "SELECT * FROM cloud_assistant_handoffs WHERE handoff_id = ?1",
                params![handoff_id],
                map_handoff_row,
            )
            .optional()
            .map_err(storage_err(
                "cloud_assistant_handoff_get_failed",
                "failed to reload redeemed handoff",
            ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit handoff CAS redemption",
        ))?;
        Ok(updated)
    }

    // --- Handoff Grants ---

    pub fn get_handoff_grant(
        conn: &Connection,
        source_bot_id: &BotId,
        target_account_id: &CloudAssistantAccountId,
    ) -> VibexResult<Option<CloudAssistantHandoffGrant>> {
        conn.query_row_cached(
            "SELECT * FROM cloud_assistant_handoff_grants
             WHERE source_bot_id = ?1 AND target_account_id = ?2",
            params![source_bot_id.as_str(), target_account_id.as_str()],
            map_grant_row,
        )
        .optional()
        .map_err(storage_err(
            "cloud_assistant_grant_get_failed",
            "failed to load cloud assistant handoff grant",
        ))
    }

    pub fn list_handoff_grants(
        conn: &Connection,
        target_account_id: Option<&CloudAssistantAccountId>,
    ) -> VibexResult<Vec<CloudAssistantHandoffGrant>> {
        let mut out = Vec::new();
        if let Some(acc) = target_account_id {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT * FROM cloud_assistant_handoff_grants
                     WHERE target_account_id = ?1
                     ORDER BY updated_at_ms DESC",
                )
                .map_err(storage_err(
                    "cloud_assistant_grant_list_failed",
                    "failed to prepare cloud assistant grant list",
                ))?;
            let rows = stmt
                .query_map(params![acc.as_str()], map_grant_row)
                .map_err(storage_err(
                    "cloud_assistant_grant_list_failed",
                    "failed to query cloud assistant grants",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "cloud_assistant_grant_decode_failed",
                    "failed to decode cloud assistant grant",
                ))?);
            }
        } else {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT * FROM cloud_assistant_handoff_grants ORDER BY updated_at_ms DESC",
                )
                .map_err(storage_err(
                    "cloud_assistant_grant_list_failed",
                    "failed to prepare cloud assistant grant list",
                ))?;
            let rows = stmt.query_map([], map_grant_row).map_err(storage_err(
                "cloud_assistant_grant_list_failed",
                "failed to query cloud assistant grants",
            ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "cloud_assistant_grant_decode_failed",
                    "failed to decode cloud assistant grant",
                ))?);
            }
        }
        Ok(out)
    }

    pub fn upsert_handoff_grant(
        conn: &mut Connection,
        grant: &CloudAssistantHandoffGrant,
    ) -> VibexResult<CloudAssistantHandoffGrant> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start grant upsert transaction",
            ))?;
        tx.execute_cached(
            "INSERT INTO cloud_assistant_handoff_grants (
                source_bot_id, target_account_id, auto_approve_handoff,
                allow_in_routines, max_routine_runs_day, granted_at_ms, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(source_bot_id, target_account_id) DO UPDATE SET
                auto_approve_handoff = excluded.auto_approve_handoff,
                allow_in_routines = excluded.allow_in_routines,
                max_routine_runs_day = excluded.max_routine_runs_day,
                updated_at_ms = excluded.updated_at_ms",
            params![
                grant.source_bot_id.as_str(),
                grant.target_account_id.as_str(),
                i64::from(grant.auto_approve_handoff),
                i64::from(grant.allow_in_routines),
                i64::from(grant.max_routine_runs_day),
                grant.granted_at_ms,
                grant.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "cloud_assistant_grant_upsert_failed",
            "failed to upsert cloud assistant grant",
        ))?;
        let stored = tx
            .query_row_cached(
                "SELECT * FROM cloud_assistant_handoff_grants
                 WHERE source_bot_id = ?1 AND target_account_id = ?2",
                params![
                    grant.source_bot_id.as_str(),
                    grant.target_account_id.as_str()
                ],
                map_grant_row,
            )
            .map_err(storage_err(
                "cloud_assistant_grant_get_failed",
                "failed to read upserted grant",
            ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit grant upsert",
        ))?;
        Ok(stored)
    }

    pub fn delete_handoff_grant(
        conn: &mut Connection,
        source_bot_id: &BotId,
        target_account_id: &CloudAssistantAccountId,
    ) -> VibexResult<bool> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "cloud_assistant_tx_failed",
                "failed to start grant delete transaction",
            ))?;
        let removed = tx
            .execute_cached(
                "DELETE FROM cloud_assistant_handoff_grants
                 WHERE source_bot_id = ?1 AND target_account_id = ?2",
                params![source_bot_id.as_str(), target_account_id.as_str()],
            )
            .map_err(storage_err(
                "cloud_assistant_grant_delete_failed",
                "failed to delete cloud assistant grant",
            ))?;
        tx.commit().map_err(storage_err(
            "cloud_assistant_tx_commit_failed",
            "failed to commit grant delete",
        ))?;
        Ok(removed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BotRepository, CURRENT_SCHEMA_VERSION, SessionRepository, WorkspaceRepository,
        apply_migrations, current_schema_version,
    };
    use vibex_core::{
        AgentId, AgentSession, AgentSessionSafety, AgentSessionState, BotAutonomyPreset, BotAvatar,
        BotBackingKind, BotExecutionPolicy, BotLookAroundConfig, BotMemoryConfig, BotRecord,
        BotReplyStyle, WorkspaceMode,
    };

    fn seed_bot_and_session(
        conn: &mut Connection,
        backing_kind: BotBackingKind,
        account_id: Option<CloudAssistantAccountId>,
    ) -> (BotRecord, VibexSessionId) {
        let now = unix_timestamp_ms();
        let session_id = VibexSessionId::new();
        let bot_id = BotId::new();
        let root_path = std::path::PathBuf::from(format!("/tmp/cloud-test-{}", bot_id.as_str()));
        let (project, workspace) =
            WorkspaceRepository::ensure(conn, &root_path, WorkspaceMode::CurrentCheckout).unwrap();
        SessionRepository::insert(
            conn,
            &AgentSession {
                id: session_id.clone(),
                title: "Cloud Mirror".to_string(),
                project_id: project.id,
                workspace_id: workspace.id.clone(),
                workspace_root: workspace.root_path,
                workspace_mode: workspace.mode,
                agent_id: AgentId::parse("claude").unwrap(),
                state: AgentSessionState::Idle,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms: now,
                updated_at_ms: now,
                last_message_at_ms: now,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: Default::default(),
                transport: Default::default(),
                terminal: None,
            },
        )
        .unwrap();
        let bot = BotRecord {
            id: bot_id.clone(),
            slug: format!("bot-{}", bot_id.as_str()),
            name: "Manus".to_string(),
            description: "Cloud assistant".to_string(),
            backing_kind,
            cloud_assistant_account_id: account_id,
            template_id: None,
            avatar: BotAvatar::default(),
            reply_style: BotReplyStyle::Concise,
            soul: String::new(),
            soul_sha256: String::new(),
            paused: false,
            first_look_completed: true,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::default(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: Default::default(),
            execution_policy: BotExecutionPolicy::default(),
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            home_workspace_id: workspace.id,
            home_session_id: Some(session_id.clone()),
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            peer_link_preset: vibex_core::BotPeerLinkPreset::Off,
            created_at_ms: now,
            updated_at_ms: now,
            archived_at_ms: None,
        };
        BotRepository::insert(conn, &bot).unwrap();
        (bot, session_id)
    }

    #[test]
    fn migration_v115_is_idempotent_and_persists_cloud_assistant_lifecycle() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        let first = apply_migrations(&mut conn).unwrap();
        assert!(first.iter().any(|m| m == "115:cloud_assistants_phase1"));
        assert_eq!(
            current_schema_version(&conn).unwrap(),
            CURRENT_SCHEMA_VERSION
        );
        let second = apply_migrations(&mut conn).unwrap();
        assert!(second.is_empty());

        let account_id = CloudAssistantAccountId::new();
        let (cloud_bot, cloud_session_id) = seed_bot_and_session(
            &mut conn,
            BotBackingKind::CloudAssistant,
            Some(account_id.clone()),
        );
        let reloaded = BotRepository::get(&conn, &cloud_bot.id).unwrap().unwrap();
        assert_eq!(reloaded.backing_kind, BotBackingKind::CloudAssistant);
        assert_eq!(
            reloaded.cloud_assistant_account_id.as_ref(),
            Some(&account_id)
        );

        let now = unix_timestamp_ms();
        let account = CloudAssistantAccountRecord {
            account_id: account_id.clone(),
            connector_id: CloudAssistantConnectorId::builtin_manus(),
            plugin_id: None,
            plugin_version: None,
            bot_id: cloud_bot.id.clone(),
            remote_account_id: "usr_manus_42".to_string(),
            display_name: Some("Manus".to_string()),
            account_email: Some("dev@example.com".to_string()),
            accent_color: Some("teal".to_string()),
            secret_ref: Some("ca_secret_1".to_string()),
            connection_state: CloudAssistantConnectionState::Ready,
            state_detail: None,
            receive_proactive: true,
            last_synced_at_ms: Some(now),
            connector_meta_json: "{}".to_string(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        CloudAssistantRepository::insert_account(&mut conn, &account).unwrap();
        assert_eq!(
            CloudAssistantRepository::find_account_by_remote(
                &conn,
                &CloudAssistantConnectorId::builtin_manus(),
                "usr_manus_42"
            )
            .unwrap()
            .unwrap()
            .account_id,
            account_id
        );

        // Seen message bounded retention (limit = 3 -> oldest pruned).
        for idx in 1..=5 {
            let tid = TimelineItemId::new();
            CloudAssistantRepository::upsert_seen_message_with_limit(
                &mut conn,
                &account_id,
                "main",
                &format!("msg_{idx}"),
                &tid,
                &format!("hash_{idx}"),
                false,
                3,
            )
            .unwrap();
        }
        assert_eq!(
            CloudAssistantRepository::count_seen_messages(&conn, &account_id, "main").unwrap(),
            3
        );
        assert!(
            CloudAssistantRepository::get_seen_message(&conn, &account_id, "main", "msg_1")
                .unwrap()
                .is_none()
        );
        assert!(
            CloudAssistantRepository::get_seen_message(&conn, &account_id, "main", "msg_5")
                .unwrap()
                .is_some()
        );

        // Pending echo match & single-consume.
        let echo_tid = TimelineItemId::new();
        CloudAssistantRepository::insert_pending_echo(
            &mut conn,
            &CloudAssistantPendingEchoRecord {
                echo_id: "echo_1".to_string(),
                account_id: account_id.clone(),
                remote_conversation_id: "main".to_string(),
                timeline_item_id: echo_tid.clone(),
                client_ref: Some("req_1".to_string()),
                normalized_text_sha256: "abc".to_string(),
                created_at_ms: now,
                expires_at_ms: now + 60_000,
            },
        )
        .unwrap();
        let consumed = CloudAssistantRepository::match_and_consume_pending_echo(
            &mut conn,
            &account_id,
            "main",
            Some("req_1"),
            "different",
            now,
        )
        .unwrap();
        assert_eq!(consumed.unwrap().timeline_item_id, echo_tid);
        assert!(
            CloudAssistantRepository::match_and_consume_pending_echo(
                &mut conn,
                &account_id,
                "main",
                Some("req_1"),
                "abc",
                now
            )
            .unwrap()
            .is_none()
        );

        // Handoff CAS redemption fires at most once.
        let (local_bot, local_session_id) =
            seed_bot_and_session(&mut conn, BotBackingKind::LocalRuntime, None);
        let handoff = CloudAssistantHandoffRecord {
            handoff_id: "hoff_1".to_string(),
            idempotency_key: "idem_1".to_string(),
            source_bot_id: Some(local_bot.id.clone()),
            source_session_id: local_session_id,
            source_room_id: None,
            source_origin: CloudAssistantHandoffOrigin::BotAutonomous,
            target_account_id: account_id.clone(),
            target_bot_id: cloud_bot.id.clone(),
            remote_conversation_id: Some("main".to_string()),
            title: "Research Stripe webhooks".to_string(),
            outbound_prompt: "Check latest Stripe webhook docs".to_string(),
            outbound_summary: String::new(),
            redaction_warning: false,
            phase: CloudAssistantHandoffPhase::Running,
            result_summary: None,
            failure_code: None,
            failure_message: None,
            bot_wait_id: None,
            expires_at_ms: now + 60_000,
            redeemed_at_ms: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        CloudAssistantRepository::insert_handoff(&mut conn, &handoff).unwrap();
        let first_redeem = CloudAssistantRepository::redeem_handoff_cas(
            &mut conn,
            "hoff_1",
            CloudAssistantHandoffPhase::Completed,
            Some("Done"),
            None,
            None,
        )
        .unwrap();
        assert!(first_redeem.is_some());
        let second_redeem = CloudAssistantRepository::redeem_handoff_cas(
            &mut conn,
            "hoff_1",
            CloudAssistantHandoffPhase::Completed,
            Some("Duplicate"),
            None,
            None,
        )
        .unwrap();
        assert!(second_redeem.is_none());

        // Local-only conversation mirror cleanup leaves account intact.
        CloudAssistantRepository::upsert_conversation(
            &mut conn,
            &CloudAssistantConversationRecord {
                account_id: account_id.clone(),
                remote_conversation_id: "main".to_string(),
                session_id: cloud_session_id.clone(),
                title: "Main".to_string(),
                is_primary: true,
                initial_imported: true,
                asking_in_flight: false,
                active_handoff_id: None,
                remote_cursor: None,
                last_used_at_ms: now,
                last_polled_at_ms: Some(now),
                archived: false,
                created_at_ms: now,
                updated_at_ms: now,
            },
        )
        .unwrap();
        assert!(
            CloudAssistantRepository::delete_conversation_mirror_by_session(
                &mut conn,
                &cloud_session_id
            )
            .unwrap()
        );
        assert!(
            CloudAssistantRepository::get_account(&conn, &account_id)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn migration_v116_tracks_plugin_bindings_and_transitions_atomically() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        let first = apply_migrations(&mut conn).unwrap();
        assert!(first.iter().any(|m| m == "116:cloud_assistants_phase2"));
        assert!(apply_migrations(&mut conn).unwrap().is_empty());

        let plugin_id = "acme.research-connector";
        let account_id = CloudAssistantAccountId::new();
        let (cloud_bot, _) = seed_bot_and_session(
            &mut conn,
            BotBackingKind::CloudAssistant,
            Some(account_id.clone()),
        );
        let now = unix_timestamp_ms();
        let account = CloudAssistantAccountRecord {
            account_id: account_id.clone(),
            connector_id: CloudAssistantConnectorId::plugin(plugin_id, "research-agent").unwrap(),
            plugin_id: Some(plugin_id.to_string()),
            plugin_version: Some("1.0.0".to_string()),
            bot_id: cloud_bot.id.clone(),
            remote_account_id: "usr_plugin_7".to_string(),
            display_name: Some("Research Agent".to_string()),
            account_email: Some("team@acme.example".to_string()),
            accent_color: Some("cobalt".to_string()),
            secret_ref: None,
            connection_state: CloudAssistantConnectionState::Ready,
            state_detail: None,
            receive_proactive: true,
            last_synced_at_ms: Some(now),
            connector_meta_json: "{}".to_string(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        CloudAssistantRepository::insert_account(&mut conn, &account).unwrap();

        let by_plugin =
            CloudAssistantRepository::list_accounts_by_plugin(&conn, plugin_id).unwrap();
        assert_eq!(by_plugin.len(), 1);
        assert_eq!(by_plugin[0].plugin_version.as_deref(), Some("1.0.0"));

        // Disable plugin -> Ready transitions to Paused.
        let paused = CloudAssistantRepository::transition_plugin_accounts_state(
            &mut conn,
            plugin_id,
            Some(&[
                CloudAssistantConnectionState::Ready,
                CloudAssistantConnectionState::Unreachable,
            ]),
            CloudAssistantConnectionState::Paused,
            Some("Plugin disabled"),
            None,
        )
        .unwrap();
        assert_eq!(paused.len(), 1);
        assert_eq!(
            paused[0].connection_state,
            CloudAssistantConnectionState::Paused
        );

        // Advisory revocation overrides Paused/Ready -> DisabledByAdvisory.
        let revoked = CloudAssistantRepository::transition_plugin_accounts_state(
            &mut conn,
            plugin_id,
            None,
            CloudAssistantConnectionState::DisabledByAdvisory,
            Some("Disabled by security advisory"),
            None,
        )
        .unwrap();
        assert_eq!(revoked.len(), 1);
        assert_eq!(
            revoked[0].connection_state,
            CloudAssistantConnectionState::DisabledByAdvisory
        );

        // Upgrade + re-enable restores Ready and bumps plugin_version.
        let restored = CloudAssistantRepository::transition_plugin_accounts_state(
            &mut conn,
            plugin_id,
            Some(&[
                CloudAssistantConnectionState::Paused,
                CloudAssistantConnectionState::DisabledByAdvisory,
            ]),
            CloudAssistantConnectionState::Ready,
            None,
            Some("1.0.1"),
        )
        .unwrap();
        assert_eq!(restored.len(), 1);
        assert_eq!(
            restored[0].connection_state,
            CloudAssistantConnectionState::Ready
        );
        assert_eq!(restored[0].plugin_version.as_deref(), Some("1.0.1"));

        // Uninstall transitions to SignedOut while keeping the account row intact.
        let signed_out = CloudAssistantRepository::transition_plugin_accounts_state(
            &mut conn,
            plugin_id,
            None,
            CloudAssistantConnectionState::SignedOut,
            Some("Connector plugin uninstalled"),
            None,
        )
        .unwrap();
        assert_eq!(signed_out.len(), 1);
        assert_eq!(
            signed_out[0].connection_state,
            CloudAssistantConnectionState::SignedOut
        );
    }

    #[test]
    fn migration_v116_upgrades_handoffs_missing_source_room_id() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        apply_migrations(&mut conn).unwrap();

        // Simulate a database migrated to v116 before `source_room_id` and
        // `idx_cloud_assistant_handoffs_room` were added.
        conn.execute_batch(
            "DROP INDEX IF EXISTS idx_cloud_assistant_handoffs_room;
             ALTER TABLE cloud_assistant_handoffs DROP COLUMN source_room_id;",
        )
        .unwrap();
        assert!(!table_has_column(&conn, "cloud_assistant_handoffs", "source_room_id").unwrap());

        let reapplied = apply_migrations(&mut conn).unwrap();
        assert!(
            reapplied.iter().any(|m| m == "116:cloud_assistants_phase2"),
            "expected phase2 migration to re-run and add source_room_id: {reapplied:?}"
        );
        assert!(table_has_column(&conn, "cloud_assistant_handoffs", "source_room_id").unwrap());

        let index_exists: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_cloud_assistant_handoffs_room'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(index_exists, 1);
    }

    #[test]
    fn cloud_mirror_topics_watch_candidates_and_metadata_sync() {
        use crate::BotSessionRepository;
        use vibex_core::{BotSessionKind, BotSessionLink};

        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        apply_migrations(&mut conn).unwrap();

        let account_id = CloudAssistantAccountId::new();
        let (cloud_bot, primary_sid) = seed_bot_and_session(
            &mut conn,
            BotBackingKind::CloudAssistant,
            Some(account_id.clone()),
        );
        let now = unix_timestamp_ms();
        let account = CloudAssistantAccountRecord {
            account_id: account_id.clone(),
            connector_id: CloudAssistantConnectorId::builtin_manus(),
            plugin_id: None,
            plugin_version: None,
            bot_id: cloud_bot.id.clone(),
            remote_account_id: "usr_watch_test".to_string(),
            display_name: Some("Muse".to_string()),
            account_email: None,
            accent_color: None,
            secret_ref: None,
            connection_state: CloudAssistantConnectionState::Ready,
            state_detail: None,
            receive_proactive: true,
            last_synced_at_ms: Some(now),
            connector_meta_json: "{}".to_string(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        CloudAssistantRepository::insert_account(&mut conn, &account).unwrap();

        let primary_session = SessionRepository::get(&conn, &primary_sid)
            .unwrap()
            .unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: cloud_bot.id.clone(),
                session_id: primary_sid.clone(),
                kind: BotSessionKind::CloudMirror,
                external_ref: Some("main".to_string()),
                is_home: true,
                created_at_ms: now,
            },
        )
        .unwrap();
        CloudAssistantRepository::upsert_conversation(
            &mut conn,
            &CloudAssistantConversationRecord {
                account_id: account_id.clone(),
                remote_conversation_id: "main".to_string(),
                session_id: primary_sid.clone(),
                title: "Muse".to_string(),
                is_primary: true,
                initial_imported: false,
                asking_in_flight: false,
                active_handoff_id: None,
                remote_cursor: None,
                last_used_at_ms: now,
                last_polled_at_ms: None,
                archived: false,
                created_at_ms: now,
                updated_at_ms: now,
            },
        )
        .unwrap();

        // Create two side-chat mirror sessions: one lazy (`initial_imported = false`) and one
        // already imported (`initial_imported = true`).
        let mut make_side = |remote_id: &str, title: &str, initial_imported: bool, used_at: i64| {
            let sid = VibexSessionId::new();
            SessionRepository::insert(
                &conn,
                &AgentSession {
                    id: sid.clone(),
                    title: title.to_string(),
                    project_id: primary_session.project_id.clone(),
                    workspace_id: primary_session.workspace_id.clone(),
                    workspace_root: primary_session.workspace_root.clone(),
                    workspace_mode: primary_session.workspace_mode,
                    agent_id: AgentId::parse("cloud-assistant").unwrap(),
                    state: AgentSessionState::Idle,
                    safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                    created_at_ms: now,
                    updated_at_ms: now,
                    last_message_at_ms: now,
                    archived_at_ms: None,
                    deleted_at_ms: None,
                    tools: Default::default(),
                    transport: Default::default(),
                    terminal: None,
                },
            )
            .unwrap();
            BotSessionRepository::link(
                &conn,
                &BotSessionLink {
                    bot_id: cloud_bot.id.clone(),
                    session_id: sid.clone(),
                    kind: BotSessionKind::CloudMirror,
                    external_ref: Some(remote_id.to_string()),
                    is_home: false,
                    created_at_ms: now,
                },
            )
            .unwrap();
            CloudAssistantRepository::upsert_conversation(
                &mut conn,
                &CloudAssistantConversationRecord {
                    account_id: account_id.clone(),
                    remote_conversation_id: remote_id.to_string(),
                    session_id: sid.clone(),
                    title: title.to_string(),
                    is_primary: false,
                    initial_imported,
                    asking_in_flight: false,
                    active_handoff_id: None,
                    remote_cursor: None,
                    last_used_at_ms: used_at,
                    last_polled_at_ms: None,
                    archived: false,
                    created_at_ms: now,
                    updated_at_ms: now,
                },
            )
            .unwrap();
            sid
        };

        let lazy_sid = make_side("thread_lazy", "Lazy Thread", false, now + 5_000);
        let imported_sid = make_side("thread_imported", "Imported Thread", true, now + 2_000);

        // 1. `list_watch_candidates` includes primary & imported side-chat, but SKIPS untouched lazy row.
        let candidates =
            CloudAssistantRepository::list_watch_candidates(&conn, &account_id, now - 60_000, 10)
                .unwrap();
        let candidate_ids: Vec<&str> = candidates
            .iter()
            .map(|c| c.remote_conversation_id.as_str())
            .collect();
        assert!(candidate_ids.contains(&"main"));
        assert!(candidate_ids.contains(&"thread_imported"));
        assert!(
            !candidate_ids.contains(&"thread_lazy"),
            "untouched lazy mirror row must not be scheduled for background history polling"
        );

        // 2. `update_conversation_metadata` updates title & monotonic `last_used_at_ms`.
        assert!(
            CloudAssistantRepository::update_conversation_metadata(
                &mut conn,
                &account_id,
                "thread_lazy",
                Some("Renamed Lazy Thread"),
                Some(now + 20_000),
                None,
            )
            .unwrap()
        );
        // Smaller timestamp is ignored monotonically.
        assert!(
            !CloudAssistantRepository::update_conversation_metadata(
                &mut conn,
                &account_id,
                "thread_lazy",
                Some("Renamed Lazy Thread"),
                Some(now + 1_000),
                None,
            )
            .unwrap()
        );
        SessionRepository::sync_cloud_mirror_title(
            &conn,
            &lazy_sid,
            "Renamed Lazy Thread",
            now + 20_000,
        )
        .unwrap();

        // 3. Archiving syncs `cloud_assistant_conversations.archived` and surfaces properly in
        // `BotSessionRepository::list_home_session_summaries_with_options`.
        SessionRepository::archive(&conn, &imported_sid).unwrap();
        assert!(
            CloudAssistantRepository::set_conversation_archived_by_session(
                &mut conn,
                &imported_sid,
                true,
            )
            .unwrap()
        );

        let all_topics = BotSessionRepository::list_home_session_summaries_with_options(
            &conn,
            &cloud_bot.id,
            true,
        )
        .unwrap();
        assert_eq!(all_topics.len(), 3);
        let primary_row = all_topics
            .iter()
            .find(|t| t.session_id == primary_sid)
            .unwrap();
        assert!(primary_row.is_home);
        let lazy_row = all_topics
            .iter()
            .find(|t| t.session_id == lazy_sid)
            .unwrap();
        assert!(!lazy_row.is_home);
        assert_eq!(lazy_row.title, "Renamed Lazy Thread");
        assert!(lazy_row.updated_at_ms >= now + 20_000);
        assert!(lazy_row.archived_at_ms.is_none());

        let archived_row = all_topics
            .iter()
            .find(|t| t.session_id == imported_sid)
            .unwrap();
        assert!(!archived_row.is_home);
        assert!(archived_row.archived_at_ms.is_some());

        let active_only = BotSessionRepository::list_home_session_summaries_with_options(
            &conn,
            &cloud_bot.id,
            false,
        )
        .unwrap();
        assert_eq!(active_only.len(), 2);
        assert!(active_only.iter().all(|t| t.session_id != imported_sid));
    }

    #[test]
    fn ensure_cloud_mirror_session_is_atomic_and_sidebar_query_filters_orphan_mirrors() {
        use crate::BotSessionRepository;
        use vibex_core::{BotSessionKind, BotSessionLink};

        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        apply_migrations(&mut conn).unwrap();

        let account_id = CloudAssistantAccountId::new();
        let (cloud_bot, primary_sid) = seed_bot_and_session(
            &mut conn,
            BotBackingKind::CloudAssistant,
            Some(account_id.clone()),
        );
        let now = unix_timestamp_ms();
        let old_ts = now - 72 * 60 * 60 * 1_000;
        let account = CloudAssistantAccountRecord {
            account_id: account_id.clone(),
            connector_id: CloudAssistantConnectorId::builtin_manus(),
            plugin_id: None,
            plugin_version: None,
            bot_id: cloud_bot.id.clone(),
            remote_account_id: "usr_atomic_test".to_string(),
            display_name: Some("Muse".to_string()),
            account_email: None,
            accent_color: None,
            secret_ref: None,
            connection_state: CloudAssistantConnectionState::Ready,
            state_detail: None,
            receive_proactive: true,
            last_synced_at_ms: Some(now),
            connector_meta_json: "{}".to_string(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        CloudAssistantRepository::insert_account(&mut conn, &account).unwrap();
        let primary_session = SessionRepository::get(&conn, &primary_sid)
            .unwrap()
            .unwrap();

        let build_candidate = |sid: VibexSessionId, title: &str, ts: i64| {
            let sess = AgentSession {
                id: sid.clone(),
                title: title.to_string(),
                project_id: primary_session.project_id.clone(),
                workspace_id: primary_session.workspace_id.clone(),
                workspace_root: primary_session.workspace_root.clone(),
                workspace_mode: primary_session.workspace_mode,
                agent_id: AgentId::parse("cloud-assistant").unwrap(),
                state: AgentSessionState::Idle,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms: ts,
                updated_at_ms: ts,
                last_message_at_ms: ts,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: Default::default(),
                transport: Default::default(),
                terminal: None,
            };
            let link = BotSessionLink {
                bot_id: cloud_bot.id.clone(),
                session_id: sid.clone(),
                kind: BotSessionKind::CloudMirror,
                external_ref: Some("thread_atomic".to_string()),
                is_home: false,
                created_at_ms: ts,
            };
            let conv = CloudAssistantConversationRecord {
                account_id: account_id.clone(),
                remote_conversation_id: "thread_atomic".to_string(),
                session_id: sid,
                title: title.to_string(),
                is_primary: false,
                initial_imported: false,
                asking_in_flight: false,
                active_handoff_id: None,
                remote_cursor: None,
                last_used_at_ms: ts,
                last_polled_at_ms: None,
                archived: false,
                created_at_ms: now,
                updated_at_ms: now,
            };
            (sess, link, conv)
        };

        // 1. Atomic mirror creation deduplicates duplicate candidate insertions without leaving orphans.
        let sid_winner = VibexSessionId::new();
        let (sess_a, link_a, conv_a) = build_candidate(sid_winner.clone(), "Initial", old_ts);
        let (stored_a, stored_conv_a, created_a) =
            CloudAssistantRepository::ensure_cloud_mirror_session(
                &mut conn, &sess_a, &link_a, &conv_a,
            )
            .unwrap();
        assert!(created_a);
        assert_eq!(stored_a.id, sid_winner);
        assert_eq!(stored_conv_a.session_id, sid_winner);

        let sid_loser = VibexSessionId::new();
        let (sess_b, link_b, conv_b) = build_candidate(sid_loser.clone(), "Duplicate", now);
        let (stored_b, stored_conv_b, created_b) =
            CloudAssistantRepository::ensure_cloud_mirror_session(
                &mut conn, &sess_b, &link_b, &conv_b,
            )
            .unwrap();
        assert!(!created_b);
        assert_eq!(stored_b.id, sid_winner);
        assert_eq!(stored_conv_b.session_id, sid_winner);
        assert!(
            SessionRepository::get(&conn, &sid_loser).unwrap().is_none(),
            "losing concurrent mirror creation must not leave an orphan agent_sessions row"
        );
        assert!(
            BotSessionRepository::get_by_session(&conn, &sid_loser)
                .unwrap()
                .is_none(),
            "losing concurrent mirror creation must not leave an orphan bot_sessions row"
        );

        // 2. Title sync on historical session preserves `old_ts` without forcing `now`.
        let renamed = SessionRepository::sync_cloud_mirror_title(
            &conn,
            &sid_winner,
            "Backfilled Historical Title",
            old_ts,
        )
        .unwrap()
        .expect("title should update");
        assert_eq!(renamed.title, "Backfilled Historical Title");
        assert_eq!(
            renamed.updated_at_ms, old_ts,
            "sync_cloud_mirror_title must not force updated_at_ms = now"
        );

        // 3. Legacy orphaned `bot_sessions(kind = 'cloud_mirror')` row without a matching
        // `cloud_assistant_conversations` row is excluded from sidebar topic summaries.
        let orphan_sid = VibexSessionId::new();
        let (orphan_sess, orphan_link, _) = build_candidate(orphan_sid.clone(), "Ghost", now);
        SessionRepository::insert(&conn, &orphan_sess).unwrap();
        BotSessionRepository::link(&conn, &orphan_link).unwrap();

        let summaries = BotSessionRepository::list_home_session_summaries_with_options(
            &conn,
            &cloud_bot.id,
            true,
        )
        .unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].session_id, sid_winner);
        assert!(
            summaries.iter().all(|s| s.session_id != orphan_sid),
            "orphaned cloud_mirror link without cloud_assistant_conversations row must not render"
        );
    }
}
