//! Persistence for persistent Vibex Bots in `vibex.db` (schema migration 95).
//!
//! Stores authoritative `BotRecord`, session role links (`bot_sessions`),
//! numbered work items (`bot_items`), one-shot waits (`bot_waits`), and
//! cross-device inbox marks (`bot_inbox_marks`), plus additive columns on
//! `agent_delegations`, `im_bindings`, and `scheduled_tasks`.

use crate::CachedConnectionExt as _;
use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use vibex_core::{
    AgentDelegationId, AgentSessionSafety, AgentSessionState, BotAutonomyPreset,
    BotExecutionPolicy, BotHomeSessionSummary, BotId, BotInboxMark, BotInboxMarkState, BotIssueRef,
    BotItem, BotItemId, BotItemQuestion, BotItemStatus, BotLookAroundConfig,
    BotManagedSessionOrigin, BotManagedSessionRecord, BotManagedSessionState, BotMemoryConfig,
    BotPrRef, BotRecord, BotRoomMessage, BotRoomRecord, BotRoomReplyMode, BotRoomSenderKind,
    BotSessionKind, BotSessionLink, BotTemplateId, BotWait, BotWaitId, BotWaitStatus,
    BotWorkerSummary, DelegationCollaborationKind, DelegationWakeMode, EffectiveBotRepoAccess,
    ForgeRepoAccessLevel, ImBindingId, ProjectId, ScheduledTask, ScheduledTaskId,
    ScheduledTaskListRequest, ScheduledTaskStatus, ScheduledTaskTarget, SessionGroupId,
    SessionRuntimeSelection, SessionToolSettings, VibexError, VibexResult, VibexSessionId,
    WorkspaceId, unix_timestamp_ms,
};

use crate::{
    AgentDelegationRepository, AppliedMigrations, ForgeRepository, ForgeStewardRepository,
    PermissionRepository, ScheduledTaskRepository, SessionControllerRepository, SessionRepository,
    WorkspaceRepository, collect_rows, enum_from_db_sql, enum_to_db, json_from_db_sql, json_to_db,
    map_scheduled_task, optional_json_from_db_sql, parse_id_sql, parse_optional_id_sql,
    storage_err,
};

const BOT_TABLES: &[&str] = &[
    "bots",
    "bot_sessions",
    "bot_items",
    "bot_waits",
    "bot_inbox_marks",
    "bot_rooms",
    "bot_room_messages",
    "bot_managed_sessions",
];

const BOT_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS bots (
    id TEXT PRIMARY KEY,
    slug TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    template_id TEXT,
    avatar_json TEXT NOT NULL,
    reply_style TEXT NOT NULL DEFAULT 'concise',
    soul TEXT NOT NULL,
    soul_sha256 TEXT NOT NULL,
    paused INTEGER NOT NULL DEFAULT 0,
    first_look_completed INTEGER NOT NULL DEFAULT 0,
    config_json TEXT NOT NULL,
    accepted_offers_json TEXT NOT NULL DEFAULT '[]',
    home_workspace_id TEXT NOT NULL,
    home_session_id TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    archived_at_ms INTEGER
);

CREATE INDEX IF NOT EXISTS idx_bots_archived_updated
    ON bots(archived_at_ms, updated_at_ms DESC);

CREATE TABLE IF NOT EXISTS bot_sessions (
    bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    session_id TEXT NOT NULL REFERENCES agent_sessions(session_id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    external_ref TEXT,
    is_home INTEGER NOT NULL DEFAULT 0,
    pending_context_reset_at_ms INTEGER,
    context_reset_sequence INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (bot_id, session_id)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_bot_sessions_session
    ON bot_sessions(session_id);

CREATE INDEX IF NOT EXISTS idx_bot_sessions_bot_kind
    ON bot_sessions(bot_id, kind, created_at_ms DESC);

CREATE TABLE IF NOT EXISTS bot_items (
    id TEXT PRIMARY KEY,
    bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    number INTEGER NOT NULL,
    title TEXT NOT NULL,
    summary TEXT,
    status TEXT NOT NULL,
    origin_session_id TEXT,
    linked_delegation_ids_json TEXT NOT NULL DEFAULT '[]',
    linked_pr_refs_json TEXT NOT NULL DEFAULT '[]',
    linked_issue_refs_json TEXT NOT NULL DEFAULT '[]',
    question_json TEXT,
    snoozed_until_ms INTEGER,
    dismissed_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE (bot_id, number)
);

CREATE INDEX IF NOT EXISTS idx_bot_items_bot_status_updated
    ON bot_items(bot_id, status, updated_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_bot_items_snoozed
    ON bot_items(snoozed_until_ms)
    WHERE snoozed_until_ms IS NOT NULL;

CREATE TABLE IF NOT EXISTS bot_waits (
    id TEXT PRIMARY KEY,
    bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    session_id TEXT NOT NULL REFERENCES agent_sessions(session_id) ON DELETE CASCADE,
    item_id TEXT REFERENCES bot_items(id) ON DELETE SET NULL,
    kind TEXT NOT NULL,
    trigger_json TEXT NOT NULL DEFAULT '{}',
    prompt TEXT NOT NULL,
    attempt INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 2,
    due_at_ms INTEGER NOT NULL,
    status TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_bot_waits_status_due
    ON bot_waits(status, due_at_ms ASC);

CREATE INDEX IF NOT EXISTS idx_bot_waits_bot_session
    ON bot_waits(bot_id, session_id, status);

CREATE TABLE IF NOT EXISTS bot_inbox_marks (
    target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    state TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (target_kind, target_id)
);

CREATE TABLE IF NOT EXISTS bot_rooms (
    id TEXT PRIMARY KEY,
    group_id TEXT,
    title TEXT NOT NULL,
    member_bot_ids_json TEXT NOT NULL DEFAULT '[]',
    member_refs_json TEXT,
    lead_bot_id TEXT NOT NULL,
    reply_mode TEXT NOT NULL DEFAULT 'default_bot',
    last_addressed_bot_id TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_bot_rooms_updated
    ON bot_rooms(updated_at_ms DESC);

CREATE TABLE IF NOT EXISTS bot_room_messages (
    id TEXT PRIMARY KEY,
    room_id TEXT NOT NULL REFERENCES bot_rooms(id) ON DELETE CASCADE,
    sender_kind TEXT NOT NULL,
    sender_bot_id TEXT,
    sender_instance_id TEXT,
    sender_label TEXT NOT NULL,
    text TEXT NOT NULL,
    routed_bot_ids_json TEXT NOT NULL DEFAULT '[]',
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_bot_room_messages_room_created
    ON bot_room_messages(room_id, created_at_ms ASC, id ASC);

CREATE TABLE IF NOT EXISTS bot_managed_sessions (
    bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    session_id TEXT NOT NULL REFERENCES agent_sessions(session_id) ON DELETE CASCADE,
    project_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    origin TEXT NOT NULL,
    state TEXT NOT NULL,
    keep_open INTEGER NOT NULL DEFAULT 0,
    item_id TEXT REFERENCES bot_items(id) ON DELETE SET NULL,
    note TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (bot_id, session_id)
);

CREATE INDEX IF NOT EXISTS idx_bot_managed_sessions_session
    ON bot_managed_sessions(session_id, state, updated_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_bot_managed_sessions_bot_state
    ON bot_managed_sessions(bot_id, state, updated_at_ms DESC);
"#;

fn default_bot_safety() -> AgentSessionSafety {
    AgentSessionSafety::workspace_write_ask_on_risk()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BotPersistedConfig {
    #[serde(default)]
    default_runtime: Option<SessionRuntimeSelection>,
    #[serde(default)]
    autonomy_preset: BotAutonomyPreset,
    #[serde(default = "default_bot_safety")]
    safety: AgentSessionSafety,
    #[serde(default)]
    tools: SessionToolSettings,
    #[serde(default)]
    execution_policy: BotExecutionPolicy,
    #[serde(default)]
    allowed_project_ids: Vec<ProjectId>,
    #[serde(default)]
    skill_project_ids: Vec<ProjectId>,
    #[serde(default)]
    memory_config: BotMemoryConfig,
    #[serde(default)]
    look_around: BotLookAroundConfig,
}

impl Default for BotPersistedConfig {
    fn default() -> Self {
        Self {
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::default(),
            safety: default_bot_safety(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::default(),
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
        }
    }
}

fn table_exists(conn: &Connection, table: &str) -> VibexResult<bool> {
    let exists = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![table],
            |_| Ok(()),
        )
        .optional()
        .map_err(storage_err(
            "migration_check_failed",
            "failed to inspect sqlite_master for bot tables",
        ))?
        .is_some();
    Ok(exists)
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> VibexResult<bool> {
    if !table_exists(conn, table)? {
        return Ok(false);
    }
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&sql).map_err(storage_err(
        "migration_check_failed",
        "failed to inspect table columns for bot migration",
    ))?;
    let mut rows = stmt.query([]).map_err(storage_err(
        "migration_check_failed",
        "failed to query table_info for bot migration",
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

fn bot_tables_present(conn: &Connection) -> VibexResult<bool> {
    for table in BOT_TABLES {
        if !table_exists(conn, table)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn apply_bots(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 95;
    const NAME: &str = "bots";

    let has_wake_mode = table_has_column(conn, "agent_delegations", "wake_mode")?;
    let has_collab_kind = table_has_column(conn, "agent_delegations", "collaboration_kind")?;
    let has_im_target_bot = table_has_column(conn, "im_bindings", "target_bot_id")?;
    let has_sched_target = table_has_column(conn, "scheduled_tasks", "target_json")?;
    let has_room_reply_mode = table_has_column(conn, "bot_rooms", "reply_mode")?;
    let has_room_member_refs = table_has_column(conn, "bot_rooms", "member_refs_json")?;
    let has_room_msg_sender_instance =
        table_has_column(conn, "bot_room_messages", "sender_instance_id")?;
    let has_session_pending_reset =
        table_has_column(conn, "bot_sessions", "pending_context_reset_at_ms")?;
    let has_session_reset_seq = table_has_column(conn, "bot_sessions", "context_reset_sequence")?;

    if migrations.contains(VERSION)
        && bot_tables_present(conn)?
        && has_wake_mode
        && has_collab_kind
        && has_im_target_bot
        && has_sched_target
        && has_room_reply_mode
        && has_room_member_refs
        && has_room_msg_sender_instance
        && has_session_pending_reset
        && has_session_reset_seq
    {
        return Ok(());
    }

    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start bots migration",
    ))?;

    tx.execute_batch(BOT_SCHEMA_SQL).map_err(storage_err(
        "migration_apply_failed",
        "failed to create bot tables",
    ))?;

    if !has_wake_mode && table_exists(&tx, "agent_delegations")? {
        tx.execute(
            "ALTER TABLE agent_delegations ADD COLUMN wake_mode TEXT NOT NULL DEFAULT 'pull_only'",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add agent_delegations.wake_mode column",
        ))?;
    }
    if !has_collab_kind && table_exists(&tx, "agent_delegations")? {
        tx.execute(
            "ALTER TABLE agent_delegations ADD COLUMN collaboration_kind TEXT NOT NULL DEFAULT 'worker_task'",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add agent_delegations.collaboration_kind column",
        ))?;
    }
    if !has_im_target_bot && table_exists(&tx, "im_bindings")? {
        tx.execute("ALTER TABLE im_bindings ADD COLUMN target_bot_id TEXT", [])
            .map_err(storage_err(
                "migration_apply_failed",
                "failed to add im_bindings.target_bot_id column",
            ))?;
        tx.execute(
            "CREATE INDEX IF NOT EXISTS idx_im_bindings_target_bot ON im_bindings(target_bot_id)",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to create idx_im_bindings_target_bot",
        ))?;
    }
    if !has_sched_target && table_exists(&tx, "scheduled_tasks")? {
        tx.execute(
            "ALTER TABLE scheduled_tasks ADD COLUMN target_json TEXT",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add scheduled_tasks.target_json column",
        ))?;
    }
    if !has_room_reply_mode
        && table_exists(&tx, "bot_rooms")?
        && !table_has_column(&tx, "bot_rooms", "reply_mode")?
    {
        tx.execute(
            "ALTER TABLE bot_rooms ADD COLUMN reply_mode TEXT NOT NULL DEFAULT 'default_bot'",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add bot_rooms.reply_mode column",
        ))?;
    }
    if !has_room_member_refs
        && table_exists(&tx, "bot_rooms")?
        && !table_has_column(&tx, "bot_rooms", "member_refs_json")?
    {
        tx.execute("ALTER TABLE bot_rooms ADD COLUMN member_refs_json TEXT", [])
            .map_err(storage_err(
                "migration_apply_failed",
                "failed to add bot_rooms.member_refs_json column",
            ))?;
    }
    if !has_room_msg_sender_instance
        && table_exists(&tx, "bot_room_messages")?
        && !table_has_column(&tx, "bot_room_messages", "sender_instance_id")?
    {
        tx.execute(
            "ALTER TABLE bot_room_messages ADD COLUMN sender_instance_id TEXT",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add bot_room_messages.sender_instance_id column",
        ))?;
    }
    if !has_session_pending_reset
        && table_exists(&tx, "bot_sessions")?
        && !table_has_column(&tx, "bot_sessions", "pending_context_reset_at_ms")?
    {
        tx.execute(
            "ALTER TABLE bot_sessions ADD COLUMN pending_context_reset_at_ms INTEGER",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add bot_sessions.pending_context_reset_at_ms column",
        ))?;
    }
    if !has_session_reset_seq
        && table_exists(&tx, "bot_sessions")?
        && !table_has_column(&tx, "bot_sessions", "context_reset_sequence")?
    {
        tx.execute(
            "ALTER TABLE bot_sessions ADD COLUMN context_reset_sequence INTEGER NOT NULL DEFAULT 0",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add bot_sessions.context_reset_sequence column",
        ))?;
    }

    let now_ms = unix_timestamp_ms();
    let already_recorded = migrations.contains(VERSION);
    if !already_recorded {
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
            params![VERSION, NAME, now_ms],
        )
        .map_err(storage_err(
            "migration_record_failed",
            "failed to record bots migration",
        ))?;
    }
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit bots migration",
    ))?;
    if !already_recorded {
        migrations.record(VERSION, NAME);
    }
    Ok(())
}

/// Returns the default placeholder title assigned to an unnamed Bot direct topic
/// (`"{bot_name} Topic"`), normalized with the same rule applied at session creation.
pub fn bot_direct_topic_placeholder_title(bot_name: &str) -> String {
    let raw = format!("{bot_name} Topic");
    vibex_core::normalize_agent_session_title(&raw).unwrap_or(raw)
}

/// Unlocks existing untouched Bot direct topics whose title is still the
/// default `"{bot.name} Topic"` placeholder.
///
/// Older builds passed the placeholder title through `create_session`, which
/// set `title_locked = 1` and prevented first-turn and per-turn auto-titling.
/// Main home topics (`is_home = 1`), custom-titled direct topics, non-direct
/// Bot sessions, and ordinary user sessions are left untouched.
pub(crate) fn apply_unlock_bot_direct_topic_placeholder_titles(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 108;
    const NAME: &str = "unlock_bot_direct_topic_placeholder_titles";
    if migrations.contains(VERSION) {
        return Ok(());
    }

    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start Bot direct topic title unlock migration transaction",
    ))?;
    let candidates = {
        let mut stmt = tx
            .prepare(
                "SELECT s.session_id, s.title, b.name
                 FROM agent_sessions s
                 JOIN bot_sessions bs ON bs.session_id = s.session_id
                 JOIN bots b ON b.id = bs.bot_id
                 WHERE bs.kind = 'home'
                   AND bs.is_home = 0
                   AND s.title_locked = 1
                   AND s.deleted_at_ms IS NULL",
            )
            .map_err(storage_err(
                "migration_apply_failed",
                "failed to query locked Bot direct topic sessions",
            ))?;
        stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to read locked Bot direct topic sessions",
        ))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to collect locked Bot direct topic sessions",
        ))?
    };

    for (session_id, title, bot_name) in candidates {
        let raw_placeholder = format!("{bot_name} Topic");
        let normalized_placeholder = bot_direct_topic_placeholder_title(&bot_name);
        if title == raw_placeholder || title == normalized_placeholder {
            // Preserve `updated_at_ms` so unlocking untouched placeholder rows
            // never reorders existing direct topics.
            tx.execute(
                "UPDATE agent_sessions
                 SET title_locked = 0
                 WHERE session_id = ?1 AND title_locked = 1 AND title = ?2",
                params![session_id, title],
            )
            .map_err(storage_err(
                "migration_apply_failed",
                "failed to unlock Bot direct topic placeholder title",
            ))?;
        }
    }
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record Bot direct topic title unlock migration",
    ))?;
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit Bot direct topic title unlock migration",
    ))?;
    migrations.record(VERSION, NAME);
    Ok(())
}

fn map_bot_row(row: &Row<'_>) -> rusqlite::Result<BotRecord> {
    let config: BotPersistedConfig = json_from_db_sql(row.get("config_json")?)?;
    let template_id: Option<BotTemplateId> = match row.get::<_, Option<String>>("template_id")? {
        Some(raw) => Some(enum_from_db_sql(raw)?),
        None => None,
    };
    Ok(BotRecord {
        id: parse_id_sql(row.get("id")?, BotId::parse)?,
        slug: row.get("slug")?,
        name: row.get("name")?,
        description: row.get("description")?,
        backing_kind: row
            .get::<_, Option<String>>("backing_kind")
            .ok()
            .flatten()
            .as_deref()
            .map(vibex_core::BotBackingKind::from_db_str)
            .unwrap_or_default(),
        cloud_assistant_account_id: row
            .get::<_, Option<String>>("cloud_assistant_account_id")
            .ok()
            .flatten()
            .map(vibex_core::CloudAssistantAccountId::parse)
            .transpose()
            .map_err(|err| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        err.to_string(),
                    )),
                )
            })?,
        template_id,
        avatar: json_from_db_sql(row.get("avatar_json")?)?,
        reply_style: enum_from_db_sql(row.get("reply_style")?)?,
        soul: row.get("soul")?,
        soul_sha256: row.get("soul_sha256")?,
        paused: row.get::<_, i64>("paused")? != 0,
        first_look_completed: row.get::<_, i64>("first_look_completed")? != 0,
        default_runtime: config.default_runtime,
        autonomy_preset: config.autonomy_preset,
        safety: config.safety,
        tools: config.tools,
        execution_policy: config.execution_policy,
        allowed_project_ids: config.allowed_project_ids,
        skill_project_ids: config.skill_project_ids,
        home_workspace_id: parse_id_sql(row.get("home_workspace_id")?, WorkspaceId::parse)?,
        home_session_id: parse_optional_id_sql(row.get("home_session_id")?, VibexSessionId::parse)?,
        accepted_offers: json_from_db_sql(row.get("accepted_offers_json")?)?,
        memory_config: config.memory_config,
        look_around: config.look_around,
        peer_link_preset: row
            .get::<_, Option<String>>("peer_link_preset")
            .ok()
            .flatten()
            .as_deref()
            .and_then(vibex_core::BotPeerLinkPreset::parse)
            .unwrap_or_default(),
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
        archived_at_ms: row.get("archived_at_ms")?,
    })
}

fn config_from_bot(bot: &BotRecord) -> BotPersistedConfig {
    BotPersistedConfig {
        default_runtime: bot.default_runtime.clone(),
        autonomy_preset: bot.autonomy_preset,
        safety: bot.safety.clone(),
        tools: bot.tools.clone(),
        execution_policy: bot.execution_policy.clone(),
        allowed_project_ids: bot.allowed_project_ids.clone(),
        skill_project_ids: bot.skill_project_ids.clone(),
        memory_config: bot.memory_config.clone(),
        look_around: bot.look_around.clone(),
    }
}

pub struct BotRepository;

impl BotRepository {
    pub fn insert(conn: &Connection, bot: &BotRecord) -> VibexResult<()> {
        let template_id = bot.template_id.as_ref().map(enum_to_db).transpose()?;
        let avatar_json = json_to_db(&bot.avatar)?;
        let reply_style = enum_to_db(&bot.reply_style)?;
        let config_json = json_to_db(&config_from_bot(bot))?;
        let accepted_offers_json = json_to_db(&bot.accepted_offers)?;
        conn.execute_cached(
            "INSERT INTO bots (
                id, slug, name, description, backing_kind, cloud_assistant_account_id,
                template_id, avatar_json, reply_style,
                soul, soul_sha256, paused, first_look_completed, config_json,
                accepted_offers_json, home_workspace_id, home_session_id,
                peer_link_preset, created_at_ms, updated_at_ms, archived_at_ms
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9,
                ?10, ?11, ?12, ?13, ?14,
                ?15, ?16, ?17,
                ?18, ?19, ?20, ?21
            )",
            params![
                bot.id.as_str(),
                bot.slug,
                bot.name,
                bot.description,
                bot.backing_kind.as_db_str(),
                bot.cloud_assistant_account_id
                    .as_ref()
                    .map(vibex_core::CloudAssistantAccountId::as_str),
                template_id,
                avatar_json,
                reply_style,
                bot.soul,
                bot.soul_sha256,
                i64::from(bot.paused),
                i64::from(bot.first_look_completed),
                config_json,
                accepted_offers_json,
                bot.home_workspace_id.as_str(),
                bot.home_session_id.as_ref().map(VibexSessionId::as_str),
                bot.peer_link_preset.as_str(),
                bot.created_at_ms,
                bot.updated_at_ms,
                bot.archived_at_ms,
            ],
        )
        .map_err(storage_err(
            "bot_insert_failed",
            "failed to insert bot record",
        ))?;
        Ok(())
    }

    pub fn update(conn: &Connection, bot: &BotRecord) -> VibexResult<()> {
        let template_id = bot.template_id.as_ref().map(enum_to_db).transpose()?;
        let avatar_json = json_to_db(&bot.avatar)?;
        let reply_style = enum_to_db(&bot.reply_style)?;
        let config_json = json_to_db(&config_from_bot(bot))?;
        let accepted_offers_json = json_to_db(&bot.accepted_offers)?;
        let updated = conn
            .execute_cached(
                "UPDATE bots SET
                    slug = ?2,
                    name = ?3,
                    description = ?4,
                    backing_kind = ?5,
                    cloud_assistant_account_id = ?6,
                    template_id = ?7,
                    avatar_json = ?8,
                    reply_style = ?9,
                    soul = ?10,
                    soul_sha256 = ?11,
                    paused = ?12,
                    first_look_completed = ?13,
                    config_json = ?14,
                    accepted_offers_json = ?15,
                    home_workspace_id = ?16,
                    home_session_id = ?17,
                    peer_link_preset = ?18,
                    updated_at_ms = ?19,
                    archived_at_ms = ?20
                 WHERE id = ?1",
                params![
                    bot.id.as_str(),
                    bot.slug,
                    bot.name,
                    bot.description,
                    bot.backing_kind.as_db_str(),
                    bot.cloud_assistant_account_id
                        .as_ref()
                        .map(vibex_core::CloudAssistantAccountId::as_str),
                    template_id,
                    avatar_json,
                    reply_style,
                    bot.soul,
                    bot.soul_sha256,
                    i64::from(bot.paused),
                    i64::from(bot.first_look_completed),
                    config_json,
                    accepted_offers_json,
                    bot.home_workspace_id.as_str(),
                    bot.home_session_id.as_ref().map(VibexSessionId::as_str),
                    bot.peer_link_preset.as_str(),
                    bot.updated_at_ms,
                    bot.archived_at_ms,
                ],
            )
            .map_err(storage_err(
                "bot_update_failed",
                "failed to update bot record",
            ))?;
        if updated == 0 {
            return Err(VibexError::storage("bot_not_found", "bot not found"));
        }
        Ok(())
    }

    pub fn get(conn: &Connection, bot_id: &BotId) -> VibexResult<Option<BotRecord>> {
        conn.query_row_cached(
            "SELECT * FROM bots WHERE id = ?1",
            params![bot_id.as_str()],
            map_bot_row,
        )
        .optional()
        .map_err(storage_err("bot_get_failed", "failed to load bot record"))
    }

    pub fn get_by_slug(conn: &Connection, slug: &str) -> VibexResult<Option<BotRecord>> {
        conn.query_row_cached(
            "SELECT * FROM bots WHERE slug = ?1",
            params![slug],
            map_bot_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_get_by_slug_failed",
            "failed to load bot record by slug",
        ))
    }

    pub fn list(conn: &Connection, include_archived: bool) -> VibexResult<Vec<BotRecord>> {
        let sql = if include_archived {
            "SELECT * FROM bots ORDER BY created_at_ms ASC"
        } else {
            "SELECT * FROM bots WHERE archived_at_ms IS NULL ORDER BY created_at_ms ASC"
        };
        let mut stmt = conn
            .prepare_cached(sql)
            .map_err(storage_err("bot_list_failed", "failed to prepare bot list"))?;
        let rows = stmt
            .query_map([], map_bot_row)
            .map_err(storage_err("bot_list_failed", "failed to query bot list"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err("bot_list_failed", "failed to map bot row"))?);
        }
        Ok(out)
    }

    pub fn set_peer_link_preset(
        conn: &Connection,
        bot_id: &BotId,
        preset: vibex_core::BotPeerLinkPreset,
    ) -> VibexResult<BotRecord> {
        let now = unix_timestamp_ms();
        let updated = conn
            .execute_cached(
                "UPDATE bots SET peer_link_preset = ?2, updated_at_ms = ?3 WHERE id = ?1",
                params![bot_id.as_str(), preset.as_str(), now],
            )
            .map_err(storage_err(
                "bot_peer_link_preset_update_failed",
                "failed to update bot peer link preset",
            ))?;
        if updated == 0 {
            return Err(VibexError::storage("bot_not_found", "bot not found"));
        }
        Self::get(conn, bot_id)?
            .ok_or_else(|| VibexError::storage("bot_not_found", "bot not found"))
    }

    pub fn set_paused(conn: &Connection, bot_id: &BotId, paused: bool) -> VibexResult<BotRecord> {
        let now = unix_timestamp_ms();
        let updated = conn
            .execute_cached(
                "UPDATE bots SET paused = ?2, updated_at_ms = ?3 WHERE id = ?1",
                params![bot_id.as_str(), i64::from(paused), now],
            )
            .map_err(storage_err(
                "bot_pause_failed",
                "failed to update bot pause state",
            ))?;
        if updated == 0 {
            return Err(VibexError::storage("bot_not_found", "bot not found"));
        }
        Self::get(conn, bot_id)?
            .ok_or_else(|| VibexError::storage("bot_not_found", "bot not found"))
    }

    pub fn set_all_paused(conn: &Connection, paused: bool) -> VibexResult<usize> {
        let now = unix_timestamp_ms();
        conn.execute_cached(
            "UPDATE bots SET paused = ?1, updated_at_ms = ?2 WHERE archived_at_ms IS NULL",
            params![i64::from(paused), now],
        )
        .map_err(storage_err(
            "bot_pause_all_failed",
            "failed to update pause state for all bots",
        ))
    }

    pub fn set_home_session(
        conn: &Connection,
        bot_id: &BotId,
        session_id: Option<&VibexSessionId>,
    ) -> VibexResult<()> {
        let now = unix_timestamp_ms();
        conn.execute_cached(
            "UPDATE bots SET home_session_id = ?2, updated_at_ms = ?3 WHERE id = ?1",
            params![bot_id.as_str(), session_id.map(VibexSessionId::as_str), now],
        )
        .map_err(storage_err(
            "bot_home_session_update_failed",
            "failed to update bot home session",
        ))?;
        Ok(())
    }

    pub fn mark_first_look_completed(conn: &Connection, bot_id: &BotId) -> VibexResult<()> {
        let now = unix_timestamp_ms();
        conn.execute_cached(
            "UPDATE bots SET first_look_completed = 1, updated_at_ms = ?2 WHERE id = ?1",
            params![bot_id.as_str(), now],
        )
        .map_err(storage_err(
            "bot_first_look_update_failed",
            "failed to mark bot first look completed",
        ))?;
        Ok(())
    }

    pub fn record_accepted_offer(
        conn: &Connection,
        bot_id: &BotId,
        offer_id: &str,
    ) -> VibexResult<BotRecord> {
        let mut bot = Self::get(conn, bot_id)?
            .ok_or_else(|| VibexError::storage("bot_not_found", "bot not found"))?;
        if !bot
            .accepted_offers
            .iter()
            .any(|existing| existing == offer_id)
        {
            bot.accepted_offers.push(offer_id.to_string());
            bot.updated_at_ms = unix_timestamp_ms();
            Self::update(conn, &bot)?;
        }
        Ok(bot)
    }

    pub fn delete(conn: &Connection, bot_id: &BotId) -> VibexResult<bool> {
        let deleted = conn
            .execute_cached("DELETE FROM bots WHERE id = ?1", params![bot_id.as_str()])
            .map_err(storage_err("bot_delete_failed", "failed to delete bot"))?;
        Ok(deleted > 0)
    }
}

fn map_bot_session_row(row: &Row<'_>) -> rusqlite::Result<BotSessionLink> {
    Ok(BotSessionLink {
        bot_id: parse_id_sql(row.get("bot_id")?, BotId::parse)?,
        session_id: parse_id_sql(row.get("session_id")?, VibexSessionId::parse)?,
        kind: enum_from_db_sql(row.get("kind")?)?,
        external_ref: row.get("external_ref")?,
        is_home: row.get::<_, i64>("is_home")? != 0,
        created_at_ms: row.get("created_at_ms")?,
    })
}

/// Forward-compatible row mapper for `bot_sessions` list queries.
///
/// When a newer Vibex release writes a `BotSessionKind` value into a shared
/// `vibex.db` that an older runtime binary does not recognize yet, skipping
/// that single row prevents the entire Bot listing/status snapshot from failing
/// while preserving strict decoding for invalid IDs or column types.
fn try_map_bot_session_row(row: &Row<'_>) -> rusqlite::Result<Option<BotSessionLink>> {
    let bot_id = parse_id_sql(row.get("bot_id")?, BotId::parse)?;
    let session_id = parse_id_sql(row.get("session_id")?, VibexSessionId::parse)?;
    let raw_kind: String = row.get("kind")?;
    let Ok(kind) = crate::enum_from_db::<BotSessionKind>(raw_kind.clone()) else {
        tracing::warn!(
            target: "vibex_db",
            bot_id = %bot_id,
            session_id = %session_id,
            kind = %raw_kind,
            "skipping bot_sessions row with unrecognized kind"
        );
        return Ok(None);
    };
    Ok(Some(BotSessionLink {
        bot_id,
        session_id,
        kind,
        external_ref: row.get("external_ref")?,
        is_home: row.get::<_, i64>("is_home")? != 0,
        created_at_ms: row.get("created_at_ms")?,
    }))
}

fn normalize_home_session_preview(raw: &str) -> Option<String> {
    let collapsed = vibex_core::sanitize_bot_preview_text(raw)?;
    let mut out = String::new();
    let mut chars = collapsed.chars();
    for _ in 0..96 {
        if let Some(ch) = chars.next() {
            out.push(ch);
        } else {
            return Some(out);
        }
    }
    if chars.next().is_some() {
        out.push('…');
    }
    Some(out)
}

pub struct BotSessionRepository;

impl BotSessionRepository {
    pub fn link(conn: &Connection, link: &BotSessionLink) -> VibexResult<()> {
        let kind = enum_to_db(&link.kind)?;
        if link.is_home {
            conn.execute_cached(
                "UPDATE bot_sessions SET is_home = 0 WHERE bot_id = ?1 AND is_home = 1",
                params![link.bot_id.as_str()],
            )
            .map_err(storage_err(
                "bot_session_clear_home_failed",
                "failed to clear previous bot home flag",
            ))?;
        }
        conn.execute_cached(
            "INSERT INTO bot_sessions (
                bot_id, session_id, kind, external_ref, is_home, created_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(bot_id, session_id) DO UPDATE SET
                kind = excluded.kind,
                external_ref = excluded.external_ref,
                is_home = excluded.is_home",
            params![
                link.bot_id.as_str(),
                link.session_id.as_str(),
                kind,
                link.external_ref,
                i64::from(link.is_home),
                link.created_at_ms,
            ],
        )
        .map_err(storage_err(
            "bot_session_link_failed",
            "failed to link session to bot",
        ))?;
        Ok(())
    }

    pub fn get_by_session(
        conn: &Connection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<BotSessionLink>> {
        conn.query_row_cached(
            "SELECT * FROM bot_sessions WHERE session_id = ?1",
            params![session_id.as_str()],
            map_bot_session_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_session_lookup_failed",
            "failed to lookup bot session link",
        ))
    }

    pub fn list_by_bot(conn: &Connection, bot_id: &BotId) -> VibexResult<Vec<BotSessionLink>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT * FROM bot_sessions WHERE bot_id = ?1 ORDER BY is_home DESC, created_at_ms DESC",
            )
            .map_err(storage_err(
                "bot_session_list_failed",
                "failed to prepare bot_sessions query",
            ))?;
        let rows = stmt
            .query_map(params![bot_id.as_str()], try_map_bot_session_row)
            .map_err(storage_err(
                "bot_session_list_failed",
                "failed to query bot_sessions",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            if let Some(link) = row.map_err(storage_err(
                "bot_session_list_failed",
                "failed to map bot_sessions row",
            ))? {
                out.push(link);
            }
        }
        Ok(out)
    }

    /// Atomically activates an existing `home` session owned by `bot_id`,
    /// clearing any previous `is_home = 1` flag and updating `bots.home_session_id`.
    ///
    /// Rejects archived bots, sessions that do not belong to `bot_id`, sessions
    /// whose kind is not `BotSessionKind::Home`, or sessions that have been
    /// deleted/archived. If the previous active home session was completely
    /// unused (no visible messages, tool activity, streaming, or pending waits),
    /// it is atomically soft-deleted so accidental fresh-chat + undo leaves no
    /// orphan empty chat in history.
    pub fn switch_home_session(
        conn: &mut Connection,
        bot_id: &BotId,
        session_id: &VibexSessionId,
    ) -> VibexResult<BotRecord> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "bot_session_switch_tx_failed",
                "failed to start bot home session switch transaction",
            ))?;
        let bot = BotRepository::get(&tx, bot_id)?
            .ok_or_else(|| VibexError::storage("bot_not_found", "bot not found"))?;
        if bot.archived_at_ms.is_some() {
            return Err(VibexError::validation(
                "bot_archived",
                "archived bots cannot switch home sessions",
            ));
        }
        let link = Self::get_by_session(&tx, session_id)?
            .filter(|existing| &existing.bot_id == bot_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "bot_session_not_owned",
                    "target session does not belong to this bot",
                )
            })?;
        if link.kind != BotSessionKind::Home {
            return Err(VibexError::validation(
                "bot_session_not_home",
                "only home chat sessions can be activated as the active home session",
            ));
        }
        let target_lifecycle: Option<(Option<i64>, Option<i64>)> = tx
            .query_row_cached(
                "SELECT deleted_at_ms, archived_at_ms FROM agent_sessions WHERE session_id = ?1",
                params![session_id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage_err(
                "bot_session_lookup_failed",
                "failed to verify target agent session",
            ))?;
        if !matches!(target_lifecycle, Some((None, None))) {
            return Err(VibexError::validation(
                "bot_session_not_found",
                "target home session no longer exists",
            ));
        }
        tx.execute_cached(
            "UPDATE bot_sessions SET is_home = 0 WHERE bot_id = ?1 AND is_home = 1 AND session_id != ?2",
            params![bot_id.as_str(), session_id.as_str()],
        )
        .map_err(storage_err(
            "bot_session_clear_home_failed",
            "failed to clear previous bot home flag",
        ))?;
        let updated_rows = tx
            .execute_cached(
                "UPDATE bot_sessions SET is_home = 1 WHERE bot_id = ?1 AND session_id = ?2",
                params![bot_id.as_str(), session_id.as_str()],
            )
            .map_err(storage_err(
                "bot_session_switch_home_failed",
                "failed to set target bot home flag",
            ))?;
        if updated_rows == 0 {
            return Err(VibexError::validation(
                "bot_session_not_owned",
                "target session does not belong to this bot",
            ));
        }
        let now = unix_timestamp_ms();
        tx.execute_cached(
            "UPDATE bots SET home_session_id = ?2, updated_at_ms = ?3 WHERE id = ?1",
            params![bot_id.as_str(), session_id.as_str(), now],
        )
        .map_err(storage_err(
            "bot_home_session_update_failed",
            "failed to update bot home session",
        ))?;

        if let Some(prev_sid) = bot.home_session_id.as_ref()
            && prev_sid != session_id
        {
            let should_prune_empty = tx
                .query_row_cached(
                    "SELECT 1
                     FROM bot_sessions bs
                     JOIN agent_sessions s ON s.session_id = bs.session_id
                     WHERE bs.bot_id = ?1
                       AND bs.session_id = ?2
                       AND bs.kind = 'home'
                       AND s.deleted_at_ms IS NULL
                       AND s.archived_at_ms IS NULL
                       AND s.state != 'running'
                       AND NOT EXISTS (
                           SELECT 1
                           FROM bot_waits w
                           WHERE w.session_id = bs.session_id
                             AND w.status = 'waiting'
                       )
                       AND NOT EXISTS (
                           SELECT 1
                           FROM agent_timeline_items t
                           WHERE t.session_id = bs.session_id
                             AND (
                                 (
                                     t.kind = 'user_message'
                                     AND COALESCE(json_extract(t.payload_json, '$.data.provenance.kind'), '') != 'system_continuation'
                                     AND LTRIM(COALESCE(json_extract(t.payload_json, '$.data.text'), '')) NOT LIKE '[From Worker Coordinator · %'
                                     AND LTRIM(COALESCE(json_extract(t.payload_json, '$.data.text'), '')) NOT LIKE '[From Routine: %'
                                     AND NOT (
                                         LTRIM(COALESCE(json_extract(t.payload_json, '$.data.text'), '')) LIKE '[From %'
                                         AND (
                                             COALESCE(json_extract(t.payload_json, '$.data.text'), '') LIKE '% · authority=owner_routine]%'
                                             OR COALESCE(json_extract(t.payload_json, '$.data.text'), '') LIKE '% · authority=info_only]%'
                                         )
                                     )
                                 )
                                 OR (
                                     t.kind = 'agent_message'
                                     AND TRIM(COALESCE(json_extract(t.payload_json, '$.data.text'), '')) != ''
                                     AND UPPER(TRIM(COALESCE(json_extract(t.payload_json, '$.data.text'), ''))) != '[[QUIET]]'
                                 )
                                 OR t.kind IN (
                                     'agent_message_delta',
                                     'tool_call',
                                     'command',
                                     'file_operation',
                                     'web_search',
                                     'image_generation',
                                     'elicitation_request',
                                     'ui_surface'
                                 )
                             )
                       )",
                    params![bot_id.as_str(), prev_sid.as_str()],
                    |_| Ok(()),
                )
                .optional()
                .map_err(storage_err(
                    "bot_session_empty_check_failed",
                    "failed to check whether previous home session is empty",
                ))?
                .is_some();
            if should_prune_empty {
                tx.execute_cached(
                    "UPDATE agent_sessions SET deleted_at_ms = ?2, updated_at_ms = ?2 WHERE session_id = ?1 AND deleted_at_ms IS NULL",
                    params![prev_sid.as_str(), now],
                )
                .map_err(storage_err(
                    "bot_session_prune_empty_failed",
                    "failed to prune abandoned empty home session",
                ))?;
            }
        }

        let updated = BotRepository::get(&tx, bot_id)?
            .ok_or_else(|| VibexError::storage("bot_not_found", "bot not found"))?;
        tx.commit().map_err(storage_err(
            "bot_session_switch_commit_failed",
            "failed to commit bot home session switch",
        ))?;
        Ok(updated)
    }

    /// Lists all active/historical non-deleted `home` sessions for `bot_id` with
    /// aggregated message counts and latest message previews in a single-pass
    /// SQLite CTE, ordered with the active `is_home` session first and then by
    /// most recent activity / creation descending.
    pub fn list_home_session_summaries(
        conn: &Connection,
        bot_id: &BotId,
    ) -> VibexResult<Vec<BotHomeSessionSummary>> {
        Self::list_home_session_summaries_with_options(conn, bot_id, false)
    }

    /// Lists `home` direct topics for `bot_id`, optionally including archived
    /// sub-topics (always sorted after active topics, with the pinned `is_home`
    /// main topic first).
    pub fn list_home_session_summaries_with_options(
        conn: &Connection,
        bot_id: &BotId,
        include_archived: bool,
    ) -> VibexResult<Vec<BotHomeSessionSummary>> {
        let mut stmt = conn
            .prepare_cached(
                "WITH home_links AS (
                    SELECT
                        bs.bot_id,
                        bs.session_id,
                        CASE
                            WHEN bs.kind = 'cloud_mirror' THEN COALESCE(cac.is_primary, bs.is_home)
                            ELSE bs.is_home
                        END AS is_home,
                        bs.pending_context_reset_at_ms,
                        bs.created_at_ms,
                        s.title,
                        s.state,
                        s.updated_at_ms,
                        COALESCE(cac.last_used_at_ms, 0) AS cloud_last_used_at_ms,
                        CASE
                            WHEN s.archived_at_ms IS NOT NULL THEN s.archived_at_ms
                            WHEN COALESCE(cac.archived, 0) != 0 THEN MAX(s.updated_at_ms, bs.created_at_ms)
                            ELSE NULL
                        END AS archived_at_ms
                    FROM bot_sessions bs
                    JOIN agent_sessions s ON s.session_id = bs.session_id
                    LEFT JOIN cloud_assistant_conversations cac ON cac.session_id = bs.session_id
                    WHERE bs.bot_id = ?1
                      AND bs.kind IN ('home', 'cloud_mirror')
                      AND (bs.kind <> 'cloud_mirror' OR cac.session_id IS NOT NULL)
                      AND s.deleted_at_ms IS NULL
                      AND (?2 != 0 OR (s.archived_at_ms IS NULL AND COALESCE(cac.archived, 0) = 0))
                ),
                visible_messages AS (
                    SELECT
                        t.session_id,
                        t.sequence,
                        t.timestamp_ms,
                        TRIM(COALESCE(json_extract(t.payload_json, '$.data.text'), '')) AS trimmed_text
                    FROM agent_timeline_items t
                    JOIN home_links hl ON hl.session_id = t.session_id
                    WHERE (
                        t.kind = 'user_message'
                        AND COALESCE(json_extract(t.payload_json, '$.data.provenance.kind'), '') != 'system_continuation'
                        AND LTRIM(COALESCE(json_extract(t.payload_json, '$.data.text'), '')) NOT LIKE '[From Worker Coordinator · %'
                        AND LTRIM(COALESCE(json_extract(t.payload_json, '$.data.text'), '')) NOT LIKE '[From Routine: %'
                        AND NOT (
                            LTRIM(COALESCE(json_extract(t.payload_json, '$.data.text'), '')) LIKE '[From %'
                            AND (
                                COALESCE(json_extract(t.payload_json, '$.data.text'), '') LIKE '% · authority=owner_routine]%'
                                OR COALESCE(json_extract(t.payload_json, '$.data.text'), '') LIKE '% · authority=info_only]%'
                            )
                        )
                    ) OR (
                        t.kind = 'agent_message'
                        AND COALESCE(json_extract(t.payload_json, '$.data.isFinal'), 1) != 0
                        AND TRIM(COALESCE(json_extract(t.payload_json, '$.data.text'), '')) != ''
                        AND UPPER(TRIM(COALESCE(json_extract(t.payload_json, '$.data.text'), ''))) != '[[QUIET]]'
                    )
                ),
                session_stats AS (
                    SELECT
                        session_id,
                        COUNT(*) AS message_count,
                        MAX(timestamp_ms) AS last_message_at_ms,
                        MAX(CASE
                            WHEN trimmed_text != '' AND UPPER(trimmed_text) != '[[QUIET]]'
                            THEN sequence
                        END) AS last_preview_seq
                    FROM visible_messages
                    GROUP BY session_id
                )
                SELECT
                    hl.bot_id,
                    hl.session_id,
                    hl.is_home,
                    hl.pending_context_reset_at_ms,
                    hl.created_at_ms,
                    hl.title,
                    hl.state,
                    hl.updated_at_ms,
                    hl.cloud_last_used_at_ms,
                    hl.archived_at_ms,
                    COALESCE(st.message_count, 0) AS message_count,
                    st.last_message_at_ms,
                    json_extract(last_item.payload_json, '$.data.text') AS last_message_text
                FROM home_links hl
                LEFT JOIN session_stats st ON st.session_id = hl.session_id
                LEFT JOIN agent_timeline_items last_item
                    ON last_item.session_id = hl.session_id
                   AND last_item.sequence = st.last_preview_seq",
            )
            .map_err(storage_err(
                "bot_home_sessions_list_failed",
                "failed to prepare bot home session summaries query",
            ))?;
        let include_archived_flag: i64 = if include_archived { 1 } else { 0 };
        let rows = stmt
            .query_map(params![bot_id.as_str(), include_archived_flag], |row| {
                let bot_id = parse_id_sql(row.get("bot_id")?, BotId::parse)?;
                let session_id = parse_id_sql(row.get("session_id")?, VibexSessionId::parse)?;
                let is_home = row.get::<_, i64>("is_home")? != 0;
                let pending_context_reset_at_ms: Option<i64> =
                    row.get("pending_context_reset_at_ms")?;
                let created_at_ms: i64 = row.get("created_at_ms")?;
                let title: String = row.get("title")?;
                let state: AgentSessionState = enum_from_db_sql(row.get::<_, String>("state")?)?;
                let session_updated_at_ms: i64 = row.get("updated_at_ms")?;
                let cloud_last_used_at_ms: i64 = row.get("cloud_last_used_at_ms")?;
                let archived_at_ms: Option<i64> = row.get("archived_at_ms")?;
                let message_count_raw: i64 = row.get("message_count")?;
                let last_message_at_ms: Option<i64> = row.get("last_message_at_ms")?;
                let last_message_text: Option<String> = row.get("last_message_text")?;
                let updated_at_ms = session_updated_at_ms
                    .max(cloud_last_used_at_ms)
                    .max(last_message_at_ms.unwrap_or(0))
                    .max(created_at_ms);
                Ok(BotHomeSessionSummary {
                    bot_id,
                    session_id,
                    is_home,
                    title,
                    state,
                    unread_count: 0,
                    pending_attention_count: 0,
                    message_count: usize::try_from(message_count_raw.max(0)).unwrap_or(0),
                    preview: last_message_text
                        .as_deref()
                        .and_then(normalize_home_session_preview),
                    created_at_ms,
                    updated_at_ms,
                    archived_at_ms,
                    pending_context_reset_at_ms,
                })
            })
            .map_err(storage_err(
                "bot_home_sessions_list_failed",
                "failed to query bot home session summaries",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_home_sessions_list_failed",
                "failed to map bot home session summary row",
            ))?);
        }
        out.sort_by(|a, b| {
            b.is_home
                .cmp(&a.is_home)
                .then_with(|| a.archived_at_ms.is_some().cmp(&b.archived_at_ms.is_some()))
                .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
                .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
                .then_with(|| a.session_id.as_str().cmp(b.session_id.as_str()))
        });
        Ok(out)
    }

    /// Reads `(pending_context_reset_at_ms, context_reset_sequence)` for a Bot
    /// session link. Returns `Ok(None)` for non-Bot sessions.
    pub fn get_context_reset_state(
        conn: &Connection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<(Option<i64>, i64)>> {
        conn.query_row_cached(
            "SELECT pending_context_reset_at_ms, context_reset_sequence
             FROM bot_sessions
             WHERE session_id = ?1",
            params![session_id.as_str()],
            |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(storage_err(
            "bot_session_context_reset_lookup_failed",
            "failed to read bot session context reset state",
        ))
    }

    /// Idempotently marks a Bot direct (`home`) session as pending context reset.
    ///
    /// Preserves the original `pending_context_reset_at_ms` timestamp if already
    /// marked, returning the persisted timestamp (or `Ok(None)` if no matching
    /// direct session row exists).
    pub fn set_pending_context_reset(
        conn: &Connection,
        bot_id: &BotId,
        session_id: &VibexSessionId,
        now_ms: i64,
    ) -> VibexResult<Option<i64>> {
        let updated = conn
            .execute_cached(
                "UPDATE bot_sessions
                 SET pending_context_reset_at_ms = COALESCE(pending_context_reset_at_ms, ?3)
                 WHERE bot_id = ?1 AND session_id = ?2 AND kind = 'home'",
                params![bot_id.as_str(), session_id.as_str(), now_ms],
            )
            .map_err(storage_err(
                "bot_session_set_pending_reset_failed",
                "failed to persist pending context reset marker",
            ))?;
        if updated == 0 {
            return Ok(None);
        }
        conn.query_row_cached(
            "SELECT pending_context_reset_at_ms
             FROM bot_sessions
             WHERE bot_id = ?1 AND session_id = ?2 AND kind = 'home'",
            params![bot_id.as_str(), session_id.as_str()],
            |row| row.get::<_, Option<i64>>(0),
        )
        .optional()
        .map_err(storage_err(
            "bot_session_context_reset_lookup_failed",
            "failed to reload pending context reset marker",
        ))
        .map(Option::flatten)
    }

    /// Clears a pending context reset marker before the next message is sent
    /// (Undo). Returns `true` when a pending marker was cleared.
    pub fn clear_pending_context_reset(
        conn: &Connection,
        bot_id: &BotId,
        session_id: &VibexSessionId,
    ) -> VibexResult<bool> {
        let updated = conn
            .execute_cached(
                "UPDATE bot_sessions
                 SET pending_context_reset_at_ms = NULL
                 WHERE bot_id = ?1
                   AND session_id = ?2
                   AND kind = 'home'
                   AND pending_context_reset_at_ms IS NOT NULL",
                params![bot_id.as_str(), session_id.as_str()],
            )
            .map_err(storage_err(
                "bot_session_clear_pending_reset_failed",
                "failed to clear pending context reset marker",
            ))?;
        Ok(updated > 0)
    }

    /// Consumes a pending context reset when the next turn is admitted, clearing
    /// `pending_context_reset_at_ms` and advancing `context_reset_sequence` so
    /// subsequent context bridges never replay pre-reset conversation history.
    pub fn consume_pending_context_reset(
        conn: &Connection,
        session_id: &VibexSessionId,
        reset_sequence: i64,
    ) -> VibexResult<bool> {
        let updated = conn
            .execute_cached(
                "UPDATE bot_sessions
                 SET pending_context_reset_at_ms = NULL,
                     context_reset_sequence = MAX(context_reset_sequence, ?2)
                 WHERE session_id = ?1
                   AND kind = 'home'
                   AND pending_context_reset_at_ms IS NOT NULL",
                params![session_id.as_str(), reset_sequence.max(0)],
            )
            .map_err(storage_err(
                "bot_session_consume_pending_reset_failed",
                "failed to consume pending context reset marker",
            ))?;
        Ok(updated > 0)
    }

    pub fn find_im_thread(
        conn: &Connection,
        bot_id: &BotId,
        external_ref: &str,
    ) -> VibexResult<Option<BotSessionLink>> {
        Self::find_by_kind_and_external_ref(conn, bot_id, BotSessionKind::ImThread, external_ref)
    }

    pub fn find_by_kind_and_external_ref(
        conn: &Connection,
        bot_id: &BotId,
        kind: BotSessionKind,
        external_ref: &str,
    ) -> VibexResult<Option<BotSessionLink>> {
        let kind_db = enum_to_db(&kind)?;
        conn.query_row_cached(
            "SELECT * FROM bot_sessions WHERE bot_id = ?1 AND kind = ?2 AND external_ref = ?3",
            params![bot_id.as_str(), kind_db, external_ref],
            map_bot_session_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_session_lookup_failed",
            "failed to lookup bot session by kind and external_ref",
        ))
    }

    /// Lists hidden `standby_topic` sessions owned by `bot_id`, newest first.
    pub fn list_standby_for_bot(
        conn: &Connection,
        bot_id: &BotId,
    ) -> VibexResult<Vec<BotSessionLink>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT * FROM bot_sessions
                 WHERE bot_id = ?1 AND kind = 'standby_topic'
                 ORDER BY created_at_ms DESC, session_id DESC",
            )
            .map_err(storage_err(
                "bot_standby_list_failed",
                "failed to prepare bot standby sessions query",
            ))?;
        let rows = stmt
            .query_map(params![bot_id.as_str()], map_bot_session_row)
            .map_err(storage_err(
                "bot_standby_list_failed",
                "failed to query bot standby sessions",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_standby_list_failed",
                "failed to map bot standby session row",
            ))?);
        }
        Ok(out)
    }

    /// Lists all hidden `standby_topic` sessions across all Bots, oldest first
    /// so LRU eviction, idle TTL expiry, and startup sweeps are deterministic.
    pub fn list_all_standby(conn: &Connection) -> VibexResult<Vec<BotSessionLink>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT * FROM bot_sessions
                 WHERE kind = 'standby_topic'
                 ORDER BY created_at_ms ASC, session_id ASC",
            )
            .map_err(storage_err(
                "bot_standby_list_all_failed",
                "failed to prepare global standby sessions query",
            ))?;
        let rows = stmt
            .query_map([], map_bot_session_row)
            .map_err(storage_err(
                "bot_standby_list_all_failed",
                "failed to query global standby sessions",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_standby_list_all_failed",
                "failed to map global standby session row",
            ))?);
        }
        Ok(out)
    }

    /// Atomically promotes a hidden `standby_topic` into a visible direct topic
    /// (`kind = 'home'`, `is_home = 0`) in a single `IMMEDIATE` SQLite
    /// transaction.
    ///
    /// Returns `Ok(true)` if and only if this caller won the promotion; returns
    /// `Ok(false)` when another caller already claimed the standby topic, the
    /// Bot is archived/missing, or the underlying session was deleted/archived.
    pub fn claim_standby_topic(
        conn: &mut Connection,
        bot_id: &BotId,
        session_id: &VibexSessionId,
        title: &str,
        lock_title: bool,
        now_ms: i64,
    ) -> VibexResult<bool> {
        let normalized_title =
            vibex_core::normalize_agent_session_title(title).ok_or_else(|| {
                VibexError::validation("session_title_empty", "session title must not be empty")
            })?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "bot_standby_claim_tx_failed",
                "failed to begin standby topic claim transaction",
            ))?;

        let bot_active: bool = tx
            .query_row_cached(
                "SELECT 1 FROM bots WHERE id = ?1 AND archived_at_ms IS NULL",
                params![bot_id.as_str()],
                |_| Ok(()),
            )
            .optional()
            .map_err(storage_err(
                "bot_standby_claim_bot_check_failed",
                "failed to verify bot state during standby claim",
            ))?
            .is_some();
        if !bot_active {
            return Ok(false);
        }

        let session_active: bool = tx
            .query_row_cached(
                "SELECT 1 FROM agent_sessions
                 WHERE session_id = ?1
                   AND deleted_at_ms IS NULL
                   AND archived_at_ms IS NULL",
                params![session_id.as_str()],
                |_| Ok(()),
            )
            .optional()
            .map_err(storage_err(
                "bot_standby_claim_session_check_failed",
                "failed to verify session state during standby claim",
            ))?
            .is_some();
        if !session_active {
            return Ok(false);
        }

        let promoted = tx
            .execute_cached(
                "UPDATE bot_sessions
                 SET kind = 'home', is_home = 0, external_ref = NULL, created_at_ms = ?3
                 WHERE bot_id = ?1 AND session_id = ?2 AND kind = 'standby_topic'",
                params![bot_id.as_str(), session_id.as_str(), now_ms],
            )
            .map_err(storage_err(
                "bot_standby_claim_promote_failed",
                "failed to promote standby topic link",
            ))?;
        if promoted == 0 {
            return Ok(false);
        }

        let title_locked_flag: i64 = i64::from(lock_title);
        let updated_session = tx
            .execute_cached(
                "UPDATE agent_sessions
                 SET title = ?2,
                     title_locked = ?3,
                     created_at_ms = ?4,
                     updated_at_ms = ?4
                 WHERE session_id = ?1
                   AND deleted_at_ms IS NULL
                   AND archived_at_ms IS NULL",
                params![
                    session_id.as_str(),
                    normalized_title,
                    title_locked_flag,
                    now_ms,
                ],
            )
            .map_err(storage_err(
                "bot_standby_claim_session_update_failed",
                "failed to update promoted standby session metadata",
            ))?;
        if updated_session == 0 {
            return Ok(false);
        }

        tx.commit().map_err(storage_err(
            "bot_standby_claim_commit_failed",
            "failed to commit standby topic claim transaction",
        ))?;
        Ok(true)
    }

    /// Removes a hidden `standby_topic` link row (no-op if already claimed or absent).
    pub fn delete_standby_link(
        conn: &Connection,
        bot_id: &BotId,
        session_id: &VibexSessionId,
    ) -> VibexResult<bool> {
        let deleted = conn
            .execute_cached(
                "DELETE FROM bot_sessions
                 WHERE bot_id = ?1 AND session_id = ?2 AND kind = 'standby_topic'",
                params![bot_id.as_str(), session_id.as_str()],
            )
            .map_err(storage_err(
                "bot_standby_delete_failed",
                "failed to delete standby topic link",
            ))?;
        Ok(deleted > 0)
    }

    /// SQL predicate matching `agent_sessions` rows (aliased as `s`) that do
    /// not belong to any Bot (`bot_sessions`, `bots.home_session_id`, or
    /// `bots.home_workspace_id`). Project sessions managed by a Bot
    /// (`bot_managed_sessions`) live in user project workspaces and are NOT
    /// excluded. Callers should additionally filter
    /// `vibex_core::is_bot_home_root_path(&workspace_root, None)` to cover
    /// orphaned Bot home directories.
    pub const NON_BOT_AGENT_SESSION_PREDICATE: &'static str = "NOT EXISTS (SELECT 1 FROM bot_sessions bs WHERE bs.session_id = s.session_id)
        AND NOT EXISTS (SELECT 1 FROM bots b WHERE b.home_session_id = s.session_id OR b.home_workspace_id = s.workspace_id)";

    /// Returns `true` when `session_id` belongs to a Bot (linked in
    /// `bot_sessions`, recorded as any Bot's `home_session_id`, located in any
    /// Bot's `home_workspace_id`, or rooted under an isolated Bot home path).
    ///
    /// User project sessions delegated to or managed by a Bot
    /// (`bot_managed_sessions`) live in ordinary project workspaces and return
    /// `false`.
    pub fn is_bot_session(conn: &Connection, session_id: &VibexSessionId) -> VibexResult<bool> {
        let matched: i64 = conn
            .query_row_cached(
                "SELECT CASE WHEN
                    EXISTS (SELECT 1 FROM bot_sessions WHERE session_id = ?1)
                    OR EXISTS (SELECT 1 FROM bots WHERE home_session_id = ?1)
                    OR EXISTS (
                        SELECT 1 FROM agent_sessions s
                        JOIN bots b ON b.home_workspace_id = s.workspace_id
                        WHERE s.session_id = ?1
                    )
                 THEN 1 ELSE 0 END",
                params![session_id.as_str()],
                |row| row.get(0),
            )
            .map_err(storage_err(
                "bot_session_lookup_failed",
                "failed to check whether session belongs to a bot",
            ))?;
        if matched != 0 {
            return Ok(true);
        }
        let workspace_root: Option<String> = conn
            .query_row_cached(
                "SELECT workspace_root FROM agent_sessions WHERE session_id = ?1",
                params![session_id.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_err(
                "bot_session_lookup_failed",
                "failed to inspect session workspace root",
            ))?;
        Ok(workspace_root
            .as_deref()
            .is_some_and(|root| vibex_core::is_bot_home_root_path(root, None)))
    }

    /// Returns the default placeholder title (`"{bot.name} Topic"`) when
    /// `session_id` is a Bot direct topic (`kind = 'home'`, `is_home = 0`).
    ///
    /// Returns `Ok(None)` for main home topics (`is_home = 1`), non-direct Bot
    /// sessions, and ordinary non-Bot sessions.
    pub fn direct_topic_placeholder_title(
        conn: &Connection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<String>> {
        let bot_name: Option<String> = conn
            .query_row_cached(
                "SELECT b.name
                 FROM bot_sessions bs
                 JOIN bots b ON b.id = bs.bot_id
                 WHERE bs.session_id = ?1
                   AND bs.kind = 'home'
                   AND bs.is_home = 0",
                params![session_id.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_err(
                "bot_direct_topic_placeholder_lookup_failed",
                "failed to resolve Bot direct topic placeholder title",
            ))?;
        Ok(bot_name.map(|name| bot_direct_topic_placeholder_title(&name)))
    }
}

fn map_bot_item_row(row: &Row<'_>) -> rusqlite::Result<BotItem> {
    let number: i64 = row.get("number")?;
    let linked_issue_refs_json: String = row
        .get::<_, Option<String>>("linked_issue_refs_json")
        .ok()
        .flatten()
        .unwrap_or_else(|| "[]".to_string());
    Ok(BotItem {
        id: parse_id_sql(row.get("id")?, BotItemId::parse)?,
        bot_id: parse_id_sql(row.get("bot_id")?, BotId::parse)?,
        number: u64::try_from(number).unwrap_or(0),
        title: row.get("title")?,
        summary: row.get("summary")?,
        status: enum_from_db_sql(row.get("status")?)?,
        origin_session_id: parse_optional_id_sql(
            row.get("origin_session_id")?,
            VibexSessionId::parse,
        )?,
        linked_delegation_ids: json_from_db_sql(row.get("linked_delegation_ids_json")?)?,
        linked_pr_refs: json_from_db_sql(row.get("linked_pr_refs_json")?)?,
        linked_issue_refs: json_from_db_sql(linked_issue_refs_json)?,
        question: optional_json_from_db_sql(row.get("question_json")?)?,
        snoozed_until_ms: row.get("snoozed_until_ms")?,
        dismissed_at_ms: row.get("dismissed_at_ms")?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

pub struct BotItemRepository;

impl BotItemRepository {
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        conn: &mut Connection,
        bot_id: &BotId,
        title: impl Into<String>,
        summary: Option<String>,
        status: BotItemStatus,
        origin_session_id: Option<VibexSessionId>,
        linked_delegation_ids: Vec<AgentDelegationId>,
        linked_pr_refs: Vec<BotPrRef>,
        question: Option<BotItemQuestion>,
    ) -> VibexResult<BotItem> {
        Self::create_with_issues(
            conn,
            bot_id,
            title,
            summary,
            status,
            origin_session_id,
            linked_delegation_ids,
            linked_pr_refs,
            Vec::new(),
            question,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_with_issues(
        conn: &mut Connection,
        bot_id: &BotId,
        title: impl Into<String>,
        summary: Option<String>,
        status: BotItemStatus,
        origin_session_id: Option<VibexSessionId>,
        linked_delegation_ids: Vec<AgentDelegationId>,
        linked_pr_refs: Vec<BotPrRef>,
        linked_issue_refs: Vec<BotIssueRef>,
        question: Option<BotItemQuestion>,
    ) -> VibexResult<BotItem> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "bot_item_tx_failed",
                "failed to start bot item creation transaction",
            ))?;
        let next_num: i64 = tx
            .query_row_cached(
                "SELECT COALESCE(MAX(number), 0) + 1 FROM bot_items WHERE bot_id = ?1",
                params![bot_id.as_str()],
                |row| row.get(0),
            )
            .map_err(storage_err(
                "bot_item_number_failed",
                "failed to allocate next bot item number",
            ))?;
        let now = unix_timestamp_ms();
        let item = BotItem {
            id: BotItemId::new(),
            bot_id: bot_id.clone(),
            number: u64::try_from(next_num).unwrap_or(1),
            title: title.into(),
            summary,
            status,
            origin_session_id,
            linked_delegation_ids,
            linked_pr_refs,
            linked_issue_refs,
            question,
            snoozed_until_ms: None,
            dismissed_at_ms: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        tx.execute_cached(
            "INSERT INTO bot_items (
                id, bot_id, number, title, summary, status, origin_session_id,
                linked_delegation_ids_json, linked_pr_refs_json, linked_issue_refs_json,
                question_json, snoozed_until_ms, dismissed_at_ms, created_at_ms, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                item.id.as_str(),
                item.bot_id.as_str(),
                next_num,
                item.title,
                item.summary,
                enum_to_db(&item.status)?,
                item.origin_session_id.as_ref().map(VibexSessionId::as_str),
                json_to_db(&item.linked_delegation_ids)?,
                json_to_db(&item.linked_pr_refs)?,
                json_to_db(&item.linked_issue_refs)?,
                item.question.as_ref().map(json_to_db).transpose()?,
                item.snoozed_until_ms,
                item.dismissed_at_ms,
                item.created_at_ms,
                item.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "bot_item_insert_failed",
            "failed to insert bot item",
        ))?;
        tx.commit().map_err(storage_err(
            "bot_item_commit_failed",
            "failed to commit bot item",
        ))?;
        Ok(item)
    }

    pub fn update(conn: &Connection, item: &BotItem) -> VibexResult<()> {
        let updated = conn
            .execute_cached(
                "UPDATE bot_items SET
                    title = ?2,
                    summary = ?3,
                    status = ?4,
                    origin_session_id = ?5,
                    linked_delegation_ids_json = ?6,
                    linked_pr_refs_json = ?7,
                    linked_issue_refs_json = ?8,
                    question_json = ?9,
                    snoozed_until_ms = ?10,
                    dismissed_at_ms = ?11,
                    updated_at_ms = ?12
                 WHERE id = ?1",
                params![
                    item.id.as_str(),
                    item.title,
                    item.summary,
                    enum_to_db(&item.status)?,
                    item.origin_session_id.as_ref().map(VibexSessionId::as_str),
                    json_to_db(&item.linked_delegation_ids)?,
                    json_to_db(&item.linked_pr_refs)?,
                    json_to_db(&item.linked_issue_refs)?,
                    item.question.as_ref().map(json_to_db).transpose()?,
                    item.snoozed_until_ms,
                    item.dismissed_at_ms,
                    item.updated_at_ms,
                ],
            )
            .map_err(storage_err(
                "bot_item_update_failed",
                "failed to update bot item",
            ))?;
        if updated == 0 {
            return Err(VibexError::storage(
                "bot_item_not_found",
                "bot item not found",
            ));
        }
        Ok(())
    }

    /// Atomically updates an existing bot item only when its `bot_id` matches
    /// `item.bot_id` and its current persisted `status` matches `expected_status`.
    /// Returns `Ok(true)` if the row was updated, or `Ok(false)` if no row
    /// matched the precondition (leaving the persisted row untouched).
    pub fn update_if_status(
        conn: &Connection,
        item: &BotItem,
        expected_status: BotItemStatus,
    ) -> VibexResult<bool> {
        let updated = conn
            .execute_cached(
                "UPDATE bot_items SET
                    title = ?3,
                    summary = ?4,
                    status = ?5,
                    origin_session_id = ?6,
                    linked_delegation_ids_json = ?7,
                    linked_pr_refs_json = ?8,
                    linked_issue_refs_json = ?9,
                    question_json = ?10,
                    snoozed_until_ms = ?11,
                    dismissed_at_ms = ?12,
                    updated_at_ms = ?13
                 WHERE id = ?1 AND bot_id = ?2 AND status = ?14",
                params![
                    item.id.as_str(),
                    item.bot_id.as_str(),
                    item.title,
                    item.summary,
                    enum_to_db(&item.status)?,
                    item.origin_session_id.as_ref().map(VibexSessionId::as_str),
                    json_to_db(&item.linked_delegation_ids)?,
                    json_to_db(&item.linked_pr_refs)?,
                    json_to_db(&item.linked_issue_refs)?,
                    item.question.as_ref().map(json_to_db).transpose()?,
                    item.snoozed_until_ms,
                    item.dismissed_at_ms,
                    item.updated_at_ms,
                    enum_to_db(&expected_status)?,
                ],
            )
            .map_err(storage_err(
                "bot_item_update_failed",
                "failed to conditionally update bot item",
            ))?;
        Ok(updated > 0)
    }

    pub fn get(conn: &Connection, item_id: &BotItemId) -> VibexResult<Option<BotItem>> {
        conn.query_row_cached(
            "SELECT * FROM bot_items WHERE id = ?1",
            params![item_id.as_str()],
            map_bot_item_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_item_get_failed",
            "failed to load bot item",
        ))
    }

    pub fn get_by_number(
        conn: &Connection,
        bot_id: &BotId,
        number: u64,
    ) -> VibexResult<Option<BotItem>> {
        let Ok(number_i64) = i64::try_from(number) else {
            return Ok(None);
        };
        conn.query_row_cached(
            "SELECT * FROM bot_items WHERE bot_id = ?1 AND number = ?2",
            params![bot_id.as_str(), number_i64],
            map_bot_item_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_item_get_failed",
            "failed to load bot item by number",
        ))
    }

    pub fn list_by_bot(
        conn: &Connection,
        bot_id: &BotId,
        include_closed: bool,
    ) -> VibexResult<Vec<BotItem>> {
        let sql = if include_closed {
            "SELECT * FROM bot_items WHERE bot_id = ?1 ORDER BY updated_at_ms DESC"
        } else {
            "SELECT * FROM bot_items WHERE bot_id = ?1 AND status NOT IN ('done', 'canceled') ORDER BY updated_at_ms DESC"
        };
        let mut stmt = conn.prepare_cached(sql).map_err(storage_err(
            "bot_item_list_failed",
            "failed to prepare item list",
        ))?;
        let rows = stmt
            .query_map(params![bot_id.as_str()], map_bot_item_row)
            .map_err(storage_err(
                "bot_item_list_failed",
                "failed to query item list",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_item_list_failed",
                "failed to map bot item row",
            ))?);
        }
        Ok(out)
    }

    pub fn list_by_bot_filtered(
        conn: &Connection,
        bot_id: &BotId,
        status: Option<BotItemStatus>,
        limit: usize,
    ) -> VibexResult<Vec<BotItem>> {
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut out = Vec::new();
        if let Some(status) = status {
            let status_db = enum_to_db(&status)?;
            let mut stmt = conn
                .prepare_cached(
                    "SELECT * FROM bot_items
                     WHERE bot_id = ?1 AND status = ?2
                     ORDER BY updated_at_ms DESC, number DESC
                     LIMIT ?3",
                )
                .map_err(storage_err(
                    "bot_item_list_failed",
                    "failed to prepare filtered item list",
                ))?;
            let rows = stmt
                .query_map(
                    params![bot_id.as_str(), status_db, limit_i64],
                    map_bot_item_row,
                )
                .map_err(storage_err(
                    "bot_item_list_failed",
                    "failed to query filtered item list",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "bot_item_list_failed",
                    "failed to map bot item row",
                ))?);
            }
        } else {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT * FROM bot_items
                     WHERE bot_id = ?1
                     ORDER BY updated_at_ms DESC, number DESC
                     LIMIT ?2",
                )
                .map_err(storage_err(
                    "bot_item_list_failed",
                    "failed to prepare filtered item list",
                ))?;
            let rows = stmt
                .query_map(params![bot_id.as_str(), limit_i64], map_bot_item_row)
                .map_err(storage_err(
                    "bot_item_list_failed",
                    "failed to query filtered item list",
                ))?;
            for row in rows {
                out.push(row.map_err(storage_err(
                    "bot_item_list_failed",
                    "failed to map bot item row",
                ))?);
            }
        }
        Ok(out)
    }

    pub fn list_open_all(conn: &Connection) -> VibexResult<Vec<BotItem>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT * FROM bot_items WHERE status NOT IN ('done', 'canceled') ORDER BY updated_at_ms DESC",
            )
            .map_err(storage_err(
                "bot_item_list_open_failed",
                "failed to prepare open bot items query",
            ))?;
        let rows = stmt.query_map([], map_bot_item_row).map_err(storage_err(
            "bot_item_list_open_failed",
            "failed to query open bot items",
        ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_item_list_open_failed",
                "failed to map open bot item row",
            ))?);
        }
        Ok(out)
    }

    pub fn find_open_by_issue(
        conn: &Connection,
        bot_id: &BotId,
        repo: &str,
        number: u64,
    ) -> VibexResult<Option<BotItem>> {
        let items = Self::list_by_bot(conn, bot_id, false)?;
        Ok(items.into_iter().find(|item| {
            item.linked_issue_refs
                .iter()
                .any(|issue| issue.repo.eq_ignore_ascii_case(repo) && issue.number == number)
        }))
    }
}

fn map_bot_wait_row(row: &Row<'_>) -> rusqlite::Result<BotWait> {
    let attempt: i64 = row.get("attempt")?;
    let max_attempts: i64 = row.get("max_attempts")?;
    Ok(BotWait {
        id: parse_id_sql(row.get("id")?, BotWaitId::parse)?,
        bot_id: parse_id_sql(row.get("bot_id")?, BotId::parse)?,
        session_id: parse_id_sql(row.get("session_id")?, VibexSessionId::parse)?,
        item_id: parse_optional_id_sql(row.get("item_id")?, BotItemId::parse)?,
        kind: enum_from_db_sql(row.get("kind")?)?,
        trigger: json_from_db_sql(row.get("trigger_json")?)?,
        prompt: row.get("prompt")?,
        attempt: u32::try_from(attempt).unwrap_or(0),
        max_attempts: u32::try_from(max_attempts).unwrap_or(2),
        due_at_ms: row.get("due_at_ms")?,
        status: enum_from_db_sql(row.get("status")?)?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

/// Forward-compatible row mapper for `bot_waits` list/scheduler queries.
///
/// Unrecognized `kind` or `status` enum values written by a newer Vibex binary
/// are logged and skipped instead of aborting status loading or wait polling
/// for all other rows.
fn try_map_bot_wait_row(row: &Row<'_>) -> rusqlite::Result<Option<BotWait>> {
    let id = parse_id_sql(row.get("id")?, BotWaitId::parse)?;
    let bot_id = parse_id_sql(row.get("bot_id")?, BotId::parse)?;
    let session_id = parse_id_sql(row.get("session_id")?, VibexSessionId::parse)?;
    let item_id = parse_optional_id_sql(row.get("item_id")?, BotItemId::parse)?;
    let raw_kind: String = row.get("kind")?;
    let Ok(kind) = crate::enum_from_db::<vibex_core::BotWaitKind>(raw_kind.clone()) else {
        tracing::warn!(
            target: "vibex_db",
            wait_id = %id,
            bot_id = %bot_id,
            kind = %raw_kind,
            "skipping bot_waits row with unrecognized kind"
        );
        return Ok(None);
    };
    let raw_status: String = row.get("status")?;
    let Ok(status) = crate::enum_from_db::<BotWaitStatus>(raw_status.clone()) else {
        tracing::warn!(
            target: "vibex_db",
            wait_id = %id,
            bot_id = %bot_id,
            status = %raw_status,
            "skipping bot_waits row with unrecognized status"
        );
        return Ok(None);
    };
    let attempt: i64 = row.get("attempt")?;
    let max_attempts: i64 = row.get("max_attempts")?;
    Ok(Some(BotWait {
        id,
        bot_id,
        session_id,
        item_id,
        kind,
        trigger: json_from_db_sql(row.get("trigger_json")?)?,
        prompt: row.get("prompt")?,
        attempt: u32::try_from(attempt).unwrap_or(0),
        max_attempts: u32::try_from(max_attempts).unwrap_or(2),
        due_at_ms: row.get("due_at_ms")?,
        status,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    }))
}

pub struct BotWaitRepository;

impl BotWaitRepository {
    pub fn insert(conn: &Connection, wait: &BotWait) -> VibexResult<()> {
        conn.execute_cached(
            "INSERT INTO bot_waits (
                id, bot_id, session_id, item_id, kind, trigger_json, prompt,
                attempt, max_attempts, due_at_ms, status, created_at_ms, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                wait.id.as_str(),
                wait.bot_id.as_str(),
                wait.session_id.as_str(),
                wait.item_id.as_ref().map(BotItemId::as_str),
                enum_to_db(&wait.kind)?,
                json_to_db(&wait.trigger)?,
                wait.prompt,
                i64::from(wait.attempt),
                i64::from(wait.max_attempts),
                wait.due_at_ms,
                enum_to_db(&wait.status)?,
                wait.created_at_ms,
                wait.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "bot_wait_insert_failed",
            "failed to insert bot wait",
        ))?;
        Ok(())
    }

    pub fn get(conn: &Connection, wait_id: &BotWaitId) -> VibexResult<Option<BotWait>> {
        conn.query_row_cached(
            "SELECT * FROM bot_waits WHERE id = ?1",
            params![wait_id.as_str()],
            map_bot_wait_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_wait_get_failed",
            "failed to load bot wait",
        ))
    }

    pub fn list_by_bot(
        conn: &Connection,
        bot_id: &BotId,
        pending_only: bool,
    ) -> VibexResult<Vec<BotWait>> {
        let sql = if pending_only {
            "SELECT * FROM bot_waits WHERE bot_id = ?1 AND status = 'pending' ORDER BY due_at_ms ASC"
        } else {
            "SELECT * FROM bot_waits WHERE bot_id = ?1 ORDER BY due_at_ms DESC"
        };
        let mut stmt = conn.prepare_cached(sql).map_err(storage_err(
            "bot_wait_list_failed",
            "failed to prepare wait list",
        ))?;
        let rows = stmt
            .query_map(params![bot_id.as_str()], try_map_bot_wait_row)
            .map_err(storage_err(
                "bot_wait_list_failed",
                "failed to query wait list",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            if let Some(wait) = row.map_err(storage_err(
                "bot_wait_list_failed",
                "failed to map bot wait row",
            ))? {
                out.push(wait);
            }
        }
        Ok(out)
    }

    pub fn list_due(conn: &Connection, now_ms: i64, limit: usize) -> VibexResult<Vec<BotWait>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT w.*
                 FROM bot_waits w
                 LEFT JOIN bots b ON b.id = w.bot_id
                 WHERE w.status = 'pending'
                   AND w.due_at_ms <= ?1
                   AND (b.id IS NULL OR b.archived_at_ms IS NOT NULL OR b.paused = 0 OR w.kind = 'quota_resume')
                 ORDER BY w.due_at_ms ASC
                 LIMIT ?2",
            )
            .map_err(storage_err("bot_wait_due_failed", "failed to prepare due waits"))?;
        let rows = stmt
            .query_map(params![now_ms, limit as i64], try_map_bot_wait_row)
            .map_err(storage_err(
                "bot_wait_due_failed",
                "failed to query due waits",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            if let Some(wait) = row.map_err(storage_err(
                "bot_wait_due_failed",
                "failed to map due wait row",
            ))? {
                out.push(wait);
            }
        }
        Ok(out)
    }

    pub fn count_pending_for_bot(conn: &Connection, bot_id: &BotId) -> VibexResult<usize> {
        let count: i64 = conn
            .query_row_cached(
                "SELECT COUNT(*) FROM bot_waits WHERE bot_id = ?1 AND status = 'pending'",
                params![bot_id.as_str()],
                |row| row.get(0),
            )
            .map_err(storage_err(
                "bot_wait_count_failed",
                "failed to count pending waits for bot",
            ))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    pub fn count_pending_for_session(
        conn: &Connection,
        session_id: &VibexSessionId,
    ) -> VibexResult<usize> {
        let count: i64 = conn
            .query_row_cached(
                "SELECT COUNT(*) FROM bot_waits WHERE session_id = ?1 AND status = 'pending'",
                params![session_id.as_str()],
                |row| row.get(0),
            )
            .map_err(storage_err(
                "bot_wait_count_failed",
                "failed to count pending waits for session",
            ))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    pub fn set_status(
        conn: &Connection,
        wait_id: &BotWaitId,
        status: BotWaitStatus,
    ) -> VibexResult<bool> {
        let now = unix_timestamp_ms();
        let updated = conn
            .execute_cached(
                "UPDATE bot_waits SET status = ?2, updated_at_ms = ?3 WHERE id = ?1",
                params![wait_id.as_str(), enum_to_db(&status)?, now],
            )
            .map_err(storage_err(
                "bot_wait_status_failed",
                "failed to update bot wait status",
            ))?;
        Ok(updated > 0)
    }

    pub fn set_attempt(conn: &Connection, wait_id: &BotWaitId, attempt: u32) -> VibexResult<bool> {
        let now = unix_timestamp_ms();
        let updated = conn
            .execute_cached(
                "UPDATE bot_waits SET attempt = ?2, updated_at_ms = ?3 WHERE id = ?1",
                params![wait_id.as_str(), i64::from(attempt), now],
            )
            .map_err(storage_err(
                "bot_wait_attempt_failed",
                "failed to update bot wait attempt",
            ))?;
        Ok(updated > 0)
    }

    pub fn reschedule_pending_at(
        conn: &Connection,
        wait_id: &BotWaitId,
        due_at_ms: i64,
        updated_at_ms: i64,
    ) -> VibexResult<bool> {
        let updated = conn
            .execute_cached(
                "UPDATE bot_waits SET due_at_ms = ?2, updated_at_ms = ?3 WHERE id = ?1 AND status = 'pending'",
                params![wait_id.as_str(), due_at_ms, updated_at_ms],
            )
            .map_err(storage_err(
                "bot_wait_reschedule_failed",
                "failed to reschedule pending bot wait",
            ))?;
        Ok(updated > 0)
    }

    pub fn update_trigger_and_reschedule_at(
        conn: &Connection,
        wait_id: &BotWaitId,
        trigger: &serde_json::Value,
        due_at_ms: i64,
        updated_at_ms: Option<i64>,
    ) -> VibexResult<bool> {
        let updated = match updated_at_ms {
            Some(ts) => conn.execute_cached(
                "UPDATE bot_waits
                 SET trigger_json = ?2, due_at_ms = ?3, updated_at_ms = ?4
                 WHERE id = ?1 AND status = 'pending'",
                params![wait_id.as_str(), json_to_db(trigger)?, due_at_ms, ts],
            ),
            None => conn.execute_cached(
                "UPDATE bot_waits
                 SET trigger_json = ?2, due_at_ms = ?3
                 WHERE id = ?1 AND status = 'pending'",
                params![wait_id.as_str(), json_to_db(trigger)?, due_at_ms],
            ),
        }
        .map_err(storage_err(
            "bot_wait_trigger_reschedule_failed",
            "failed to update bot wait trigger and due timestamp",
        ))?;
        Ok(updated > 0)
    }

    pub fn set_attempt_trigger_and_reschedule_at(
        conn: &Connection,
        wait_id: &BotWaitId,
        attempt: u32,
        trigger: &serde_json::Value,
        due_at_ms: i64,
        updated_at_ms: i64,
    ) -> VibexResult<bool> {
        let updated = conn
            .execute_cached(
                "UPDATE bot_waits
                 SET attempt = ?2, trigger_json = ?3, due_at_ms = ?4, updated_at_ms = ?5
                 WHERE id = ?1 AND status = 'pending'",
                params![
                    wait_id.as_str(),
                    i64::from(attempt),
                    json_to_db(trigger)?,
                    due_at_ms,
                    updated_at_ms,
                ],
            )
            .map_err(storage_err(
                "bot_wait_attempt_reschedule_failed",
                "failed to update bot wait attempt, trigger, and due timestamp",
            ))?;
        Ok(updated > 0)
    }

    pub fn set_status_and_trigger(
        conn: &Connection,
        wait_id: &BotWaitId,
        status: BotWaitStatus,
        trigger: &serde_json::Value,
    ) -> VibexResult<bool> {
        let now = unix_timestamp_ms();
        let updated = conn
            .execute_cached(
                "UPDATE bot_waits
                 SET status = ?2, trigger_json = ?3, updated_at_ms = ?4
                 WHERE id = ?1 AND status = 'pending'",
                params![
                    wait_id.as_str(),
                    enum_to_db(&status)?,
                    json_to_db(trigger)?,
                    now,
                ],
            )
            .map_err(storage_err(
                "bot_wait_status_trigger_failed",
                "failed to update bot wait status and trigger",
            ))?;
        Ok(updated > 0)
    }

    /// Atomically transitions a single `pending` wait owned by `bot_id` to `canceled`.
    /// Returns `Some(wait)` when the row transitioned from `pending`, or `None` if it was
    /// already non-pending or did not belong to `bot_id`.
    pub fn cancel_pending_by_id(
        conn: &Connection,
        bot_id: &BotId,
        wait_id: &BotWaitId,
    ) -> VibexResult<Option<BotWait>> {
        let now = unix_timestamp_ms();
        conn.query_row_cached(
            "UPDATE bot_waits
             SET status = 'canceled', updated_at_ms = ?3
             WHERE id = ?1
               AND bot_id = ?2
               AND status = 'pending'
             RETURNING *",
            params![wait_id.as_str(), bot_id.as_str(), now],
            map_bot_wait_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_wait_cancel_failed",
            "failed to cancel pending bot wait",
        ))
    }

    /// Atomically cancels all `pending` waits owned by `bot_id` and associated with `item_id`.
    /// Returns the canceled wait records ordered by `due_at_ms ASC`.
    pub fn cancel_pending_for_item(
        conn: &Connection,
        bot_id: &BotId,
        item_id: &BotItemId,
    ) -> VibexResult<Vec<BotWait>> {
        let now = unix_timestamp_ms();
        let mut stmt = conn
            .prepare_cached(
                "UPDATE bot_waits
                 SET status = 'canceled', updated_at_ms = ?3
                 WHERE bot_id = ?1
                   AND item_id = ?2
                   AND status = 'pending'
                 RETURNING *",
            )
            .map_err(storage_err(
                "bot_wait_cancel_for_item_failed",
                "failed to prepare cancel pending waits for item",
            ))?;
        let rows = stmt
            .query_map(
                params![bot_id.as_str(), item_id.as_str(), now],
                map_bot_wait_row,
            )
            .map_err(storage_err(
                "bot_wait_cancel_for_item_failed",
                "failed to cancel pending waits for item",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_wait_cancel_for_item_failed",
                "failed to map canceled bot wait row",
            ))?);
        }
        out.sort_by_key(|wait| wait.due_at_ms);
        Ok(out)
    }
}

pub struct BotInboxMarkRepository;

impl BotInboxMarkRepository {
    pub fn upsert(
        conn: &Connection,
        target_kind: &str,
        target_id: &str,
        state: BotInboxMarkState,
    ) -> VibexResult<BotInboxMark> {
        let now = unix_timestamp_ms();
        conn.execute_cached(
            "INSERT INTO bot_inbox_marks (target_kind, target_id, state, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(target_kind, target_id) DO UPDATE SET
                state = excluded.state,
                updated_at_ms = excluded.updated_at_ms",
            params![target_kind, target_id, enum_to_db(&state)?, now],
        )
        .map_err(storage_err(
            "bot_inbox_mark_failed",
            "failed to upsert bot inbox mark",
        ))?;
        Ok(BotInboxMark {
            target_kind: target_kind.to_string(),
            target_id: target_id.to_string(),
            state,
            updated_at_ms: now,
        })
    }

    pub fn list_by_kind(conn: &Connection, target_kind: &str) -> VibexResult<Vec<BotInboxMark>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT target_kind, target_id, state, updated_at_ms FROM bot_inbox_marks WHERE target_kind = ?1",
            )
            .map_err(storage_err(
                "bot_inbox_mark_list_failed",
                "failed to prepare bot inbox marks",
            ))?;
        let rows = stmt
            .query_map(params![target_kind], |row| {
                Ok(BotInboxMark {
                    target_kind: row.get(0)?,
                    target_id: row.get(1)?,
                    state: enum_from_db_sql(row.get(2)?)?,
                    updated_at_ms: row.get(3)?,
                })
            })
            .map_err(storage_err(
                "bot_inbox_mark_list_failed",
                "failed to query bot inbox marks",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_inbox_mark_list_failed",
                "failed to map bot inbox mark",
            ))?);
        }
        Ok(out)
    }

    pub fn delete_for_bot_items(conn: &Connection, bot_id: &BotId) -> VibexResult<usize> {
        let deleted = conn
            .execute_cached(
                "DELETE FROM bot_inbox_marks
                 WHERE target_id IN (SELECT 'item:' || id FROM bot_items WHERE bot_id = ?1)",
                params![bot_id.as_str()],
            )
            .map_err(storage_err(
                "bot_inbox_mark_delete_failed",
                "failed to delete bot inbox marks",
            ))?;
        Ok(deleted)
    }
}

/// Update the wake mode and collaboration kind of an existing delegation row.
pub fn set_delegation_wake_policy(
    conn: &Connection,
    delegation_id: &AgentDelegationId,
    wake_mode: DelegationWakeMode,
    collaboration_kind: DelegationCollaborationKind,
) -> VibexResult<()> {
    conn.execute_cached(
        "UPDATE agent_delegations SET wake_mode = ?2, collaboration_kind = ?3 WHERE delegation_id = ?1",
        params![
            delegation_id.as_str(),
            enum_to_db(&wake_mode)?,
            enum_to_db(&collaboration_kind)?,
        ],
    )
    .map_err(storage_err(
        "delegation_wake_update_failed",
        "failed to update delegation wake policy",
    ))?;
    Ok(())
}

/// Attach or detach a Bot target on an IM channel binding.
pub fn set_im_binding_target_bot(
    conn: &Connection,
    binding_id: &ImBindingId,
    target_bot_id: Option<&BotId>,
) -> VibexResult<()> {
    let now = unix_timestamp_ms();
    conn.execute_cached(
        "UPDATE im_bindings SET target_bot_id = ?2, updated_at_ms = ?3 WHERE binding_id = ?1",
        params![binding_id.as_str(), target_bot_id.map(BotId::as_str), now],
    )
    .map_err(storage_err(
        "im_binding_target_bot_failed",
        "failed to update IM binding target bot",
    ))?;
    Ok(())
}

/// Detach a deleted Bot from all IM channel bindings pointing at it.
pub fn clear_im_bindings_for_bot(conn: &Connection, bot_id: &BotId) -> VibexResult<usize> {
    let now = unix_timestamp_ms();
    let updated = conn
        .execute_cached(
            "UPDATE im_bindings SET target_bot_id = NULL, updated_at_ms = ?2 WHERE target_bot_id = ?1",
            params![bot_id.as_str(), now],
        )
        .map_err(storage_err(
            "im_binding_clear_bot_failed",
            "failed to clear deleted bot from IM bindings",
        ))?;
    Ok(updated)
}

/// Persist the target payload (`FreshWorkspaceSession` or `BotRoutine`) for a scheduled task.
pub fn set_scheduled_task_target(
    conn: &Connection,
    task_id: &ScheduledTaskId,
    target: &ScheduledTaskTarget,
) -> VibexResult<()> {
    let now = unix_timestamp_ms();
    conn.execute_cached(
        "UPDATE scheduled_tasks SET target_json = ?2, updated_at_ms = ?3 WHERE scheduled_task_id = ?1",
        params![task_id.as_str(), json_to_db(target)?, now],
    )
    .map_err(storage_err(
        "scheduled_task_target_failed",
        "failed to update scheduled task target",
    ))?;
    Ok(())
}

/// Load the `ScheduledTaskTarget` for a task (defaults to `FreshWorkspaceSession`).
pub fn get_scheduled_task_target(
    conn: &Connection,
    task_id: &ScheduledTaskId,
) -> VibexResult<ScheduledTaskTarget> {
    let raw: Option<String> = conn
        .query_row_cached(
            "SELECT target_json FROM scheduled_tasks WHERE scheduled_task_id = ?1",
            params![task_id.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage_err(
            "scheduled_task_target_get_failed",
            "failed to query scheduled task target",
        ))?
        .flatten();
    match raw {
        Some(json) => serde_json::from_str(&json).map_err(|err| {
            VibexError::storage(
                "scheduled_task_target_corrupt",
                format!("invalid scheduled task target JSON: {err}"),
            )
        }),
        None => Ok(ScheduledTaskTarget::FreshWorkspaceSession),
    }
}

/// Load all active/paused scheduled tasks targeting a specific Bot as a Routine.
pub fn list_scheduled_tasks_for_bot(
    conn: &Connection,
    bot_id: &BotId,
) -> VibexResult<Vec<ScheduledTask>> {
    let all = ScheduledTaskRepository::list(
        conn,
        ScheduledTaskListRequest {
            workspace_id: None,
            status: None,
            include_deleted: false,
            limit: Some(500),
        },
    )?;
    Ok(all
        .into_iter()
        .filter(|task| {
            matches!(
                &task.target,
                ScheduledTaskTarget::BotRoutine { bot_id: target_bot_id, .. }
                    if target_bot_id == bot_id
            )
        })
        .collect())
}

/// Load every active (non-deleted) scheduled task targeting any Bot as a Routine
/// without an arbitrary row-count cap, used by session-deletion lifecycle cleanup.
pub fn list_all_active_bot_routines(conn: &Connection) -> VibexResult<Vec<ScheduledTask>> {
    let active = enum_to_db(&ScheduledTaskStatus::Active)?;
    let mut stmt = conn
        .prepare_cached(
            "
            SELECT scheduled_task_id, title, prompt, project_id, workspace_id,
                workspace_root, workspace_mode, provider_kind, provider_profile_id,
                schedule_json, status, safety_json, next_run_at_ms, created_at_ms,
                updated_at_ms, deleted_at_ms, target_json
            FROM scheduled_tasks
            WHERE status = ?1
              AND deleted_at_ms IS NULL
              AND target_json IS NOT NULL
            ORDER BY updated_at_ms DESC, created_at_ms DESC
            ",
        )
        .map_err(storage_err(
            "scheduled_task_list_failed",
            "failed to prepare active bot routines query",
        ))?;
    let rows = stmt
        .query_map(params![active], map_scheduled_task)
        .map_err(storage_err(
            "scheduled_task_list_failed",
            "failed to query active bot routines",
        ))?;
    let all = collect_rows(
        rows,
        "scheduled_task_decode_failed",
        "failed to decode active bot routine row",
    )?;
    Ok(all
        .into_iter()
        .filter(|task| matches!(&task.target, ScheduledTaskTarget::BotRoutine { .. }))
        .collect())
}

/// Collects summaries of all non-terminal delegated workers parented under a
/// Bot's non-standby sessions, shared between interactive turns and scheduled
/// routine prompt assembly.
pub fn collect_bot_active_workers(
    conn: &Connection,
    bot: &BotRecord,
    open_items: &[BotItem],
) -> VibexResult<Vec<BotWorkerSummary>> {
    let links = BotSessionRepository::list_by_bot(conn, &bot.id)?;
    let mut workers = Vec::new();
    for link in links {
        if link.kind == BotSessionKind::StandbyTopic {
            continue;
        }
        if SessionRepository::get(conn, &link.session_id)?.is_none() {
            continue;
        }
        let delegations = AgentDelegationRepository::list_for_parent(conn, &link.session_id)?;
        for delegation in delegations {
            if delegation.phase().is_terminal() {
                continue;
            }
            let matched_item = open_items
                .iter()
                .find(|item| item.linked_delegation_ids.contains(&delegation.id));
            let child_session = delegation
                .child_session_id
                .as_ref()
                .and_then(|sid| SessionRepository::get(conn, sid).ok().flatten());
            let pending_perms = delegation
                .child_session_id
                .as_ref()
                .and_then(|sid| PermissionRepository::pending_for_session(conn, sid).ok())
                .map(|v| !v.is_empty())
                .unwrap_or(false);
            let human_controlled = delegation
                .child_session_id
                .as_ref()
                .and_then(|sid| SessionControllerRepository::get(conn, sid).ok().flatten())
                .is_some_and(|ctrl| ctrl.human_controlled);
            let needs_attention = pending_perms
                || child_session.as_ref().is_some_and(|s| {
                    matches!(
                        s.state,
                        AgentSessionState::NeedsInput | AgentSessionState::Error
                    )
                });
            workers.push(BotWorkerSummary {
                delegation_id: delegation.id.clone(),
                bot_id: bot.id.clone(),
                parent_session_id: Some(link.session_id.clone()),
                item_id: matched_item.map(|i| i.id.clone()),
                item_number: matched_item.map(|i| i.number),
                child_session_id: delegation.child_session_id.clone(),
                project_id: child_session.as_ref().map(|s| s.project_id.clone()),
                workspace_id: child_session.as_ref().map(|s| s.workspace_id.clone()),
                title: delegation.title.clone(),
                status: delegation.phase().as_str().to_string(),
                needs_attention,
                human_controlled,
                updated_at_ms: delegation.updated_at_ms,
            });
        }
    }
    Ok(workers)
}

fn collect_allowed_workspace_repo_map(
    conn: &Connection,
    bot: &BotRecord,
) -> VibexResult<HashMap<String, (ProjectId, WorkspaceId)>> {
    let mut map = HashMap::new();
    if bot.allowed_project_ids.is_empty() {
        return Ok(map);
    }
    let allowed: HashSet<&ProjectId> = bot.allowed_project_ids.iter().collect();
    for (project, ws) in WorkspaceRepository::list(conn)? {
        if ws.id == bot.home_workspace_id || !allowed.contains(&project.id) {
            continue;
        }
        if let Some(wb) = ForgeRepository::get_workspace_binding(conn, &ws.id)? {
            let normalized = wb.repo.repo_key().trim().to_ascii_lowercase();
            map.entry(normalized).or_insert((project.id, ws.id));
        }
    }
    Ok(map)
}

fn resolve_bot_forge_repo_access_with_map(
    conn: &Connection,
    bot: &BotRecord,
    normalized_key: &str,
    workspace_repos: &HashMap<String, (ProjectId, WorkspaceId)>,
) -> VibexResult<EffectiveBotRepoAccess> {
    let (mut matched_project_id, mut matched_workspace_id) = workspace_repos
        .get(normalized_key)
        .map(|(pid, wid)| (Some(pid.clone()), Some(wid.clone())))
        .unwrap_or((None, None));

    let steward = ForgeStewardRepository::get_steward_binding(conn, normalized_key)?;
    let is_primary_steward = steward.as_ref().is_some_and(|s| s.bot_id == bot.id);
    let steward_enabled = is_primary_steward && steward.as_ref().is_some_and(|s| s.enabled);

    if is_primary_steward
        && let Some(ref s) = steward
        && matched_project_id.is_none()
        && let Some(ref pid) = s.primary_project_id
        && bot.allowed_project_ids.contains(pid)
    {
        matched_project_id = Some(pid.clone());
        matched_workspace_id = s.primary_workspace_id.clone();
    }

    let has_local_project_access = matched_project_id.is_some();
    let explicit_grant = ForgeStewardRepository::get_bot_repo_grant(conn, &bot.id, normalized_key)?;

    let access_level = if let Some(grant) = explicit_grant {
        grant.access_level
    } else if steward_enabled {
        ForgeRepoAccessLevel::PolicyAutoWrite
    } else if is_primary_steward {
        // Pausing a bound Steward halts automated background runs while preserving
        // approval-gated on-demand write assistance instead of downgrading to ReadOnly.
        ForgeRepoAccessLevel::AskToWrite
    } else if has_local_project_access {
        ForgeRepoAccessLevel::ReadOnly
    } else {
        ForgeRepoAccessLevel::None
    };

    Ok(EffectiveBotRepoAccess {
        bot_id: bot.id.clone(),
        repo_key: normalized_key.to_string(),
        access_level,
        is_primary_steward,
        steward_enabled,
        has_local_project_access,
        primary_project_id: matched_project_id,
        primary_workspace_id: matched_workspace_id,
    })
}

/// Resolves a Bot's effective Forge repository access across L1
/// (`allowed_project_ids`), L2 (`forge_bot_repo_grants`), and L3
/// (`forge_repo_steward_bindings`).
pub fn resolve_bot_forge_repo_access(
    conn: &Connection,
    bot: &BotRecord,
    repo_key: &str,
) -> VibexResult<EffectiveBotRepoAccess> {
    let normalized_key = repo_key.trim().to_ascii_lowercase();
    let workspace_repos = collect_allowed_workspace_repo_map(conn, bot)?;
    resolve_bot_forge_repo_access_with_map(conn, bot, &normalized_key, &workspace_repos)
}

/// Lists all Forge repositories a Bot has at least `ReadOnly` effective access
/// to across L1/L2/L3, shared between `ForgeService` and scheduled routine
/// prompt assembly.
pub fn list_bot_accessible_forge_repos(
    conn: &Connection,
    bot: &BotRecord,
) -> VibexResult<Vec<EffectiveBotRepoAccess>> {
    let workspace_repos = collect_allowed_workspace_repo_map(conn, bot)?;
    let mut candidate_keys: HashSet<String> = workspace_repos.keys().cloned().collect();
    for grant in ForgeStewardRepository::list_bot_repo_grants(conn, Some(&bot.id))? {
        candidate_keys.insert(grant.repo_key.trim().to_ascii_lowercase());
    }
    for steward in ForgeStewardRepository::list_stewards_for_bot(conn, &bot.id)? {
        candidate_keys.insert(steward.repo_key.trim().to_ascii_lowercase());
    }

    let mut sorted: Vec<String> = candidate_keys.into_iter().collect();
    sorted.sort();

    let mut out = Vec::new();
    for normalized_key in sorted {
        let effective =
            resolve_bot_forge_repo_access_with_map(conn, bot, &normalized_key, &workspace_repos)?;
        if effective.access_level.can_read() {
            out.push(effective);
        }
    }
    Ok(out)
}

/// Persistence for multi-Bot collaboration rooms (`P3-T02`).
pub struct BotRoomRepository;

impl BotRoomRepository {
    pub fn insert(conn: &Connection, room: &BotRoomRecord) -> VibexResult<()> {
        let member_refs_json = if room.member_refs.is_empty() {
            None
        } else {
            Some(json_to_db(&room.member_refs)?)
        };
        conn.execute_cached(
            "INSERT INTO bot_rooms (
                id, group_id, title, member_bot_ids_json, member_refs_json, lead_bot_id,
                reply_mode, last_addressed_bot_id, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                room.id,
                room.group_id.as_ref().map(SessionGroupId::as_str),
                room.title,
                json_to_db(&room.member_bot_ids)?,
                member_refs_json,
                room.lead_bot_id.as_str(),
                enum_to_db(&room.reply_mode)?,
                room.last_addressed_bot_id.as_ref().map(BotId::as_str),
                room.created_at_ms,
                room.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "bot_room_insert_failed",
            "failed to insert bot room",
        ))?;
        Ok(())
    }

    pub fn get(conn: &Connection, room_id: &str) -> VibexResult<Option<BotRoomRecord>> {
        conn.query_row_cached(
            "SELECT id, group_id, title, member_bot_ids_json, member_refs_json, lead_bot_id,
                    reply_mode, last_addressed_bot_id, created_at_ms, updated_at_ms
             FROM bot_rooms WHERE id = ?1",
            params![room_id],
            Self::map_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_room_get_failed",
            "failed to load bot room",
        ))
    }

    pub fn list(conn: &Connection) -> VibexResult<Vec<BotRoomRecord>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, group_id, title, member_bot_ids_json, member_refs_json, lead_bot_id,
                        reply_mode, last_addressed_bot_id, created_at_ms, updated_at_ms
                 FROM bot_rooms ORDER BY updated_at_ms DESC, id ASC",
            )
            .map_err(storage_err(
                "bot_room_list_failed",
                "failed to prepare bot rooms query",
            ))?;
        let rows = stmt.query_map([], Self::map_row).map_err(storage_err(
            "bot_room_list_failed",
            "failed to query bot rooms",
        ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_room_list_failed",
                "failed to map bot room row",
            ))?);
        }
        Ok(out)
    }

    pub fn update(
        conn: &Connection,
        room_id: &str,
        title: Option<&str>,
        member_bot_ids: Option<&[BotId]>,
        lead_bot_id: Option<&BotId>,
        reply_mode: Option<BotRoomReplyMode>,
    ) -> VibexResult<BotRoomRecord> {
        Self::update_with_refs(
            conn,
            room_id,
            title,
            member_bot_ids,
            None,
            lead_bot_id,
            reply_mode,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_with_refs(
        conn: &Connection,
        room_id: &str,
        title: Option<&str>,
        member_bot_ids: Option<&[BotId]>,
        member_refs: Option<&[vibex_core::QualifiedBotRef]>,
        lead_bot_id: Option<&BotId>,
        reply_mode: Option<BotRoomReplyMode>,
    ) -> VibexResult<BotRoomRecord> {
        let mut current = Self::get(conn, room_id)?.ok_or_else(|| {
            VibexError::validation(
                "bot_room_not_found",
                format!("bot room not found: {room_id}"),
            )
        })?;
        if let Some(next_title) = title {
            let trimmed = next_title.trim();
            if !trimmed.is_empty() {
                current.title = trimmed.to_string();
            }
        }
        if let Some(next_refs) = member_refs {
            if next_refs.is_empty() {
                return Err(VibexError::validation(
                    "bot_room_empty_members",
                    "bot room must contain at least one member bot",
                ));
            }
            current.member_refs = next_refs.to_vec();
            let mut ids = Vec::new();
            for member_ref in next_refs {
                if !ids.contains(&member_ref.bot_id) {
                    ids.push(member_ref.bot_id.clone());
                }
            }
            current.member_bot_ids = ids;
        } else if let Some(next_members) = member_bot_ids {
            if next_members.is_empty() {
                return Err(VibexError::validation(
                    "bot_room_empty_members",
                    "bot room must contain at least one member bot",
                ));
            }
            current.member_bot_ids = next_members.to_vec();
            if !current.member_refs.is_empty() {
                // Keep existing remote refs and reconcile local refs with `next_members`.
                let mut reconciled: Vec<vibex_core::QualifiedBotRef> = current
                    .member_refs
                    .iter()
                    .filter(|r| r.is_remote() && next_members.contains(&r.bot_id))
                    .cloned()
                    .collect();
                for bot_id in next_members {
                    if !reconciled.iter().any(|r| &r.bot_id == bot_id) {
                        reconciled.push(vibex_core::QualifiedBotRef::local(bot_id.clone()));
                    }
                }
                current.member_refs = reconciled;
            }
        }
        if !current.member_bot_ids.contains(&current.lead_bot_id) {
            current.lead_bot_id = current.member_bot_ids[0].clone();
        }
        if let Some(last) = &current.last_addressed_bot_id
            && !current.member_bot_ids.contains(last)
        {
            current.last_addressed_bot_id = None;
        }
        if let Some(next_lead) = lead_bot_id
            && current.member_bot_ids.contains(next_lead)
        {
            current.lead_bot_id = next_lead.clone();
        }
        if let Some(next_mode) = reply_mode {
            current.reply_mode = next_mode;
        }
        current.updated_at_ms = unix_timestamp_ms();
        let member_refs_json = if current.member_refs.is_empty() {
            None
        } else {
            Some(json_to_db(&current.member_refs)?)
        };
        conn.execute_cached(
            "UPDATE bot_rooms
             SET title = ?2, member_bot_ids_json = ?3, member_refs_json = ?4, lead_bot_id = ?5,
                 reply_mode = ?6, last_addressed_bot_id = ?7, updated_at_ms = ?8
             WHERE id = ?1",
            params![
                room_id,
                current.title,
                json_to_db(&current.member_bot_ids)?,
                member_refs_json,
                current.lead_bot_id.as_str(),
                enum_to_db(&current.reply_mode)?,
                current.last_addressed_bot_id.as_ref().map(BotId::as_str),
                current.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "bot_room_update_failed",
            "failed to update bot room",
        ))?;
        Ok(current)
    }

    pub fn update_last_addressed(
        conn: &Connection,
        room_id: &str,
        bot_id: Option<&BotId>,
    ) -> VibexResult<BotRoomRecord> {
        let now = unix_timestamp_ms();
        let changed = conn
            .execute_cached(
                "UPDATE bot_rooms SET last_addressed_bot_id = ?2, updated_at_ms = ?3 WHERE id = ?1",
                params![room_id, bot_id.map(BotId::as_str), now],
            )
            .map_err(storage_err(
                "bot_room_update_failed",
                "failed to update bot room last_addressed_bot_id",
            ))?;
        if changed == 0 {
            return Err(VibexError::validation(
                "bot_room_not_found",
                format!("bot room not found: {room_id}"),
            ));
        }
        Self::get(conn, room_id)?.ok_or_else(|| {
            VibexError::validation(
                "bot_room_not_found",
                format!("bot room not found: {room_id}"),
            )
        })
    }

    pub fn delete(conn: &Connection, room_id: &str) -> VibexResult<()> {
        conn.execute_cached("DELETE FROM bot_rooms WHERE id = ?1", params![room_id])
            .map_err(storage_err(
                "bot_room_delete_failed",
                "failed to delete bot room",
            ))?;
        Ok(())
    }

    /// Removes `bot_id` from all rooms it belongs to, deleting any room that
    /// becomes empty and rotating `lead_bot_id` / `last_addressed_bot_id` otherwise.
    pub fn detach_bot_from_all_rooms(conn: &Connection, bot_id: &BotId) -> VibexResult<usize> {
        let rooms = Self::list(conn)?;
        let mut affected = 0usize;
        for room in rooms {
            if !room.member_bot_ids.contains(bot_id) {
                continue;
            }
            affected += 1;
            let remaining: Vec<BotId> = room
                .member_bot_ids
                .into_iter()
                .filter(|id| id != bot_id)
                .collect();
            let remaining_refs: Vec<vibex_core::QualifiedBotRef> = room
                .member_refs
                .into_iter()
                .filter(|r| !(r.is_local() && &r.bot_id == bot_id))
                .collect();
            if remaining.is_empty() && remaining_refs.is_empty() {
                Self::delete(conn, &room.id)?;
            } else {
                let next_lead = if &room.lead_bot_id == bot_id {
                    remaining
                        .first()
                        .or_else(|| remaining_refs.first().map(|r| &r.bot_id))
                } else {
                    None
                };
                if !remaining_refs.is_empty() {
                    Self::update_with_refs(
                        conn,
                        &room.id,
                        None,
                        None,
                        Some(&remaining_refs),
                        next_lead,
                        None,
                    )?;
                } else {
                    Self::update(conn, &room.id, None, Some(&remaining), next_lead, None)?;
                }
            }
        }
        Ok(affected)
    }

    fn map_row(row: &Row<'_>) -> rusqlite::Result<BotRoomRecord> {
        let member_refs_raw: Option<String> = row.get(4)?;
        let member_refs: Vec<vibex_core::QualifiedBotRef> = match member_refs_raw {
            Some(raw) if !raw.trim().is_empty() => json_from_db_sql(raw)?,
            _ => Vec::new(),
        };
        let reply_mode: BotRoomReplyMode = enum_from_db_sql(row.get(6)?)?;
        Ok(BotRoomRecord {
            id: row.get(0)?,
            group_id: parse_optional_id_sql(row.get(1)?, SessionGroupId::parse)?,
            title: row.get(2)?,
            member_bot_ids: json_from_db_sql(row.get(3)?)?,
            member_refs,
            lead_bot_id: parse_id_sql(row.get(5)?, BotId::parse)?,
            reply_mode,
            last_addressed_bot_id: parse_optional_id_sql(row.get(7)?, BotId::parse)?,
            created_at_ms: row.get(8)?,
            updated_at_ms: row.get(9)?,
        })
    }
}

/// Persistence for messages exchanged inside a multi-Bot room.
pub struct BotRoomMessageRepository;

impl BotRoomMessageRepository {
    pub fn insert(conn: &Connection, message: &BotRoomMessage) -> VibexResult<()> {
        conn.execute_cached(
            "INSERT INTO bot_room_messages (
                id, room_id, sender_kind, sender_bot_id, sender_instance_id, sender_label,
                text, routed_bot_ids_json, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                message.id,
                message.room_id,
                enum_to_db(&message.sender_kind)?,
                message.sender_bot_id.as_ref().map(BotId::as_str),
                message.sender_instance_id.as_deref(),
                message.sender_label,
                message.text,
                json_to_db(&message.routed_bot_ids)?,
                message.created_at_ms,
            ],
        )
        .map_err(storage_err(
            "bot_room_message_insert_failed",
            "failed to insert bot room message",
        ))?;
        let _ = conn.execute_cached(
            "UPDATE bot_rooms SET updated_at_ms = MAX(updated_at_ms, ?2) WHERE id = ?1",
            params![message.room_id, message.created_at_ms],
        );
        Ok(())
    }

    pub fn list_by_room(
        conn: &Connection,
        room_id: &str,
        limit: Option<usize>,
    ) -> VibexResult<Vec<BotRoomMessage>> {
        let cap = limit.unwrap_or(200).clamp(1, 1000) as i64;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, room_id, sender_kind, sender_bot_id, sender_instance_id, sender_label,
                        text, routed_bot_ids_json, created_at_ms
                 FROM (
                     SELECT id, room_id, sender_kind, sender_bot_id, sender_instance_id, sender_label,
                            text, routed_bot_ids_json, created_at_ms
                     FROM bot_room_messages
                     WHERE room_id = ?1
                     ORDER BY created_at_ms DESC, id DESC
                     LIMIT ?2
                 )
                 ORDER BY created_at_ms ASC, id ASC",
            )
            .map_err(storage_err(
                "bot_room_message_list_failed",
                "failed to prepare bot room messages query",
            ))?;
        let rows = stmt
            .query_map(params![room_id, cap], Self::map_row)
            .map_err(storage_err(
                "bot_room_message_list_failed",
                "failed to query bot room messages",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_room_message_list_failed",
                "failed to map bot room message row",
            ))?);
        }
        Ok(out)
    }

    fn map_row(row: &Row<'_>) -> rusqlite::Result<BotRoomMessage> {
        let sender_kind: BotRoomSenderKind = enum_from_db_sql(row.get(2)?)?;
        Ok(BotRoomMessage {
            id: row.get(0)?,
            room_id: row.get(1)?,
            sender_kind,
            sender_bot_id: parse_optional_id_sql(row.get(3)?, BotId::parse)?,
            sender_instance_id: row.get(4)?,
            sender_label: row.get(5)?,
            text: row.get(6)?,
            routed_bot_ids: json_from_db_sql(row.get(7)?)?,
            created_at_ms: row.get(8)?,
        })
    }
}

pub struct BotManagedSessionRepository;

impl BotManagedSessionRepository {
    pub fn upsert(conn: &Connection, record: &BotManagedSessionRecord) -> VibexResult<()> {
        let origin = enum_to_db(&record.origin)?;
        let state = enum_to_db(&record.state)?;
        conn.execute_cached(
            "INSERT INTO bot_managed_sessions (
                bot_id, session_id, project_id, workspace_id, origin, state,
                keep_open, item_id, note, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(bot_id, session_id) DO UPDATE SET
                project_id = excluded.project_id,
                workspace_id = excluded.workspace_id,
                origin = excluded.origin,
                state = excluded.state,
                keep_open = excluded.keep_open,
                item_id = COALESCE(excluded.item_id, bot_managed_sessions.item_id),
                note = COALESCE(excluded.note, bot_managed_sessions.note),
                updated_at_ms = excluded.updated_at_ms",
            params![
                record.bot_id.as_str(),
                record.session_id.as_str(),
                record.project_id.as_str(),
                record.workspace_id.as_str(),
                origin,
                state,
                i64::from(record.keep_open),
                record.item_id.as_ref().map(BotItemId::as_str),
                record.note.as_deref(),
                record.created_at_ms,
                record.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "bot_managed_session_upsert_failed",
            "failed to persist bot managed session custody",
        ))?;
        Ok(())
    }

    pub fn get(
        conn: &Connection,
        bot_id: &BotId,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<BotManagedSessionRecord>> {
        conn.query_row_cached(
            "SELECT bot_id, session_id, project_id, workspace_id, origin, state,
                    keep_open, item_id, note, created_at_ms, updated_at_ms
             FROM bot_managed_sessions
             WHERE bot_id = ?1 AND session_id = ?2",
            params![bot_id.as_str(), session_id.as_str()],
            Self::map_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_managed_session_get_failed",
            "failed to read bot managed session custody",
        ))
    }

    /// Returns the active (`controlled` or `paused_by_human`) custody record
    /// for a project session, preferring `controlled` over `paused_by_human`.
    pub fn active_for_session(
        conn: &Connection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<BotManagedSessionRecord>> {
        conn.query_row_cached(
            "SELECT bot_id, session_id, project_id, workspace_id, origin, state,
                    keep_open, item_id, note, created_at_ms, updated_at_ms
             FROM bot_managed_sessions
             WHERE session_id = ?1 AND state IN ('controlled', 'paused_by_human')
             ORDER BY CASE state WHEN 'controlled' THEN 0 ELSE 1 END, updated_at_ms DESC
             LIMIT 1",
            params![session_id.as_str()],
            Self::map_row,
        )
        .optional()
        .map_err(storage_err(
            "bot_managed_session_active_lookup_failed",
            "failed to query active bot custody for session",
        ))
    }

    pub fn list_by_bot(
        conn: &Connection,
        bot_id: &BotId,
        include_released: bool,
    ) -> VibexResult<Vec<BotManagedSessionRecord>> {
        let sql = if include_released {
            "SELECT bot_id, session_id, project_id, workspace_id, origin, state,
                    keep_open, item_id, note, created_at_ms, updated_at_ms
             FROM bot_managed_sessions
             WHERE bot_id = ?1
             ORDER BY updated_at_ms DESC, session_id ASC"
        } else {
            "SELECT bot_id, session_id, project_id, workspace_id, origin, state,
                    keep_open, item_id, note, created_at_ms, updated_at_ms
             FROM bot_managed_sessions
             WHERE bot_id = ?1 AND state != 'released'
             ORDER BY updated_at_ms DESC, session_id ASC"
        };
        let mut stmt = conn.prepare_cached(sql).map_err(storage_err(
            "bot_managed_session_list_failed",
            "failed to prepare bot managed session query",
        ))?;
        let rows = stmt
            .query_map(params![bot_id.as_str()], Self::map_row)
            .map_err(storage_err(
                "bot_managed_session_list_failed",
                "failed to query bot managed sessions",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_managed_session_row_failed",
                "failed to decode bot managed session row",
            ))?);
        }
        Ok(out)
    }

    pub fn list_all(
        conn: &Connection,
        include_released: bool,
    ) -> VibexResult<Vec<BotManagedSessionRecord>> {
        let sql = if include_released {
            "SELECT bot_id, session_id, project_id, workspace_id, origin, state,
                    keep_open, item_id, note, created_at_ms, updated_at_ms
             FROM bot_managed_sessions
             ORDER BY updated_at_ms DESC, session_id ASC"
        } else {
            "SELECT bot_id, session_id, project_id, workspace_id, origin, state,
                    keep_open, item_id, note, created_at_ms, updated_at_ms
             FROM bot_managed_sessions
             WHERE state != 'released'
             ORDER BY updated_at_ms DESC, session_id ASC"
        };
        let mut stmt = conn.prepare_cached(sql).map_err(storage_err(
            "bot_managed_session_list_failed",
            "failed to prepare all bot managed sessions query",
        ))?;
        let rows = stmt.query_map([], Self::map_row).map_err(storage_err(
            "bot_managed_session_list_failed",
            "failed to query all bot managed sessions",
        ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "bot_managed_session_row_failed",
                "failed to decode bot managed session row",
            ))?);
        }
        Ok(out)
    }

    pub fn set_state(
        conn: &Connection,
        bot_id: &BotId,
        session_id: &VibexSessionId,
        state: BotManagedSessionState,
    ) -> VibexResult<Option<BotManagedSessionRecord>> {
        let state_str = enum_to_db(&state)?;
        let now = unix_timestamp_ms();
        let updated = conn
            .execute_cached(
                "UPDATE bot_managed_sessions
                 SET state = ?3, updated_at_ms = ?4
                 WHERE bot_id = ?1 AND session_id = ?2",
                params![bot_id.as_str(), session_id.as_str(), state_str, now],
            )
            .map_err(storage_err(
                "bot_managed_session_state_update_failed",
                "failed to update bot managed session state",
            ))?;
        if updated == 0 {
            return Ok(None);
        }
        Self::get(conn, bot_id, session_id)
    }

    pub fn set_keep_open(
        conn: &Connection,
        bot_id: &BotId,
        session_id: &VibexSessionId,
        keep_open: bool,
    ) -> VibexResult<Option<BotManagedSessionRecord>> {
        let now = unix_timestamp_ms();
        let updated = conn
            .execute_cached(
                "UPDATE bot_managed_sessions
                 SET keep_open = ?3, updated_at_ms = ?4
                 WHERE bot_id = ?1 AND session_id = ?2",
                params![
                    bot_id.as_str(),
                    session_id.as_str(),
                    i64::from(keep_open),
                    now
                ],
            )
            .map_err(storage_err(
                "bot_managed_session_keep_open_failed",
                "failed to update bot managed session keep_open flag",
            ))?;
        if updated == 0 {
            return Ok(None);
        }
        Self::get(conn, bot_id, session_id)
    }

    /// Releases any other Bot's active custody over `session_id` before
    /// granting control to `new_bot_id` so at most one Bot controls a session.
    pub fn release_other_bots_for_session(
        conn: &Connection,
        session_id: &VibexSessionId,
        keep_bot_id: &BotId,
    ) -> VibexResult<usize> {
        let now = unix_timestamp_ms();
        conn.execute_cached(
            "UPDATE bot_managed_sessions
             SET state = 'released', updated_at_ms = ?3
             WHERE session_id = ?1 AND bot_id != ?2 AND state != 'released'",
            params![session_id.as_str(), keep_bot_id.as_str(), now],
        )
        .map_err(storage_err(
            "bot_managed_session_release_others_failed",
            "failed to release prior bot custody for session",
        ))
    }

    /// Called atomically inside message admission when a human sends input
    /// directly into a project session: pauses active Bot control until the
    /// user explicitly hands control back.
    pub fn pause_for_human_input(
        conn: &Connection,
        session_id: &VibexSessionId,
    ) -> VibexResult<usize> {
        let now = unix_timestamp_ms();
        conn.execute_cached(
            "UPDATE bot_managed_sessions
             SET state = 'paused_by_human', updated_at_ms = ?2
             WHERE session_id = ?1 AND state = 'controlled'",
            params![session_id.as_str(), now],
        )
        .map_err(storage_err(
            "bot_managed_session_human_pause_failed",
            "failed to pause bot custody on human input",
        ))
    }

    pub fn delete(
        conn: &Connection,
        bot_id: &BotId,
        session_id: &VibexSessionId,
    ) -> VibexResult<bool> {
        let deleted = conn
            .execute_cached(
                "DELETE FROM bot_managed_sessions WHERE bot_id = ?1 AND session_id = ?2",
                params![bot_id.as_str(), session_id.as_str()],
            )
            .map_err(storage_err(
                "bot_managed_session_delete_failed",
                "failed to delete bot managed session custody",
            ))?;
        Ok(deleted > 0)
    }

    fn map_row(row: &Row<'_>) -> rusqlite::Result<BotManagedSessionRecord> {
        let origin: BotManagedSessionOrigin = enum_from_db_sql(row.get(4)?)?;
        let state: BotManagedSessionState = enum_from_db_sql(row.get(5)?)?;
        let keep_open: i64 = row.get(6)?;
        Ok(BotManagedSessionRecord {
            bot_id: parse_id_sql(row.get(0)?, BotId::parse)?,
            session_id: parse_id_sql(row.get(1)?, VibexSessionId::parse)?,
            project_id: parse_id_sql(row.get(2)?, ProjectId::parse)?,
            workspace_id: parse_id_sql(row.get(3)?, WorkspaceId::parse)?,
            origin,
            state,
            keep_open: keep_open != 0,
            item_id: parse_optional_id_sql(row.get(7)?, BotItemId::parse)?,
            note: row.get(8)?,
            created_at_ms: row.get(9)?,
            updated_at_ms: row.get(10)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{BotAvatar, BotAvatarColor, BotOutfitId, BotReplyStyle, BotWaitKind};

    fn migrated_conn() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        crate::apply_migrations(&mut conn).unwrap();
        conn
    }

    fn sample_bot(slug: &str) -> BotRecord {
        let now = unix_timestamp_ms();
        BotRecord {
            id: BotId::new(),
            slug: slug.to_string(),
            name: "Engineering Partner".to_string(),
            description: "Delegates code work".to_string(),
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
            template_id: Some(BotTemplateId::EngineeringPartner),
            avatar: BotAvatar {
                kind: vibex_core::BotAvatarKind::default(),
                tile_color: BotAvatarColor::Indigo,
                outfit: Some(BotOutfitId::Headphones),
                revision: 1,
            },
            reply_style: BotReplyStyle::Concise,
            soul: "# Soul\nBe precise.".to_string(),
            soul_sha256: "deadbeef".to_string(),
            paused: false,
            first_look_completed: false,
            default_runtime: None,
            autonomy_preset: BotAutonomyPreset::Cautious,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::DelegateCodeWork,
            allowed_project_ids: vec![ProjectId::new()],
            skill_project_ids: Vec::new(),
            home_workspace_id: WorkspaceId::new(),
            home_session_id: None,
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            peer_link_preset: vibex_core::BotPeerLinkPreset::Off,
            created_at_ms: now,
            updated_at_ms: now,
            archived_at_ms: None,
        }
    }

    #[test]
    fn bot_crud_and_sequential_items_work() {
        let mut conn = migrated_conn();
        let bot = sample_bot("partner-one");
        BotRepository::insert(&conn, &bot).unwrap();

        let loaded = BotRepository::get(&conn, &bot.id).unwrap().unwrap();
        assert_eq!(loaded.slug, "partner-one");

        let item1 = BotItemRepository::create(
            &mut conn,
            &bot.id,
            "Fix retry counter",
            None,
            BotItemStatus::Working,
            None,
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();
        let item2 = BotItemRepository::create(
            &mut conn,
            &bot.id,
            "Review PR #42",
            None,
            BotItemStatus::NeedsYou,
            None,
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();
        assert_eq!(item1.number, 1);
        assert_eq!(item2.number, 2);

        let paused = BotRepository::set_paused(&conn, &bot.id, true).unwrap();
        assert!(paused.paused);

        let mark =
            BotInboxMarkRepository::upsert(&conn, "needs_you", "card-1", BotInboxMarkState::Read)
                .unwrap();
        assert_eq!(mark.state, BotInboxMarkState::Read);

        let bot2 = sample_bot("partner-two");
        BotRepository::insert(&conn, &bot2).unwrap();
        let room = BotRoomRecord {
            id: "room-alpha".to_string(),
            group_id: Some(SessionGroupId::new()),
            title: "Release Desk".to_string(),
            member_bot_ids: vec![bot.id.clone(), bot2.id.clone()],
            member_refs: Vec::new(),
            lead_bot_id: bot.id.clone(),
            reply_mode: BotRoomReplyMode::DefaultBot,
            last_addressed_bot_id: None,
            created_at_ms: unix_timestamp_ms(),
            updated_at_ms: unix_timestamp_ms(),
        };
        BotRoomRepository::insert(&conn, &room).unwrap();
        let updated =
            BotRoomRepository::update_last_addressed(&conn, &room.id, Some(&bot2.id)).unwrap();
        assert_eq!(updated.last_addressed_bot_id, Some(bot2.id.clone()));
        let mode_updated = BotRoomRepository::update(
            &conn,
            &room.id,
            None,
            None,
            None,
            Some(BotRoomReplyMode::MentionsOnly),
        )
        .unwrap();
        assert_eq!(mode_updated.reply_mode, BotRoomReplyMode::MentionsOnly);
        assert_eq!(
            BotRoomRepository::get(&conn, &room.id)
                .unwrap()
                .unwrap()
                .reply_mode,
            BotRoomReplyMode::MentionsOnly
        );
        assert_eq!(BotRoomRepository::list(&conn).unwrap().len(), 1);
        BotRoomRepository::delete(&conn, &room.id).unwrap();
        assert!(BotRoomRepository::get(&conn, &room.id).unwrap().is_none());
    }

    #[test]
    fn list_due_waits_skips_paused_non_quota_waits_and_never_starves_active_bots() {
        let mut conn = migrated_conn();
        let (_project, workspace) = crate::WorkspaceRepository::ensure(
            &conn,
            "~/tmp/vibex-db-wait-starvation-test",
            vibex_core::WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let now = unix_timestamp_ms();
        let session = vibex_core::AgentSession {
            id: VibexSessionId::new(),
            title: "Wait test session".to_string(),
            project_id: workspace.project_id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: vibex_core::AgentId::parse("codex").unwrap(),
            state: vibex_core::AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        crate::TimelineRepository::insert_session_and_append_many(&mut conn, &session, &[])
            .unwrap();

        let mut paused_bot = sample_bot("paused-bot");
        paused_bot.paused = true;
        BotRepository::insert(&conn, &paused_bot).unwrap();

        let active_bot = sample_bot("active-bot");
        BotRepository::insert(&conn, &active_bot).unwrap();

        // Insert 20 overdue CheckBack waits for the paused bot (exceeds LIMIT 16).
        for idx in 0..20 {
            BotWaitRepository::insert(
                &conn,
                &BotWait {
                    id: BotWaitId::new(),
                    bot_id: paused_bot.id.clone(),
                    session_id: session.id.clone(),
                    item_id: None,
                    kind: BotWaitKind::CheckBack,
                    trigger: serde_json::json!({}),
                    prompt: format!("paused wait {idx}"),
                    attempt: 0,
                    max_attempts: 2,
                    due_at_ms: now - 10_000 + idx,
                    status: BotWaitStatus::Pending,
                    created_at_ms: now - 20_000,
                    updated_at_ms: now - 20_000,
                },
            )
            .unwrap();
        }
        // Insert 1 QuotaResume wait for the paused bot and 1 CheckBack wait for the active bot.
        let quota_wait = BotWait {
            id: BotWaitId::new(),
            bot_id: paused_bot.id.clone(),
            session_id: session.id.clone(),
            item_id: None,
            kind: BotWaitKind::QuotaResume,
            trigger: serde_json::json!({}),
            prompt: "resume quota".to_string(),
            attempt: 0,
            max_attempts: 1,
            due_at_ms: now - 1_000,
            status: BotWaitStatus::Pending,
            created_at_ms: now - 2_000,
            updated_at_ms: now - 2_000,
        };
        let active_wait = BotWait {
            id: BotWaitId::new(),
            bot_id: active_bot.id.clone(),
            session_id: session.id.clone(),
            item_id: None,
            kind: BotWaitKind::CheckBack,
            trigger: serde_json::json!({}),
            prompt: "active check back".to_string(),
            attempt: 0,
            max_attempts: 2,
            due_at_ms: now - 500,
            status: BotWaitStatus::Pending,
            created_at_ms: now - 1_000,
            updated_at_ms: now - 1_000,
        };
        BotWaitRepository::insert(&conn, &quota_wait).unwrap();
        BotWaitRepository::insert(&conn, &active_wait).unwrap();

        let due = BotWaitRepository::list_due(&conn, now, 16).unwrap();
        assert_eq!(due.len(), 2);
        assert!(due.iter().any(|w| w.id == quota_wait.id));
        assert!(due.iter().any(|w| w.id == active_wait.id));
    }

    #[test]
    fn cancel_pending_waits_respects_bot_item_and_status_boundaries() {
        let mut conn = migrated_conn();
        let (_project, workspace) = crate::WorkspaceRepository::ensure(
            &conn,
            "~/tmp/vibex-db-wait-cancel-test",
            vibex_core::WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let now = unix_timestamp_ms();
        let session = vibex_core::AgentSession {
            id: VibexSessionId::new(),
            title: "Wait cancel test session".to_string(),
            project_id: workspace.project_id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: vibex_core::AgentId::parse("codex").unwrap(),
            state: vibex_core::AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        crate::TimelineRepository::insert_session_and_append_many(&mut conn, &session, &[])
            .unwrap();

        let bot_a = sample_bot("wait-bot-a");
        let bot_b = sample_bot("wait-bot-b");
        BotRepository::insert(&conn, &bot_a).unwrap();
        BotRepository::insert(&conn, &bot_b).unwrap();

        let item_a1 = BotItemRepository::create(
            &mut conn,
            &bot_a.id,
            "Item A1",
            None,
            BotItemStatus::Waiting,
            Some(session.id.clone()),
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();
        let item_a2 = BotItemRepository::create(
            &mut conn,
            &bot_a.id,
            "Item A2",
            None,
            BotItemStatus::Waiting,
            Some(session.id.clone()),
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();
        let item_b1 = BotItemRepository::create(
            &mut conn,
            &bot_b.id,
            "Item B1",
            None,
            BotItemStatus::Waiting,
            Some(session.id.clone()),
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();

        let make_wait = |bot_id: &BotId,
                         item_id: Option<BotItemId>,
                         kind: BotWaitKind,
                         status: BotWaitStatus,
                         due_offset: i64| BotWait {
            id: BotWaitId::new(),
            bot_id: bot_id.clone(),
            session_id: session.id.clone(),
            item_id,
            kind,
            trigger: serde_json::json!({}),
            prompt: "follow up".to_string(),
            attempt: 0,
            max_attempts: 2,
            due_at_ms: now + due_offset,
            status,
            created_at_ms: now,
            updated_at_ms: now,
        };

        let w_a1_check = make_wait(
            &bot_a.id,
            Some(item_a1.id.clone()),
            BotWaitKind::CheckBack,
            BotWaitStatus::Pending,
            30_000,
        );
        let w_a1_pr = make_wait(
            &bot_a.id,
            Some(item_a1.id.clone()),
            BotWaitKind::WatchPr,
            BotWaitStatus::Pending,
            10_000,
        );
        let w_a1_quota = make_wait(
            &bot_a.id,
            Some(item_a1.id.clone()),
            BotWaitKind::QuotaResume,
            BotWaitStatus::Pending,
            20_000,
        );
        let w_a1_fired = make_wait(
            &bot_a.id,
            Some(item_a1.id.clone()),
            BotWaitKind::CheckBack,
            BotWaitStatus::Fired,
            5_000,
        );
        let w_a2_pending = make_wait(
            &bot_a.id,
            Some(item_a2.id.clone()),
            BotWaitKind::CheckBack,
            BotWaitStatus::Pending,
            40_000,
        );
        let w_a_unlinked = make_wait(
            &bot_a.id,
            None,
            BotWaitKind::CheckBack,
            BotWaitStatus::Pending,
            50_000,
        );
        let w_b1_pending = make_wait(
            &bot_b.id,
            Some(item_b1.id.clone()),
            BotWaitKind::WatchPr,
            BotWaitStatus::Pending,
            60_000,
        );

        for wait in [
            &w_a1_check,
            &w_a1_pr,
            &w_a1_quota,
            &w_a1_fired,
            &w_a2_pending,
            &w_a_unlinked,
            &w_b1_pending,
        ] {
            BotWaitRepository::insert(&conn, wait).unwrap();
        }

        // Wrong bot cannot cancel bot_a's item waits.
        let wrong_bot_canceled =
            BotWaitRepository::cancel_pending_for_item(&conn, &bot_b.id, &item_a1.id).unwrap();
        assert!(wrong_bot_canceled.is_empty());

        // Canceling pending waits for (bot_a, item_a1) cancels all 3 pending kinds ordered by due_at_ms.
        let canceled =
            BotWaitRepository::cancel_pending_for_item(&conn, &bot_a.id, &item_a1.id).unwrap();
        let canceled_ids: Vec<&BotWaitId> = canceled.iter().map(|w| &w.id).collect();
        assert_eq!(
            canceled_ids,
            vec![&w_a1_pr.id, &w_a1_quota.id, &w_a1_check.id]
        );
        assert!(canceled.iter().all(|w| w.status == BotWaitStatus::Canceled));

        // Repeat cancel for the same item is an idempotent no-op.
        let repeat =
            BotWaitRepository::cancel_pending_for_item(&conn, &bot_a.id, &item_a1.id).unwrap();
        assert!(repeat.is_empty());

        // Non-pending wait on item_a1 keeps its original Fired status.
        assert_eq!(
            BotWaitRepository::get(&conn, &w_a1_fired.id)
                .unwrap()
                .unwrap()
                .status,
            BotWaitStatus::Fired
        );
        // Other item, unlinked wait, and other bot wait remain Pending.
        assert_eq!(
            BotWaitRepository::get(&conn, &w_a2_pending.id)
                .unwrap()
                .unwrap()
                .status,
            BotWaitStatus::Pending
        );
        assert_eq!(
            BotWaitRepository::get(&conn, &w_a_unlinked.id)
                .unwrap()
                .unwrap()
                .status,
            BotWaitStatus::Pending
        );
        assert_eq!(
            BotWaitRepository::get(&conn, &w_b1_pending.id)
                .unwrap()
                .unwrap()
                .status,
            BotWaitStatus::Pending
        );

        // cancel_pending_by_id enforces bot ownership and pending status.
        assert!(
            BotWaitRepository::cancel_pending_by_id(&conn, &bot_b.id, &w_a2_pending.id)
                .unwrap()
                .is_none()
        );
        let canceled_one =
            BotWaitRepository::cancel_pending_by_id(&conn, &bot_a.id, &w_a2_pending.id)
                .unwrap()
                .expect("should cancel owned pending wait");
        assert_eq!(canceled_one.status, BotWaitStatus::Canceled);
        assert!(
            BotWaitRepository::cancel_pending_by_id(&conn, &bot_a.id, &w_a2_pending.id)
                .unwrap()
                .is_none(),
            "repeat cancel_pending_by_id must be idempotent"
        );
        assert!(
            BotWaitRepository::cancel_pending_by_id(&conn, &bot_a.id, &w_a1_fired.id)
                .unwrap()
                .is_none(),
            "already-fired wait must not be overwritten"
        );
    }

    #[test]
    fn bot_item_update_persists_origin_session_id() {
        let mut conn = migrated_conn();
        let bot = sample_bot("item-origin-bot");
        BotRepository::insert(&conn, &bot).unwrap();

        let initial_session = VibexSessionId::new();
        let mut item = BotItemRepository::create(
            &mut conn,
            &bot.id,
            "Initial item",
            None,
            BotItemStatus::Planned,
            Some(initial_session.clone()),
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();
        assert_eq!(item.origin_session_id, Some(initial_session));

        let next_session = VibexSessionId::new();
        item.origin_session_id = Some(next_session.clone());
        item.status = BotItemStatus::Working;
        item.updated_at_ms += 10;
        BotItemRepository::update(&conn, &item).unwrap();

        let reloaded = BotItemRepository::get(&conn, &item.id).unwrap().unwrap();
        assert_eq!(reloaded.origin_session_id, Some(next_session));
        assert_eq!(reloaded.status, BotItemStatus::Working);

        // Clearing origin_session_id back to None also persists.
        let mut cleared = reloaded;
        cleared.origin_session_id = None;
        cleared.updated_at_ms += 10;
        BotItemRepository::update(&conn, &cleared).unwrap();

        let reloaded_cleared = BotItemRepository::get(&conn, &item.id).unwrap().unwrap();
        assert_eq!(reloaded_cleared.origin_session_id, None);
    }

    #[test]
    fn bot_item_update_if_status_enforces_atomic_cas_and_bot_ownership() {
        let mut conn = migrated_conn();
        let bot_a = sample_bot("cas-bot-a");
        let bot_b = sample_bot("cas-bot-b");
        BotRepository::insert(&conn, &bot_a).unwrap();
        BotRepository::insert(&conn, &bot_b).unwrap();

        let mut item = BotItemRepository::create(
            &mut conn,
            &bot_a.id,
            "Claimable task",
            Some("queued".to_string()),
            BotItemStatus::Planned,
            None,
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();

        // Wrong bot_id must fail CAS without modifying the row.
        let mut wrong_bot_item = item.clone();
        wrong_bot_item.bot_id = bot_b.id.clone();
        wrong_bot_item.status = BotItemStatus::Working;
        wrong_bot_item.title = "Hijacked".to_string();
        assert!(
            !BotItemRepository::update_if_status(&conn, &wrong_bot_item, BotItemStatus::Planned)
                .unwrap()
        );
        let unchanged = BotItemRepository::get(&conn, &item.id).unwrap().unwrap();
        assert_eq!(unchanged.status, BotItemStatus::Planned);
        assert_eq!(unchanged.title, "Claimable task");

        // Matching expected status succeeds and persists all fields including origin_session_id.
        let worker_session = VibexSessionId::new();
        let delegation_id = AgentDelegationId::new();
        item.status = BotItemStatus::Working;
        item.summary = Some("claimed by worker 1".to_string());
        item.origin_session_id = Some(worker_session.clone());
        item.linked_delegation_ids.push(delegation_id.clone());
        item.updated_at_ms += 10;
        assert!(BotItemRepository::update_if_status(&conn, &item, BotItemStatus::Planned).unwrap());

        let claimed = BotItemRepository::get(&conn, &item.id).unwrap().unwrap();
        assert_eq!(claimed.status, BotItemStatus::Working);
        assert_eq!(claimed.summary.as_deref(), Some("claimed by worker 1"));
        assert_eq!(claimed.origin_session_id, Some(worker_session));
        assert_eq!(claimed.linked_delegation_ids, vec![delegation_id.clone()]);

        // Stale second claim expecting Planned must fail and leave the claimed row untouched.
        let mut stale_claim = claimed.clone();
        stale_claim.title = "Stale overwrite".to_string();
        stale_claim.summary = Some("claimed by worker 2".to_string());
        stale_claim.status = BotItemStatus::Waiting;
        stale_claim.updated_at_ms += 10;
        assert!(
            !BotItemRepository::update_if_status(&conn, &stale_claim, BotItemStatus::Planned)
                .unwrap()
        );

        let after_conflict = BotItemRepository::get(&conn, &item.id).unwrap().unwrap();
        assert_eq!(after_conflict.title, "Claimable task");
        assert_eq!(
            after_conflict.summary.as_deref(),
            Some("claimed by worker 1")
        );
        assert_eq!(after_conflict.status, BotItemStatus::Working);
        assert_eq!(after_conflict.linked_delegation_ids, vec![delegation_id]);
    }

    #[test]
    fn bot_item_get_by_number_and_list_filtered_isolate_bots() {
        let mut conn = migrated_conn();
        let bot_a = sample_bot("list-bot-a");
        let bot_b = sample_bot("list-bot-b");
        BotRepository::insert(&conn, &bot_a).unwrap();
        BotRepository::insert(&conn, &bot_b).unwrap();

        let a1 = BotItemRepository::create(
            &mut conn,
            &bot_a.id,
            "A1 planned",
            None,
            BotItemStatus::Planned,
            None,
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();
        let a2 = BotItemRepository::create(
            &mut conn,
            &bot_a.id,
            "A2 working",
            None,
            BotItemStatus::Working,
            None,
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();
        let a3 = BotItemRepository::create(
            &mut conn,
            &bot_a.id,
            "A3 done",
            None,
            BotItemStatus::Done,
            None,
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();
        let b1 = BotItemRepository::create(
            &mut conn,
            &bot_b.id,
            "B1 planned",
            None,
            BotItemStatus::Planned,
            None,
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();

        assert_eq!(
            BotItemRepository::get_by_number(&conn, &bot_a.id, 1)
                .unwrap()
                .map(|i| i.id),
            Some(a1.id.clone())
        );
        assert_eq!(
            BotItemRepository::get_by_number(&conn, &bot_b.id, 1)
                .unwrap()
                .map(|i| i.id),
            Some(b1.id.clone())
        );
        assert!(
            BotItemRepository::get_by_number(&conn, &bot_b.id, 2)
                .unwrap()
                .is_none()
        );

        let a_planned = BotItemRepository::list_by_bot_filtered(
            &conn,
            &bot_a.id,
            Some(BotItemStatus::Planned),
            50,
        )
        .unwrap();
        assert_eq!(a_planned.len(), 1);
        assert_eq!(a_planned[0].id, a1.id);

        let a_limited = BotItemRepository::list_by_bot_filtered(&conn, &bot_a.id, None, 2).unwrap();
        assert_eq!(a_limited.len(), 2);
        assert!(a_limited.iter().all(|i| i.bot_id == bot_a.id));
        assert!(a_limited.iter().any(|i| i.id == a3.id || i.id == a2.id));
    }

    #[test]
    fn detach_bot_from_all_rooms_updates_lead_and_deletes_empty_rooms() {
        let conn = migrated_conn();
        let bot1 = sample_bot("room-lead");
        let bot2 = sample_bot("room-member");
        BotRepository::insert(&conn, &bot1).unwrap();
        BotRepository::insert(&conn, &bot2).unwrap();

        let now = unix_timestamp_ms();
        BotRoomRepository::insert(
            &conn,
            &BotRoomRecord {
                id: "room-shared".to_string(),
                group_id: None,
                title: "Shared".to_string(),
                member_bot_ids: vec![bot1.id.clone(), bot2.id.clone()],
                member_refs: Vec::new(),
                lead_bot_id: bot1.id.clone(),
                reply_mode: BotRoomReplyMode::DefaultBot,
                last_addressed_bot_id: Some(bot1.id.clone()),
                created_at_ms: now,
                updated_at_ms: now,
            },
        )
        .unwrap();
        BotRoomRepository::insert(
            &conn,
            &BotRoomRecord {
                id: "room-solo".to_string(),
                group_id: None,
                title: "Solo".to_string(),
                member_bot_ids: vec![bot1.id.clone()],
                member_refs: Vec::new(),
                lead_bot_id: bot1.id.clone(),
                reply_mode: BotRoomReplyMode::DefaultBot,
                last_addressed_bot_id: None,
                created_at_ms: now,
                updated_at_ms: now,
            },
        )
        .unwrap();

        let affected = BotRoomRepository::detach_bot_from_all_rooms(&conn, &bot1.id).unwrap();
        assert_eq!(affected, 2);

        let shared = BotRoomRepository::get(&conn, "room-shared")
            .unwrap()
            .expect("shared room preserved");
        assert_eq!(shared.member_bot_ids, vec![bot2.id.clone()]);
        assert_eq!(shared.lead_bot_id, bot2.id);
        assert_eq!(shared.last_addressed_bot_id, None);
        assert!(
            BotRoomRepository::get(&conn, "room-solo")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn managed_session_custody_and_scope_matrix() {
        use crate::{SessionRepository, WorkspaceRepository, vibex_use_session_scope};
        use vibex_core::{
            AgentId, AgentSession, AgentSessionSafety, AgentSessionState, BotSessionKind,
            BotSessionLink, SessionToolSettings, SessionTransport, VibexUseScope, WorkspaceMode,
            WorkspaceRecord,
        };

        let conn = migrated_conn();
        let now = unix_timestamp_ms();
        let root = std::env::temp_dir().join(format!(
            "vibex-db-bot-managed-test-{}",
            VibexSessionId::new().as_str()
        ));
        let allowed_dir = root.join("proj-allowed");
        let forbidden_dir = root.join("proj-forbidden");
        let home_dir = root.join("bot-home");
        std::fs::create_dir_all(&allowed_dir).unwrap();
        std::fs::create_dir_all(&forbidden_dir).unwrap();
        std::fs::create_dir_all(&home_dir).unwrap();

        let (allowed_project, allowed_ws) =
            WorkspaceRepository::ensure(&conn, &allowed_dir, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let (forbidden_project, forbidden_ws) =
            WorkspaceRepository::ensure(&conn, &forbidden_dir, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let (home_project, home_ws) =
            WorkspaceRepository::ensure(&conn, &home_dir, WorkspaceMode::CurrentCheckout).unwrap();

        let make_session = |project_id: &ProjectId, ws: &WorkspaceRecord, title: &str| {
            let session = AgentSession {
                id: VibexSessionId::new(),
                project_id: project_id.clone(),
                workspace_id: ws.id.clone(),
                workspace_root: ws.root_path.clone(),
                workspace_mode: ws.mode,
                agent_id: AgentId::parse("claude").unwrap(),
                title: title.to_string(),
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
            SessionRepository::insert(&conn, &session).unwrap();
            session
        };

        let bot_home_session = make_session(&home_project.id, &home_ws, "Bot Home");
        let existing_allowed = make_session(&allowed_project.id, &allowed_ws, "Human Work");
        let created_allowed = make_session(&allowed_project.id, &allowed_ws, "Bot Worktree");
        let forbidden_session = make_session(&forbidden_project.id, &forbidden_ws, "Private Work");

        let mut bot_a = sample_bot("alpha");
        bot_a.home_workspace_id = home_ws.id.clone();
        bot_a.home_session_id = Some(bot_home_session.id.clone());
        bot_a.allowed_project_ids = vec![allowed_project.id.clone()];
        BotRepository::insert(&conn, &bot_a).unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot_a.id.clone(),
                session_id: bot_home_session.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: now,
            },
        )
        .unwrap();

        let mut bot_b = sample_bot("beta");
        bot_b.home_workspace_id = home_ws.id.clone();
        bot_b.allowed_project_ids = vec![allowed_project.id.clone()];
        BotRepository::insert(&conn, &bot_b).unwrap();

        // 1. Default scopes before any handover:
        //    - existing session in allowed project => Referenced (read-only content)
        //    - session in unauthorized project => ReadOnly (cannot read content)
        assert_eq!(
            vibex_use_session_scope(&conn, &bot_home_session.id, &existing_allowed.id).unwrap(),
            VibexUseScope::Referenced
        );
        assert_eq!(
            vibex_use_session_scope(&conn, &bot_home_session.id, &forbidden_session.id).unwrap(),
            VibexUseScope::ReadOnly
        );

        // 2. Register Created + Controlled => Owned; HandedOver + Controlled => Controlled.
        let created_rec = BotManagedSessionRecord {
            bot_id: bot_a.id.clone(),
            session_id: created_allowed.id.clone(),
            project_id: allowed_project.id.clone(),
            workspace_id: allowed_ws.id.clone(),
            origin: BotManagedSessionOrigin::Created,
            state: BotManagedSessionState::Controlled,
            keep_open: false,
            item_id: None,
            note: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        BotManagedSessionRepository::upsert(&conn, &created_rec).unwrap();
        assert_eq!(
            vibex_use_session_scope(&conn, &bot_home_session.id, &created_allowed.id).unwrap(),
            VibexUseScope::Owned
        );

        let handed_rec = BotManagedSessionRecord {
            bot_id: bot_a.id.clone(),
            session_id: existing_allowed.id.clone(),
            project_id: allowed_project.id.clone(),
            workspace_id: allowed_ws.id.clone(),
            origin: BotManagedSessionOrigin::HandedOver,
            state: BotManagedSessionState::Controlled,
            keep_open: true,
            item_id: None,
            note: Some("Fix tests".to_string()),
            created_at_ms: now,
            updated_at_ms: now,
        };
        BotManagedSessionRepository::upsert(&conn, &handed_rec).unwrap();
        assert_eq!(
            vibex_use_session_scope(&conn, &bot_home_session.id, &existing_allowed.id).unwrap(),
            VibexUseScope::Controlled
        );
        assert_eq!(
            BotManagedSessionRepository::active_for_session(&conn, &existing_allowed.id)
                .unwrap()
                .unwrap()
                .bot_id,
            bot_a.id
        );

        // 3. Human input pauses active custody => drops back to Referenced (read-only).
        let paused =
            BotManagedSessionRepository::pause_for_human_input(&conn, &existing_allowed.id)
                .unwrap();
        assert_eq!(paused, 1);
        assert_eq!(
            BotManagedSessionRepository::get(&conn, &bot_a.id, &existing_allowed.id)
                .unwrap()
                .unwrap()
                .state,
            BotManagedSessionState::PausedByHuman
        );
        assert_eq!(
            vibex_use_session_scope(&conn, &bot_home_session.id, &existing_allowed.id).unwrap(),
            VibexUseScope::Referenced
        );

        // 4. Handing over to Bot B releases Bot A's custody row.
        BotManagedSessionRepository::set_state(
            &conn,
            &bot_a.id,
            &existing_allowed.id,
            BotManagedSessionState::Controlled,
        )
        .unwrap();
        let released_others = BotManagedSessionRepository::release_other_bots_for_session(
            &conn,
            &existing_allowed.id,
            &bot_b.id,
        )
        .unwrap();
        assert_eq!(released_others, 1);
        assert_eq!(
            BotManagedSessionRepository::get(&conn, &bot_a.id, &existing_allowed.id)
                .unwrap()
                .unwrap()
                .state,
            BotManagedSessionState::Released
        );
        assert_eq!(
            BotManagedSessionRepository::list_by_bot(&conn, &bot_a.id, false)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            BotManagedSessionRepository::list_by_bot(&conn, &bot_a.id, true)
                .unwrap()
                .len(),
            2
        );

        // 5. Revoking project authorization immediately hides even Created+Controlled sessions.
        bot_a.allowed_project_ids.clear();
        BotRepository::update(&conn, &bot_a).unwrap();
        assert_eq!(
            vibex_use_session_scope(&conn, &bot_home_session.id, &created_allowed.id).unwrap(),
            VibexUseScope::ReadOnly
        );

        // 6. Deleting the Bot deletes custody rows via FK cascade, NOT the project session itself.
        BotRepository::delete(&conn, &bot_a.id).unwrap();
        assert!(
            BotManagedSessionRepository::get(&conn, &bot_a.id, &created_allowed.id)
                .unwrap()
                .is_none()
        );
        assert!(
            SessionRepository::get(&conn, &created_allowed.id)
                .unwrap()
                .is_some(),
            "deleting a Bot must never cascade-delete project sessions"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn switch_home_session_validates_ownership_kind_and_atomically_switches() {
        use crate::{SessionRepository, TimelineRepository, WorkspaceRepository};
        use vibex_core::{
            AgentId, AgentMessagePayload, AgentSession, AgentSessionSafety, AgentSessionState,
            MessageProvenance, SessionToolSettings, SessionTransport, TimelinePayload,
            TimelineRedactionState, TimelineSource, UserMessageDelivery, UserMessagePayload,
            WorkspaceMode, WorkspaceRecord,
        };

        let mut conn = migrated_conn();
        let now = unix_timestamp_ms();
        let root = std::env::temp_dir().join(format!(
            "vibex-db-bot-switch-home-test-{}",
            VibexSessionId::new().as_str()
        ));
        let home_dir = root.join("bot-home");
        std::fs::create_dir_all(&home_dir).unwrap();
        let (project, ws) =
            WorkspaceRepository::ensure(&conn, &home_dir, WorkspaceMode::CurrentCheckout).unwrap();

        let make_session = |conn: &Connection,
                            ws: &WorkspaceRecord,
                            title: &str,
                            created_at_ms: i64,
                            updated_at_ms: i64,
                            deleted_at_ms: Option<i64>| {
            let session = AgentSession {
                id: VibexSessionId::new(),
                project_id: project.id.clone(),
                workspace_id: ws.id.clone(),
                workspace_root: ws.root_path.clone(),
                workspace_mode: ws.mode,
                agent_id: AgentId::parse("claude").unwrap(),
                title: title.to_string(),
                state: AgentSessionState::Idle,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                tools: SessionToolSettings::default(),
                created_at_ms,
                updated_at_ms,
                last_message_at_ms: updated_at_ms,
                archived_at_ms: None,
                deleted_at_ms,
                transport: SessionTransport::Acp,
                terminal: None,
            };
            SessionRepository::insert(conn, &session).unwrap();
            if let Some(deleted_ts) = deleted_at_ms {
                conn.execute(
                    "UPDATE agent_sessions SET deleted_at_ms = ?2 WHERE session_id = ?1",
                    params![session.id.as_str(), deleted_ts],
                )
                .unwrap();
            }
            session
        };

        let mut bot_a = sample_bot("alpha");
        bot_a.home_workspace_id = ws.id.clone();
        BotRepository::insert(&conn, &bot_a).unwrap();

        let mut bot_b = sample_bot("beta");
        bot_b.home_workspace_id = ws.id.clone();
        BotRepository::insert(&conn, &bot_b).unwrap();

        let old_home = make_session(&conn, &ws, "Alpha Home", now - 20_000, now - 15_000, None);
        let used_newer_home =
            make_session(&conn, &ws, "Alpha Home", now - 8_000, now + 60_000, None);
        let empty_fresh_home =
            make_session(&conn, &ws, "Alpha Home", now - 2_000, now + 120_000, None);
        let archived_home = make_session(
            &conn,
            &ws,
            "Archived Home",
            now - 25_000,
            now - 25_000,
            None,
        );
        conn.execute(
            "UPDATE agent_sessions SET archived_at_ms = ?2 WHERE session_id = ?1",
            params![archived_home.id.as_str(), now - 10_000],
        )
        .unwrap();
        let deleted_home = make_session(
            &conn,
            &ws,
            "Deleted Home",
            now - 30_000,
            now - 30_000,
            Some(now - 10_000),
        );
        let thread_session =
            make_session(&conn, &ws, "Room Thread", now - 4_000, now - 4_000, None);
        let routine_session =
            make_session(&conn, &ws, "Routine Run", now - 3_000, now - 3_000, None);
        let other_bot_home = make_session(&conn, &ws, "Beta Home", now - 2_000, now - 2_000, None);

        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot_a.id.clone(),
                session_id: old_home.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: now - 20_000,
            },
        )
        .unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot_a.id.clone(),
                session_id: used_newer_home.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: now - 8_000,
            },
        )
        .unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot_a.id.clone(),
                session_id: empty_fresh_home.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: now - 2_000,
            },
        )
        .unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot_a.id.clone(),
                session_id: archived_home.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: false,
                created_at_ms: now - 25_000,
            },
        )
        .unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot_a.id.clone(),
                session_id: deleted_home.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: false,
                created_at_ms: now - 30_000,
            },
        )
        .unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot_a.id.clone(),
                session_id: thread_session.id.clone(),
                kind: BotSessionKind::Thread,
                external_ref: Some("room-1".to_string()),
                is_home: false,
                created_at_ms: now - 4_000,
            },
        )
        .unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot_a.id.clone(),
                session_id: routine_session.id.clone(),
                kind: BotSessionKind::RoutineRun,
                external_ref: None,
                is_home: false,
                created_at_ms: now - 3_000,
            },
        )
        .unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot_b.id.clone(),
                session_id: other_bot_home.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: now - 2_000,
            },
        )
        .unwrap();
        BotRepository::set_home_session(&conn, &bot_a.id, Some(&empty_fresh_home.id)).unwrap();
        BotRepository::set_home_session(&conn, &bot_b.id, Some(&other_bot_home.id)).unwrap();

        // Populate messages in old_home (including internal continuation and [[QUIET]] that must be ignored).
        TimelineRepository::append(
            &mut conn,
            &old_home.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Internal greeting trigger".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                delivery: UserMessageDelivery::Prompt,
                provenance: MessageProvenance::SystemContinuation {
                    policy_id: "bot_first_look".to_string(),
                    trigger_event_id: "evt_first_look_1".to_string(),
                },
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        TimelineRepository::append(
            &mut conn,
            &old_home.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "帮我检查一下今天的发布清单".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                delivery: UserMessageDelivery::Prompt,
                provenance: MessageProvenance::HumanInput,
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        TimelineRepository::append(
            &mut conn,
            &old_home.id,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "好的！[[NEXT]]已经整理完毕，共 3 项待确认".to_string(),
                is_final: true,
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        TimelineRepository::append(
            &mut conn,
            &old_home.id,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "[[QUIET]]".to_string(),
                is_final: true,
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        // Give used_newer_home a real message so it stays in history and has a newer updated_at_ms.
        TimelineRepository::append(
            &mut conn,
            &used_newer_home.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "排查一下构建缓存".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                delivery: UserMessageDelivery::Prompt,
                provenance: MessageProvenance::HumanInput,
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        // Keep used_newer_home strictly newer than old_home to verify `is_home` always pins first.
        conn.execute(
            "UPDATE agent_sessions SET updated_at_ms = ?2 WHERE session_id = ?1",
            params![used_newer_home.id.as_str(), now + 60_000],
        )
        .unwrap();

        // 1. Switch back from unused empty_fresh_home -> old_home atomically updates
        //    bot_sessions.is_home + bots.home_session_id AND soft-deletes the abandoned empty session.
        let updated =
            BotSessionRepository::switch_home_session(&mut conn, &bot_a.id, &old_home.id).unwrap();
        assert_eq!(updated.home_session_id.as_ref(), Some(&old_home.id));
        let links = BotSessionRepository::list_by_bot(&conn, &bot_a.id).unwrap();
        assert!(
            links
                .iter()
                .any(|l| l.session_id == old_home.id && l.is_home)
        );
        assert!(
            links
                .iter()
                .any(|l| l.session_id == empty_fresh_home.id && !l.is_home)
        );
        let pruned_deleted_at: Option<i64> = conn
            .query_row(
                "SELECT deleted_at_ms FROM agent_sessions WHERE session_id = ?1",
                params![empty_fresh_home.id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            pruned_deleted_at.is_some(),
            "abandoned empty home session should be soft-deleted on undo/switch"
        );

        // 2. Idempotent switch to the currently active home session succeeds cleanly.
        let idempotent =
            BotSessionRepository::switch_home_session(&mut conn, &bot_a.id, &old_home.id).unwrap();
        assert_eq!(idempotent.home_session_id.as_ref(), Some(&old_home.id));

        // 3. Rejects session owned by another Bot.
        let err =
            BotSessionRepository::switch_home_session(&mut conn, &bot_a.id, &other_bot_home.id)
                .unwrap_err();
        assert_eq!(err.code, "bot_session_not_owned");

        // 4. Rejects non-home sessions (Thread / RoutineRun).
        let err =
            BotSessionRepository::switch_home_session(&mut conn, &bot_a.id, &thread_session.id)
                .unwrap_err();
        assert_eq!(err.code, "bot_session_not_home");
        let err =
            BotSessionRepository::switch_home_session(&mut conn, &bot_a.id, &routine_session.id)
                .unwrap_err();
        assert_eq!(err.code, "bot_session_not_home");

        // 5. Rejects unknown, soft-deleted, and archived sessions.
        let err =
            BotSessionRepository::switch_home_session(&mut conn, &bot_a.id, &VibexSessionId::new())
                .unwrap_err();
        assert_eq!(err.code, "bot_session_not_owned");
        let err = BotSessionRepository::switch_home_session(&mut conn, &bot_a.id, &deleted_home.id)
            .unwrap_err();
        assert_eq!(err.code, "bot_session_not_found");
        let err =
            BotSessionRepository::switch_home_session(&mut conn, &bot_a.id, &archived_home.id)
                .unwrap_err();
        assert_eq!(err.code, "bot_session_not_found");

        // 6. Home session summaries exclude deleted/archived/pruned-empty sessions,
        //    count visible messages accurately, clean preview text, and pin `is_home`
        //    first even when another historical session has a newer `updated_at_ms`.
        let summaries =
            BotSessionRepository::list_home_session_summaries(&conn, &bot_a.id).unwrap();
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].session_id, old_home.id);
        assert!(summaries[0].is_home);
        assert_eq!(summaries[0].message_count, 2);
        assert_eq!(
            summaries[0].preview.as_deref(),
            Some("好的！ 已经整理完毕，共 3 项待确认")
        );
        assert_eq!(summaries[1].session_id, used_newer_home.id);
        assert!(!summaries[1].is_home);
        assert_eq!(summaries[1].state, AgentSessionState::Idle);
        assert_eq!(summaries[1].archived_at_ms, None);
        assert_eq!(summaries[1].message_count, 1);
        assert_eq!(summaries[1].preview.as_deref(), Some("排查一下构建缓存"));

        // 6b. Including archived topics places archived sub-topics after active ones
        //     and preserves `state` and `archived_at_ms`.
        let summaries_with_archived =
            BotSessionRepository::list_home_session_summaries_with_options(&conn, &bot_a.id, true)
                .unwrap();
        assert_eq!(summaries_with_archived.len(), 3);
        assert_eq!(summaries_with_archived[0].session_id, old_home.id);
        assert!(summaries_with_archived[0].is_home);
        assert_eq!(summaries_with_archived[1].session_id, used_newer_home.id);
        assert!(summaries_with_archived[1].archived_at_ms.is_none());
        assert_eq!(summaries_with_archived[2].session_id, archived_home.id);
        assert!(summaries_with_archived[2].archived_at_ms.is_some());
        assert!(!summaries_with_archived[2].is_home);

        // 7. Switching between two non-empty sessions preserves both sessions.
        BotSessionRepository::switch_home_session(&mut conn, &bot_a.id, &used_newer_home.id)
            .unwrap();
        let after_switch =
            BotSessionRepository::list_home_session_summaries(&conn, &bot_a.id).unwrap();
        assert_eq!(after_switch.len(), 2);
        assert_eq!(after_switch[0].session_id, used_newer_home.id);
        assert!(after_switch[0].is_home);
        assert_eq!(after_switch[1].session_id, old_home.id);
        assert!(!after_switch[1].is_home);

        // 8. Rejects switching home session on an archived Bot.
        conn.execute(
            "UPDATE bots SET archived_at_ms = ?2 WHERE id = ?1",
            params![bot_a.id.as_str(), now],
        )
        .unwrap();
        let archived_err =
            BotSessionRepository::switch_home_session(&mut conn, &bot_a.id, &old_home.id)
                .unwrap_err();
        assert_eq!(archived_err.code, "bot_archived");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn direct_context_reset_persists_across_reopen_and_enforces_idempotency_and_floor() {
        use crate::{SessionRepository, WorkspaceRepository};
        use vibex_core::{
            AgentId, AgentSession, AgentSessionSafety, AgentSessionState, ProjectId,
            SessionToolSettings, SessionTransport, WorkspaceMode, WorkspaceRecord,
        };

        let now = unix_timestamp_ms();
        let root = std::env::temp_dir().join(format!(
            "vibex-db-bot-context-reset-test-{}",
            VibexSessionId::new().as_str()
        ));
        let home_dir = root.join("bot-home");
        std::fs::create_dir_all(&home_dir).unwrap();
        let db_path = root.join("vibex.db");

        let open_db = || {
            let mut conn = Connection::open(&db_path).unwrap();
            conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            crate::apply_migrations(&mut conn).unwrap();
            conn
        };

        let make_session =
            |project_id: &ProjectId, ws: &WorkspaceRecord, title: &str| AgentSession {
                id: VibexSessionId::new(),
                project_id: project_id.clone(),
                workspace_id: ws.id.clone(),
                workspace_root: ws.root_path.clone(),
                workspace_mode: ws.mode,
                agent_id: AgentId::parse("claude").unwrap(),
                title: title.to_string(),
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

        let mut bot = sample_bot("reset-bot");
        let (home_session, side_topic, room_thread);

        {
            let conn = open_db();
            let (project, ws) =
                WorkspaceRepository::ensure(&conn, &home_dir, WorkspaceMode::CurrentCheckout)
                    .unwrap();
            home_session = make_session(&project.id, &ws, "Main Home");
            side_topic = make_session(&project.id, &ws, "Side Topic");
            room_thread = make_session(&project.id, &ws, "Group Room");
            bot.home_workspace_id = ws.id.clone();
            bot.home_session_id = Some(home_session.id.clone());
            BotRepository::insert(&conn, &bot).unwrap();
            for s in [&home_session, &side_topic, &room_thread] {
                SessionRepository::insert(&conn, s).unwrap();
            }
            BotSessionRepository::link(
                &conn,
                &BotSessionLink {
                    bot_id: bot.id.clone(),
                    session_id: home_session.id.clone(),
                    kind: BotSessionKind::Home,
                    external_ref: None,
                    is_home: true,
                    created_at_ms: now,
                },
            )
            .unwrap();
            BotSessionRepository::link(
                &conn,
                &BotSessionLink {
                    bot_id: bot.id.clone(),
                    session_id: side_topic.id.clone(),
                    kind: BotSessionKind::Home,
                    external_ref: None,
                    is_home: false,
                    created_at_ms: now,
                },
            )
            .unwrap();
            BotSessionRepository::link(
                &conn,
                &BotSessionLink {
                    bot_id: bot.id.clone(),
                    session_id: room_thread.id.clone(),
                    kind: BotSessionKind::Thread,
                    external_ref: Some("bot_room:room-1".to_string()),
                    is_home: false,
                    created_at_ms: now,
                },
            )
            .unwrap();

            // Mark main home and side topic pending; idempotent repeat preserves original timestamp.
            let first = BotSessionRepository::set_pending_context_reset(
                &conn,
                &bot.id,
                &home_session.id,
                10_000,
            )
            .unwrap();
            assert_eq!(first, Some(10_000));
            let repeat = BotSessionRepository::set_pending_context_reset(
                &conn,
                &bot.id,
                &home_session.id,
                20_000,
            )
            .unwrap();
            assert_eq!(repeat, Some(10_000));

            let side_ts = BotSessionRepository::set_pending_context_reset(
                &conn,
                &bot.id,
                &side_topic.id,
                15_000,
            )
            .unwrap();
            assert_eq!(side_ts, Some(15_000));

            // Group room Thread session is not eligible for direct context reset.
            let room_ts = BotSessionRepository::set_pending_context_reset(
                &conn,
                &bot.id,
                &room_thread.id,
                16_000,
            )
            .unwrap();
            assert_eq!(room_ts, None);
        }

        // Reopen DB to verify persistence across restarts.
        {
            let conn = open_db();
            assert_eq!(
                BotSessionRepository::get_context_reset_state(&conn, &home_session.id).unwrap(),
                Some((Some(10_000), 0))
            );
            assert_eq!(
                BotSessionRepository::get_context_reset_state(&conn, &side_topic.id).unwrap(),
                Some((Some(15_000), 0))
            );
            let summaries =
                BotSessionRepository::list_home_session_summaries(&conn, &bot.id).unwrap();
            let home_summary = summaries
                .iter()
                .find(|s| s.session_id == home_session.id)
                .unwrap();
            assert_eq!(home_summary.pending_context_reset_at_ms, Some(10_000));
            let side_summary = summaries
                .iter()
                .find(|s| s.session_id == side_topic.id)
                .unwrap();
            assert_eq!(side_summary.pending_context_reset_at_ms, Some(15_000));

            // Undo side topic clears marker once; second undo returns false.
            assert!(
                BotSessionRepository::clear_pending_context_reset(&conn, &bot.id, &side_topic.id)
                    .unwrap()
            );
            assert!(
                !BotSessionRepository::clear_pending_context_reset(&conn, &bot.id, &side_topic.id)
                    .unwrap()
            );
            assert_eq!(
                BotSessionRepository::get_context_reset_state(&conn, &side_topic.id).unwrap(),
                Some((None, 0))
            );

            // Consume main home reset advances floor sequence monotonically and clears pending flag.
            assert!(
                BotSessionRepository::consume_pending_context_reset(&conn, &home_session.id, 12)
                    .unwrap()
            );
            assert!(
                !BotSessionRepository::consume_pending_context_reset(&conn, &home_session.id, 15)
                    .unwrap()
            );
            assert_eq!(
                BotSessionRepository::get_context_reset_state(&conn, &home_session.id).unwrap(),
                Some((None, 12))
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn migration_108_unlocks_only_untouched_placeholder_bot_direct_topics_idempotently() {
        use crate::{SessionRepository, WorkspaceRepository};
        use vibex_core::{
            AgentId, AgentSession, AgentSessionSafety, AgentSessionState, ProjectId,
            SessionToolSettings, SessionTransport, WorkspaceMode, WorkspaceRecord,
        };

        let now = unix_timestamp_ms();
        let root = std::env::temp_dir().join(format!(
            "vibex-db-bot-unlock-placeholder-test-{}",
            VibexSessionId::new().as_str()
        ));
        let home_dir = root.join("bot-home");
        std::fs::create_dir_all(&home_dir).unwrap();
        let db_path = root.join("vibex.db");

        let mut conn = Connection::open(&db_path).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        crate::apply_migrations(&mut conn).unwrap();

        // Rewind migration 108 so we can populate pre-108 locked rows and re-run it.
        conn.execute("DELETE FROM schema_migrations WHERE version = 108", [])
            .unwrap();

        let (project, ws) =
            WorkspaceRepository::ensure(&conn, &home_dir, WorkspaceMode::CurrentCheckout).unwrap();
        let make_session =
            |project_id: &ProjectId, ws: &WorkspaceRecord, title: &str| AgentSession {
                id: VibexSessionId::new(),
                project_id: project_id.clone(),
                workspace_id: ws.id.clone(),
                workspace_root: ws.root_path.clone(),
                workspace_mode: ws.mode,
                agent_id: AgentId::parse("claude").unwrap(),
                title: title.to_string(),
                state: AgentSessionState::Idle,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                tools: SessionToolSettings::default(),
                created_at_ms: now,
                updated_at_ms: now - 5_000,
                last_message_at_ms: now - 5_000,
                archived_at_ms: None,
                deleted_at_ms: None,
                transport: SessionTransport::Acp,
                terminal: None,
            };

        let mut bot = sample_bot("topic-bot");
        bot.name = "Nova".to_string();
        let home_session = make_session(&project.id, &ws, "Nova Home");
        let placeholder_topic = make_session(&project.id, &ws, "Nova Topic");
        let custom_topic = make_session(&project.id, &ws, "CI Flake Investigation");
        let room_thread_with_same_title = make_session(&project.id, &ws, "Nova Topic");
        let non_bot_session = make_session(&project.id, &ws, "Nova Topic");

        bot.home_workspace_id = ws.id.clone();
        bot.home_session_id = Some(home_session.id.clone());
        BotRepository::insert(&conn, &bot).unwrap();

        for s in [
            &home_session,
            &placeholder_topic,
            &custom_topic,
            &room_thread_with_same_title,
            &non_bot_session,
        ] {
            SessionRepository::insert(&conn, s).unwrap();
            SessionRepository::lock_title(&conn, &s.id).unwrap();
        }
        // Reset placeholder updated_at_ms to a sentinel so we verify migration preserves ordering.
        conn.execute(
            "UPDATE agent_sessions SET updated_at_ms = ?2 WHERE session_id = ?1",
            params![placeholder_topic.id.as_str(), now - 5_000],
        )
        .unwrap();

        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: home_session.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: now,
            },
        )
        .unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: placeholder_topic.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: false,
                created_at_ms: now,
            },
        )
        .unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: custom_topic.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: false,
                created_at_ms: now,
            },
        )
        .unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: room_thread_with_same_title.id.clone(),
                kind: BotSessionKind::Thread,
                external_ref: Some("bot_room:r1".to_string()),
                is_home: false,
                created_at_ms: now,
            },
        )
        .unwrap();

        // Placeholder helper matches only direct topics (kind=home, is_home=false).
        assert_eq!(
            BotSessionRepository::direct_topic_placeholder_title(&conn, &placeholder_topic.id)
                .unwrap(),
            Some("Nova Topic".to_string())
        );
        assert_eq!(
            BotSessionRepository::direct_topic_placeholder_title(&conn, &custom_topic.id).unwrap(),
            Some("Nova Topic".to_string())
        );
        assert_eq!(
            BotSessionRepository::direct_topic_placeholder_title(&conn, &home_session.id).unwrap(),
            None
        );
        assert_eq!(
            BotSessionRepository::direct_topic_placeholder_title(
                &conn,
                &room_thread_with_same_title.id
            )
            .unwrap(),
            None
        );
        assert_eq!(
            BotSessionRepository::direct_topic_placeholder_title(&conn, &non_bot_session.id)
                .unwrap(),
            None
        );

        let applied = crate::apply_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec!["108:unlock_bot_direct_topic_placeholder_titles"]
        );

        // Only the untouched placeholder direct topic is unlocked.
        assert!(!SessionRepository::is_title_locked(&conn, &placeholder_topic.id).unwrap());
        assert_eq!(
            SessionRepository::get(&conn, &placeholder_topic.id)
                .unwrap()
                .unwrap()
                .updated_at_ms,
            now - 5_000,
            "migration must preserve updated_at_ms to avoid reordering topics"
        );
        assert!(SessionRepository::is_title_locked(&conn, &home_session.id).unwrap());
        assert!(SessionRepository::is_title_locked(&conn, &custom_topic.id).unwrap());
        assert!(
            SessionRepository::is_title_locked(&conn, &room_thread_with_same_title.id).unwrap()
        );
        assert!(SessionRepository::is_title_locked(&conn, &non_bot_session.id).unwrap());

        // Re-running migrations is a no-op (idempotent).
        assert!(crate::apply_migrations(&mut conn).unwrap().is_empty());

        // Even if the migration record were absent, re-running is safe and idempotent.
        conn.execute("DELETE FROM schema_migrations WHERE version = 108", [])
            .unwrap();
        let reapplied = crate::apply_migrations(&mut conn).unwrap();
        assert_eq!(
            reapplied,
            vec!["108:unlock_bot_direct_topic_placeholder_titles"]
        );
        assert!(!SessionRepository::is_title_locked(&conn, &placeholder_topic.id).unwrap());
        assert!(SessionRepository::is_title_locked(&conn, &home_session.id).unwrap());
        assert!(SessionRepository::is_title_locked(&conn, &custom_topic.id).unwrap());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn standby_topic_serde_invisibility_and_atomic_claim() {
        use std::sync::{Arc, Barrier};
        use vibex_core::{
            AgentId, AgentSession, AgentSessionSafety, AgentSessionState, SessionToolSettings,
            SessionTransport, WorkspaceMode,
        };

        // 1. Backward-compatible snake_case serde for BotSessionKind::StandbyTopic.
        let encoded = serde_json::to_string(&BotSessionKind::StandbyTopic).unwrap();
        assert_eq!(encoded, "\"standby_topic\"");
        let decoded: BotSessionKind = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, BotSessionKind::StandbyTopic);

        let root = std::env::temp_dir().join(format!("vibex-bot-standby-db-{}", BotId::new()));
        let _ = std::fs::create_dir_all(&root);
        let db_path = root.join("standby.sqlite");
        let mut conn = crate::open_database(&db_path).unwrap();
        crate::apply_migrations(&mut conn).unwrap();

        let (project, workspace) =
            crate::WorkspaceRepository::ensure(&conn, &root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let mut bot = sample_bot("standby-bot");
        bot.home_workspace_id = workspace.id.clone();
        BotRepository::insert(&conn, &bot).unwrap();

        let now = unix_timestamp_ms();
        let make_session = |title: &str, created_at_ms: i64| AgentSession {
            id: VibexSessionId::new(),
            title: title.to_string(),
            project_id: project.id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("claude").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms,
            updated_at_ms: created_at_ms,
            last_message_at_ms: created_at_ms,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: SessionToolSettings::default(),
            transport: SessionTransport::Acp,
            terminal: None,
        };

        let home_session = make_session("Main Home", now - 2_000);
        let standby_a = make_session("Standby A", now - 1_000);
        let standby_b = make_session("Standby B", now - 500);
        crate::SessionRepository::insert(&conn, &home_session).unwrap();
        crate::SessionRepository::insert(&conn, &standby_a).unwrap();
        crate::SessionRepository::insert(&conn, &standby_b).unwrap();

        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: home_session.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: now - 2_000,
            },
        )
        .unwrap();
        BotRepository::set_home_session(&conn, &bot.id, Some(&home_session.id)).unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: standby_a.id.clone(),
                kind: BotSessionKind::StandbyTopic,
                external_ref: Some("fp-a".to_string()),
                is_home: false,
                created_at_ms: now - 1_000,
            },
        )
        .unwrap();
        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: standby_b.id.clone(),
                kind: BotSessionKind::StandbyTopic,
                external_ref: Some("fp-b".to_string()),
                is_home: false,
                created_at_ms: now - 500,
            },
        )
        .unwrap();

        // 2. Standby topics are completely hidden from home/direct topic lists.
        let summaries =
            BotSessionRepository::list_home_session_summaries_with_options(&conn, &bot.id, true)
                .unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].session_id, home_session.id);

        // switch_home_session rejects StandbyTopic.
        assert!(
            BotSessionRepository::switch_home_session(&mut conn, &bot.id, &standby_a.id).is_err()
        );

        // list_all_standby orders oldest-first; list_standby_for_bot orders newest-first.
        let global_standby = BotSessionRepository::list_all_standby(&conn).unwrap();
        assert_eq!(global_standby.len(), 2);
        assert_eq!(global_standby[0].session_id, standby_a.id);
        assert_eq!(global_standby[1].session_id, standby_b.id);
        let bot_standby = BotSessionRepository::list_standby_for_bot(&conn, &bot.id).unwrap();
        assert_eq!(bot_standby[0].session_id, standby_b.id);
        assert_eq!(bot_standby[1].session_id, standby_a.id);

        // 3. Concurrent atomic claim: exactly ONE caller wins standby_a.
        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for idx in 0..4 {
            let db_path = db_path.clone();
            let bot_id = bot.id.clone();
            let sid = standby_a.id.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                let mut c = crate::open_database(&db_path).unwrap();
                barrier.wait();
                BotSessionRepository::claim_standby_topic(
                    &mut c,
                    &bot_id,
                    &sid,
                    &format!("Claimed Topic {idx}"),
                    true,
                    now + 100,
                )
                .unwrap()
            }));
        }
        let wins = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|won| *won)
            .count();
        assert_eq!(
            wins, 1,
            "only one concurrent caller may claim a standby topic"
        );

        // Promoted topic now appears in list_home_session_summaries_with_options with locked title.
        let link = BotSessionRepository::get_by_session(&conn, &standby_a.id)
            .unwrap()
            .unwrap();
        assert_eq!(link.kind, BotSessionKind::Home);
        assert!(!link.is_home);
        assert!(link.external_ref.is_none());
        assert!(crate::SessionRepository::is_title_locked(&conn, &standby_a.id).unwrap());

        let summaries =
            BotSessionRepository::list_home_session_summaries_with_options(&conn, &bot.id, false)
                .unwrap();
        assert_eq!(summaries.len(), 2);
        assert!(summaries.iter().any(|s| s.session_id == standby_a.id));
        assert!(!summaries.iter().any(|s| s.session_id == standby_b.id));

        // 4. Delete standby link removes un-claimed standby_b cleanly and ignores already-claimed standby_a.
        assert!(!BotSessionRepository::delete_standby_link(&conn, &bot.id, &standby_a.id).unwrap());
        assert!(BotSessionRepository::delete_standby_link(&conn, &bot.id, &standby_b.id).unwrap());
        assert!(
            BotSessionRepository::list_all_standby(&conn)
                .unwrap()
                .is_empty()
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn watch_pr_trigger_and_reschedule_updates_persist_and_guard_pending_status() {
        let mut conn = migrated_conn();
        let (_project, workspace) = crate::WorkspaceRepository::ensure(
            &conn,
            "~/tmp/vibex-db-watch-pr-update-test",
            vibex_core::WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let now = unix_timestamp_ms();
        let session = vibex_core::AgentSession {
            id: VibexSessionId::new(),
            title: "Watch PR DB test session".to_string(),
            project_id: workspace.project_id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: vibex_core::AgentId::parse("codex").unwrap(),
            state: vibex_core::AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        crate::TimelineRepository::insert_session_and_append_many(&mut conn, &session, &[])
            .unwrap();

        let bot = sample_bot("watch-pr-db-bot");
        BotRepository::insert(&conn, &bot).unwrap();

        let wait = BotWait {
            id: BotWaitId::new(),
            bot_id: bot.id.clone(),
            session_id: session.id.clone(),
            item_id: None,
            kind: BotWaitKind::WatchPr,
            trigger: serde_json::json!({
                "repo": "vibex-ai/vibex",
                "prNumber": 34,
                "ownerLogin": "owner"
            }),
            prompt: "Watch PR #34".to_string(),
            attempt: 0,
            max_attempts: 2,
            due_at_ms: now,
            status: BotWaitStatus::Pending,
            created_at_ms: now,
            updated_at_ms: now,
        };
        BotWaitRepository::insert(&conn, &wait).unwrap();

        let updated_trigger = serde_json::json!({
            "repo": "vibex-ai/vibex",
            "prNumber": 34,
            "ownerLogin": "owner",
            "lastFailedHeadSha": "sha1",
            "lastFailedRunId": 100,
            "lastFailedFingerprint": "sha:sha1|run:100",
            "expiresAtMs": now + 3_600_000
        });
        assert!(
            BotWaitRepository::set_attempt_trigger_and_reschedule_at(
                &conn,
                &wait.id,
                1,
                &updated_trigger,
                now + 180_000,
                now + 1_000,
            )
            .unwrap()
        );
        let loaded = BotWaitRepository::get(&conn, &wait.id)
            .unwrap()
            .expect("wait exists");
        assert_eq!(loaded.attempt, 1);
        assert_eq!(loaded.due_at_ms, now + 180_000);
        assert_eq!(loaded.updated_at_ms, now + 1_000);
        assert_eq!(loaded.trigger["lastFailedHeadSha"], "sha1");
        assert_eq!(loaded.trigger["lastFailedRunId"], 100);

        let deferred_trigger = serde_json::json!({
            "repo": "vibex-ai/vibex",
            "prNumber": 34,
            "ownerLogin": "owner",
            "headSha": "sha2",
            "lastFailedHeadSha": "sha1",
            "lastFailedRunId": 100
        });
        assert!(
            BotWaitRepository::update_trigger_and_reschedule_at(
                &conn,
                &wait.id,
                &deferred_trigger,
                now + 240_000,
                Some(now + 2_000),
            )
            .unwrap()
        );
        let deferred = BotWaitRepository::get(&conn, &wait.id)
            .unwrap()
            .expect("wait exists");
        assert_eq!(deferred.attempt, 1);
        assert_eq!(deferred.due_at_ms, now + 240_000);
        assert_eq!(deferred.updated_at_ms, now + 2_000);
        assert_eq!(deferred.trigger["headSha"], "sha2");

        // Passing `None` for `updated_at_ms` updates trigger & due_at_ms while preserving cursor.
        let cursor_preserved_trigger = serde_json::json!({
            "repo": "vibex-ai/vibex",
            "prNumber": 34,
            "ownerLogin": "owner",
            "headSha": "sha3",
            "lastFailedHeadSha": "sha1",
            "lastFailedRunId": 100
        });
        assert!(
            BotWaitRepository::update_trigger_and_reschedule_at(
                &conn,
                &wait.id,
                &cursor_preserved_trigger,
                now + 300_000,
                None,
            )
            .unwrap()
        );
        let preserved = BotWaitRepository::get(&conn, &wait.id)
            .unwrap()
            .expect("wait exists");
        assert_eq!(preserved.due_at_ms, now + 300_000);
        assert_eq!(preserved.updated_at_ms, now + 2_000);
        assert_eq!(preserved.trigger["headSha"], "sha3");

        // Transitioning status to Fired blocks subsequent pending-only updates.
        assert!(
            BotWaitRepository::set_status_and_trigger(
                &conn,
                &wait.id,
                BotWaitStatus::Fired,
                &deferred_trigger,
            )
            .unwrap()
        );
        assert!(
            !BotWaitRepository::reschedule_pending_at(&conn, &wait.id, now + 999_000, now + 3_000)
                .unwrap()
        );
        assert!(
            !BotWaitRepository::set_attempt_trigger_and_reschedule_at(
                &conn,
                &wait.id,
                2,
                &deferred_trigger,
                now + 999_000,
                now + 3_000,
            )
            .unwrap()
        );
        // Once non-pending (Fired), set_status_and_trigger must not overwrite status/trigger.
        assert!(
            !BotWaitRepository::set_status_and_trigger(
                &conn,
                &wait.id,
                BotWaitStatus::Expired,
                &cursor_preserved_trigger,
            )
            .unwrap()
        );
        let after_second_transition = BotWaitRepository::get(&conn, &wait.id)
            .unwrap()
            .expect("wait exists");
        assert_eq!(after_second_transition.status, BotWaitStatus::Fired);
        assert_eq!(after_second_transition.trigger["headSha"], "sha2");

        // A concurrently canceled wait must never be resurrected to Fired/Expired.
        let canceled_wait = BotWait {
            id: BotWaitId::new(),
            bot_id: bot.id.clone(),
            session_id: session.id.clone(),
            item_id: None,
            kind: BotWaitKind::WatchPr,
            trigger: serde_json::json!({
                "repo": "vibex-ai/vibex",
                "prNumber": 35,
                "ownerLogin": "owner",
                "headSha": "sha_orig"
            }),
            prompt: "Watch PR #35".to_string(),
            attempt: 0,
            max_attempts: 2,
            due_at_ms: now,
            status: BotWaitStatus::Pending,
            created_at_ms: now,
            updated_at_ms: now,
        };
        BotWaitRepository::insert(&conn, &canceled_wait).unwrap();
        assert!(
            BotWaitRepository::cancel_pending_by_id(&conn, &bot.id, &canceled_wait.id)
                .unwrap()
                .is_some()
        );
        assert!(
            !BotWaitRepository::set_status_and_trigger(
                &conn,
                &canceled_wait.id,
                BotWaitStatus::Fired,
                &updated_trigger,
            )
            .unwrap(),
            "set_status_and_trigger must guard AND status = 'pending' so canceled waits cannot be resurrected"
        );
        let still_canceled = BotWaitRepository::get(&conn, &canceled_wait.id)
            .unwrap()
            .expect("canceled wait exists");
        assert_eq!(still_canceled.status, BotWaitStatus::Canceled);
        assert_eq!(still_canceled.trigger["headSha"], "sha_orig");
    }

    #[test]
    fn standby_topic_excluded_from_archived_pages_and_inserted_atomically_with_link() {
        let mut conn = migrated_conn();
        let (_project, workspace) = crate::WorkspaceRepository::ensure(
            &conn,
            "~/tmp/vibex-db-standby-archived-atomic-test",
            vibex_core::WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let mut bot = sample_bot("standby-archived-atomic-bot");
        bot.home_workspace_id = workspace.id.clone();
        BotRepository::insert(&conn, &bot).unwrap();

        let now = unix_timestamp_ms();
        let make_session = |title: &str, archived_at_ms: Option<i64>| vibex_core::AgentSession {
            id: VibexSessionId::new(),
            title: title.to_string(),
            project_id: workspace.project_id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: vibex_core::AgentId::parse("codex").unwrap(),
            state: vibex_core::AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };

        // 1. Atomic session + standby link commit keeps the row invisible from the first moment.
        let live_standby = make_session("Atomic Live Standby", None);
        let live_standby_link = BotSessionLink {
            bot_id: bot.id.clone(),
            session_id: live_standby.id.clone(),
            kind: BotSessionKind::StandbyTopic,
            external_ref: Some("fp-live".to_string()),
            is_home: false,
            created_at_ms: now,
        };
        crate::TimelineRepository::insert_session_with_bot_link_and_append_many(
            &mut conn,
            &live_standby,
            Some(&live_standby_link),
            &[],
        )
        .unwrap();
        assert_eq!(
            BotSessionRepository::get_by_session(&conn, &live_standby.id)
                .unwrap()
                .map(|link| link.kind),
            Some(BotSessionKind::StandbyTopic)
        );
        assert!(
            crate::SessionRepository::list(&conn, true)
                .unwrap()
                .iter()
                .all(|s| s.id != live_standby.id)
        );
        assert!(
            crate::SessionRepository::list_root_sessions(&conn, true)
                .unwrap()
                .iter()
                .all(|s| s.id != live_standby.id)
        );

        // 2. If linking fails (e.g. bot deleted concurrently), the transaction rolls back
        //    so no unlinked orphan row leaks into agent_sessions.
        let orphan_standby = make_session("Rollback Standby", None);
        let missing_bot_link = BotSessionLink {
            bot_id: BotId::new(),
            session_id: orphan_standby.id.clone(),
            kind: BotSessionKind::StandbyTopic,
            external_ref: Some("fp-missing-bot".to_string()),
            is_home: false,
            created_at_ms: now,
        };
        assert!(
            crate::TimelineRepository::insert_session_with_bot_link_and_append_many(
                &mut conn,
                &orphan_standby,
                Some(&missing_bot_link),
                &[],
            )
            .is_err(),
            "linking against a missing bot_id must fail"
        );
        assert!(
            crate::SessionRepository::get(&conn, &orphan_standby.id)
                .unwrap()
                .is_none(),
            "failed bot_link insert must roll back the agent_sessions insert atomically"
        );

        // 3. Archived standby_topic rows are excluded from list_archived_page (both count and rows)
        //    and list_archived, while archived normal and Bot home sessions remain visible.
        let archived_normal = make_session("Archived Project Session", Some(now - 300));
        let archived_bot_home = make_session("Archived Bot Home", Some(now - 200));
        let archived_standby = make_session("Archived Hidden Standby", Some(now - 100));
        crate::SessionRepository::insert(&conn, &archived_normal).unwrap();
        crate::TimelineRepository::insert_session_with_bot_link_and_append_many(
            &mut conn,
            &archived_bot_home,
            Some(&BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: archived_bot_home.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: false,
                created_at_ms: now - 200,
            }),
            &[],
        )
        .unwrap();
        crate::TimelineRepository::insert_session_with_bot_link_and_append_many(
            &mut conn,
            &archived_standby,
            Some(&BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: archived_standby.id.clone(),
                kind: BotSessionKind::StandbyTopic,
                external_ref: Some("fp-archived".to_string()),
                is_home: false,
                created_at_ms: now - 100,
            }),
            &[],
        )
        .unwrap();

        let page = crate::SessionRepository::list_archived_page(&conn, 50, 0).unwrap();
        assert_eq!(
            page.total_count, 2,
            "archived standby_topic must not be counted in list_archived_page total_count"
        );
        assert!(!page.has_more);
        let page_ids: std::collections::BTreeSet<_> =
            page.sessions.iter().map(|s| s.id.clone()).collect();
        assert!(!page_ids.contains(&archived_standby.id));
        assert!(page_ids.contains(&archived_normal.id));
        assert!(page_ids.contains(&archived_bot_home.id));

        let listed = crate::SessionRepository::list_archived(&conn, 50).unwrap();
        assert!(listed.iter().all(|s| s.id != archived_standby.id));
        assert_eq!(listed.len(), 2);
    }

    #[test]
    fn bot_session_and_wait_lists_skip_unrecognized_future_enum_kinds() {
        let conn = migrated_conn();
        let (_project, workspace) = crate::WorkspaceRepository::ensure(
            &conn,
            "~/tmp/vibex-db-bot-future-enum-test",
            vibex_core::WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let mut bot = sample_bot("future-enum-bot");
        bot.home_workspace_id = workspace.id.clone();
        BotRepository::insert(&conn, &bot).unwrap();

        let now = unix_timestamp_ms();
        let make_session = |title: &str| vibex_core::AgentSession {
            id: VibexSessionId::new(),
            title: title.to_string(),
            project_id: workspace.project_id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: vibex_core::AgentId::parse("codex").unwrap(),
            state: vibex_core::AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };

        let home_session = make_session("Home");
        let future_session = make_session("Future Kind");
        crate::SessionRepository::insert(&conn, &home_session).unwrap();
        crate::SessionRepository::insert(&conn, &future_session).unwrap();

        BotSessionRepository::link(
            &conn,
            &BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: home_session.id.clone(),
                kind: BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: now - 10,
            },
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bot_sessions (bot_id, session_id, kind, external_ref, is_home, created_at_ms)
             VALUES (?1, ?2, 'future_session_kind_v99', NULL, 0, ?3)",
            params![bot.id.as_str(), future_session.id.as_str(), now],
        )
        .unwrap();

        let links = BotSessionRepository::list_by_bot(&conn, &bot.id)
            .expect("list_by_bot must skip unrecognized future kinds instead of failing");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].session_id, home_session.id);
        assert_eq!(links[0].kind, BotSessionKind::Home);

        // Ownership checks stay protected: SQL existence still recognizes the row
        // as a Bot session, while single-row decode fails closed.
        assert!(BotSessionRepository::is_bot_session(&conn, &future_session.id).unwrap());
        assert!(BotSessionRepository::get_by_session(&conn, &future_session.id).is_err());

        // Same forward-compatibility for bot_waits.kind in list_by_bot and list_due.
        let valid_wait = BotWait {
            id: BotWaitId::new(),
            bot_id: bot.id.clone(),
            session_id: home_session.id.clone(),
            item_id: None,
            kind: BotWaitKind::CheckBack,
            trigger: serde_json::json!({}),
            prompt: "Check back later".to_string(),
            attempt: 0,
            max_attempts: 2,
            due_at_ms: now - 1_000,
            status: BotWaitStatus::Pending,
            created_at_ms: now - 2_000,
            updated_at_ms: now - 2_000,
        };
        BotWaitRepository::insert(&conn, &valid_wait).unwrap();
        let future_wait_id = BotWaitId::new();
        conn.execute(
            "INSERT INTO bot_waits (
                id, bot_id, session_id, item_id, kind, trigger_json, prompt,
                attempt, max_attempts, due_at_ms, status, created_at_ms, updated_at_ms
            ) VALUES (?1, ?2, ?3, NULL, 'future_wait_kind_v99', '{}', 'future wait', 0, 2, ?4, 'pending', ?4, ?4)",
            params![
                future_wait_id.as_str(),
                bot.id.as_str(),
                home_session.id.as_str(),
                now - 500,
            ],
        )
        .unwrap();

        let waits = BotWaitRepository::list_by_bot(&conn, &bot.id, true)
            .expect("list_by_bot must skip unrecognized future wait kinds");
        assert_eq!(waits.len(), 1);
        assert_eq!(waits[0].id, valid_wait.id);

        let due = BotWaitRepository::list_due(&conn, now, 10)
            .expect("list_due must skip unrecognized future wait kinds");
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, valid_wait.id);
    }
}
