//! Persistence for Intelligent UI declarative surfaces in `vibex.db` (schema migration 93).
//!
//! Stores authoritative surface state, revision history, and atomic CAS
//! settlement records for `UiSurface` timeline cards across desktop, mobile,
//! terminal, and IM clients.

use crate::CachedConnectionExt as _;
use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use vibex_core::{
    CorrelationId, DeviceId, TimelineItemId, UiHtmlSurfaceMeta, UiInteractionMode,
    UiResolutionKind, UiSpecDocument, UiSurfaceId, UiSurfaceMode, UiSurfacePayload,
    UiSurfaceStatus, VibexError, VibexResult, VibexSessionId, unix_timestamp_ms,
};

use crate::{
    AppliedMigrations, enum_from_db_sql, enum_to_db, json_to_db, optional_json_from_db_sql,
    parse_id_sql, parse_optional_id_sql, storage_err,
};

const UI_SURFACE_TABLES: &[&str] = &["ui_surfaces", "ui_surface_revisions"];

const UI_SURFACE_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS ui_surfaces (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES agent_sessions(session_id) ON DELETE CASCADE,
    turn_id TEXT,
    mode TEXT NOT NULL,
    interaction TEXT NOT NULL,
    status TEXT NOT NULL,
    title TEXT NOT NULL,
    subtitle TEXT,
    origin_label TEXT NOT NULL DEFAULT 'Agent UI',
    revision INTEGER NOT NULL DEFAULT 1,
    spec_json TEXT,
    html_meta_json TEXT,
    fallback_markdown TEXT NOT NULL,
    timeline_item_id TEXT,
    resolution_kind TEXT,
    resolution_action_id TEXT,
    resolution_values_json TEXT,
    resolution_summary TEXT,
    resolved_by_device_id TEXT,
    resolved_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_ui_surfaces_session_updated
    ON ui_surfaces(session_id, updated_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_ui_surfaces_session_status
    ON ui_surfaces(session_id, status);

CREATE TABLE IF NOT EXISTS ui_surface_revisions (
    surface_id TEXT NOT NULL REFERENCES ui_surfaces(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    spec_json TEXT,
    fallback_markdown TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (surface_id, revision)
);
"#;

fn ui_surface_tables_present(conn: &Connection) -> VibexResult<bool> {
    for table in UI_SURFACE_TABLES {
        let present: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                params![table],
                |row| row.get(0),
            )
            .map_err(storage_err(
                "migration_check_failed",
                "failed to verify ui_surface tables",
            ))?;
        if !present {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Schema migration `93:ui_surfaces`.
pub(crate) fn apply_ui_surfaces(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 93;
    const NAME: &str = "ui_surfaces";
    if migrations.contains(VERSION) && ui_surface_tables_present(conn)? {
        return Ok(());
    }
    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start ui_surfaces migration",
    ))?;
    tx.execute_batch(UI_SURFACE_SCHEMA_SQL)
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to apply ui_surfaces migration",
        ))?;
    let now_ms = unix_timestamp_ms();
    let already_recorded = migrations.contains(VERSION);
    if !already_recorded {
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
            params![VERSION, NAME, now_ms],
        )
        .map_err(storage_err(
            "migration_record_failed",
            "failed to record ui_surfaces migration",
        ))?;
    }
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit ui_surfaces migration",
    ))?;
    if !already_recorded {
        migrations.record(VERSION, NAME);
    }
    Ok(())
}

fn ui_surfaces_has_column(conn: &Connection, column: &str) -> VibexResult<bool> {
    let mut stmt = conn
        .prepare("PRAGMA table_info(ui_surfaces)")
        .map_err(storage_err(
            "migration_check_failed",
            "failed to inspect ui_surfaces columns",
        ))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(storage_err(
            "migration_check_failed",
            "failed to iterate ui_surfaces columns",
        ))?;
    for name in rows {
        if name.map_err(storage_err(
            "migration_check_failed",
            "failed to read ui_surfaces column name",
        ))? == column
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Schema migration `94:ui_surfaces_pin` adding `pinned` and `pinned_at_ms`
/// columns for Saved / Pinned UI views.
pub(crate) fn apply_ui_surfaces_pin(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 94;
    const NAME: &str = "ui_surfaces_pin";
    let has_pinned = ui_surfaces_has_column(conn, "pinned")?;
    let has_pinned_at = ui_surfaces_has_column(conn, "pinned_at_ms")?;
    if migrations.contains(VERSION) && has_pinned && has_pinned_at {
        return Ok(());
    }
    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start ui_surfaces_pin migration",
    ))?;
    if !has_pinned {
        tx.execute(
            "ALTER TABLE ui_surfaces ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add ui_surfaces.pinned column",
        ))?;
    }
    if !has_pinned_at {
        tx.execute(
            "ALTER TABLE ui_surfaces ADD COLUMN pinned_at_ms INTEGER",
            [],
        )
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to add ui_surfaces.pinned_at_ms column",
        ))?;
    }
    tx.execute(
        "CREATE INDEX IF NOT EXISTS idx_ui_surfaces_session_pinned \
         ON ui_surfaces(session_id, pinned, pinned_at_ms DESC)",
        [],
    )
    .map_err(storage_err(
        "migration_apply_failed",
        "failed to create idx_ui_surfaces_session_pinned index",
    ))?;
    let now_ms = unix_timestamp_ms();
    let already_recorded = migrations.contains(VERSION);
    if !already_recorded {
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
            params![VERSION, NAME, now_ms],
        )
        .map_err(storage_err(
            "migration_record_failed",
            "failed to record ui_surfaces_pin migration",
        ))?;
    }
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit ui_surfaces_pin migration",
    ))?;
    if !already_recorded {
        migrations.record(VERSION, NAME);
    }
    Ok(())
}

/// Authoritative persisted row for one UI surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSurfaceRecord {
    pub id: UiSurfaceId,
    pub session_id: VibexSessionId,
    pub turn_id: Option<CorrelationId>,
    pub mode: UiSurfaceMode,
    pub interaction: UiInteractionMode,
    pub status: UiSurfaceStatus,
    pub title: String,
    pub subtitle: Option<String>,
    pub origin_label: String,
    pub revision: u32,
    pub spec: Option<UiSpecDocument>,
    pub html_meta: Option<UiHtmlSurfaceMeta>,
    pub fallback_markdown: String,
    pub timeline_item_id: Option<TimelineItemId>,
    pub resolution_kind: Option<UiResolutionKind>,
    pub resolution_action_id: Option<String>,
    pub resolution_values: BTreeMap<String, Value>,
    pub resolution_summary: Option<String>,
    pub resolved_by_device_id: Option<DeviceId>,
    pub resolved_at_ms: Option<i64>,
    pub pinned: bool,
    pub pinned_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl UiSurfaceRecord {
    pub fn to_payload(&self) -> UiSurfacePayload {
        UiSurfacePayload {
            surface_id: self.id.clone(),
            revision: self.revision,
            mode: self.mode,
            interaction: self.interaction,
            status: self.status,
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
            origin_label: self.origin_label.clone(),
            spec: self.spec.clone(),
            html_meta: self.html_meta.clone(),
            fallback_markdown: self.fallback_markdown.clone(),
            pinned: self.pinned,
        }
    }
}

/// Parameters for an atomic CAS settlement or passive action update.
#[derive(Debug, Clone)]
pub struct UiSurfaceSettleCasRequest {
    pub surface_id: UiSurfaceId,
    pub expected_revision: Option<u32>,
    pub next_status: UiSurfaceStatus,
    pub resolution_kind: UiResolutionKind,
    pub action_id: Option<String>,
    pub values: BTreeMap<String, Value>,
    pub summary: String,
    pub resolved_by_device_id: Option<DeviceId>,
}

/// Outcome of an atomic CAS settlement attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiSurfaceSettleOutcome {
    Settled(UiSurfaceRecord),
    AlreadySettled(UiSurfaceRecord),
    RevisionMismatch { current: UiSurfaceRecord },
    NotFound,
}

/// Input for updating an existing UI surface in place (creating a new revision).
#[derive(Debug, Clone)]
pub struct UiSurfaceRevisionUpdate {
    pub surface_id: UiSurfaceId,
    pub title: Option<String>,
    pub subtitle: Option<Option<String>>,
    pub spec: Option<UiSpecDocument>,
    pub html_meta: Option<UiHtmlSurfaceMeta>,
    pub fallback_markdown: Option<String>,
    pub status: Option<UiSurfaceStatus>,
}

pub struct UiSurfaceRepository;

const SELECT_SURFACE_COLUMNS: &str = "
    id,
    session_id,
    turn_id,
    mode,
    interaction,
    status,
    title,
    subtitle,
    origin_label,
    revision,
    spec_json,
    html_meta_json,
    fallback_markdown,
    timeline_item_id,
    resolution_kind,
    resolution_action_id,
    resolution_values_json,
    resolution_summary,
    resolved_by_device_id,
    resolved_at_ms,
    pinned,
    pinned_at_ms,
    created_at_ms,
    updated_at_ms
";

impl UiSurfaceRepository {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<UiSurfaceRecord> {
        let id = parse_id_sql(row.get::<_, String>(0)?, UiSurfaceId::parse)?;
        let session_id = parse_id_sql(row.get::<_, String>(1)?, VibexSessionId::parse)?;
        let turn_id =
            parse_optional_id_sql(row.get::<_, Option<String>>(2)?, CorrelationId::parse)?;
        let mode: UiSurfaceMode = enum_from_db_sql(row.get::<_, String>(3)?)?;
        let interaction: UiInteractionMode = enum_from_db_sql(row.get::<_, String>(4)?)?;
        let status: UiSurfaceStatus = enum_from_db_sql(row.get::<_, String>(5)?)?;
        let title: String = row.get(6)?;
        let subtitle: Option<String> = row.get(7)?;
        let origin_label: String = row.get(8)?;
        let revision: u32 = row.get(9)?;
        let spec: Option<UiSpecDocument> =
            optional_json_from_db_sql(row.get::<_, Option<String>>(10)?)?;
        let html_meta: Option<UiHtmlSurfaceMeta> =
            optional_json_from_db_sql(row.get::<_, Option<String>>(11)?)?;
        let fallback_markdown: String = row.get(12)?;
        let timeline_item_id =
            parse_optional_id_sql(row.get::<_, Option<String>>(13)?, TimelineItemId::parse)?;
        let resolution_kind: Option<UiResolutionKind> = match row.get::<_, Option<String>>(14)? {
            Some(raw) => Some(enum_from_db_sql(raw)?),
            None => None,
        };
        let resolution_action_id: Option<String> = row.get(15)?;
        let resolution_values: BTreeMap<String, Value> =
            optional_json_from_db_sql(row.get::<_, Option<String>>(16)?)?.unwrap_or_default();
        let resolution_summary: Option<String> = row.get(17)?;
        let resolved_by_device_id =
            parse_optional_id_sql(row.get::<_, Option<String>>(18)?, DeviceId::parse)?;
        let resolved_at_ms: Option<i64> = row.get(19)?;
        let pinned: bool = row.get::<_, i64>(20)? != 0;
        let pinned_at_ms: Option<i64> = row.get(21)?;
        let created_at_ms: i64 = row.get(22)?;
        let updated_at_ms: i64 = row.get(23)?;

        Ok(UiSurfaceRecord {
            id,
            session_id,
            turn_id,
            mode,
            interaction,
            status,
            title,
            subtitle,
            origin_label,
            revision,
            spec,
            html_meta,
            fallback_markdown,
            timeline_item_id,
            resolution_kind,
            resolution_action_id,
            resolution_values,
            resolution_summary,
            resolved_by_device_id,
            resolved_at_ms,
            pinned,
            pinned_at_ms,
            created_at_ms,
            updated_at_ms,
        })
    }

    pub fn insert_surface(
        conn: &mut Connection,
        session_id: &VibexSessionId,
        turn_id: Option<&CorrelationId>,
        timeline_item_id: Option<&TimelineItemId>,
        payload: &UiSurfacePayload,
    ) -> VibexResult<UiSurfaceRecord> {
        let now_ms = unix_timestamp_ms();
        let mode_str = enum_to_db(&payload.mode)?;
        let interaction_str = enum_to_db(&payload.interaction)?;
        let status_str = enum_to_db(&payload.status)?;
        let spec_json = payload.spec.as_ref().map(json_to_db).transpose()?;
        let html_meta_json = payload.html_meta.as_ref().map(json_to_db).transpose()?;

        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "ui_surface_tx_failed",
                "failed to start ui_surface insert transaction",
            ))?;

        tx.execute_cached(
            "
            INSERT INTO ui_surfaces (
                id, session_id, turn_id, mode, interaction, status, title, subtitle,
                origin_label, revision, spec_json, html_meta_json, fallback_markdown,
                timeline_item_id, created_at_ms, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
            ",
            params![
                payload.surface_id.as_str(),
                session_id.as_str(),
                turn_id.map(CorrelationId::as_str),
                mode_str,
                interaction_str,
                status_str,
                payload.title,
                payload.subtitle,
                payload.origin_label,
                payload.revision,
                spec_json,
                html_meta_json,
                payload.fallback_markdown,
                timeline_item_id.map(TimelineItemId::as_str),
                now_ms,
                now_ms,
            ],
        )
        .map_err(storage_err(
            "ui_surface_insert_failed",
            "failed to insert ui_surface record",
        ))?;

        tx.execute_cached(
            "
            INSERT INTO ui_surface_revisions (
                surface_id, revision, spec_json, fallback_markdown, created_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5)
            ",
            params![
                payload.surface_id.as_str(),
                payload.revision,
                spec_json,
                payload.fallback_markdown,
                now_ms,
            ],
        )
        .map_err(storage_err(
            "ui_surface_revision_insert_failed",
            "failed to insert initial ui_surface revision",
        ))?;

        let record = tx
            .query_row_cached_fixed_sql(
                &format!("SELECT {SELECT_SURFACE_COLUMNS} FROM ui_surfaces WHERE id = ?1"),
                params![payload.surface_id.as_str()],
                Self::from_row,
            )
            .map_err(storage_err(
                "ui_surface_fetch_failed",
                "failed to read inserted ui_surface record",
            ))?;

        tx.commit().map_err(storage_err(
            "ui_surface_commit_failed",
            "failed to commit ui_surface insert",
        ))?;
        Ok(record)
    }

    pub fn update_surface_revision(
        conn: &mut Connection,
        update: UiSurfaceRevisionUpdate,
    ) -> VibexResult<UiSurfaceRecord> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "ui_surface_tx_failed",
                "failed to start ui_surface update transaction",
            ))?;

        let existing = tx
            .query_row_cached_fixed_sql(
                &format!("SELECT {SELECT_SURFACE_COLUMNS} FROM ui_surfaces WHERE id = ?1"),
                params![update.surface_id.as_str()],
                Self::from_row,
            )
            .optional()
            .map_err(storage_err(
                "ui_surface_fetch_failed",
                "failed to load ui_surface for revision update",
            ))?
            .ok_or_else(|| {
                VibexError::validation(
                    "ui_surface_not_found",
                    format!("UI surface `{}` does not exist", update.surface_id),
                )
            })?;

        let next_revision = existing.revision.saturating_add(1);
        let next_title = update.title.unwrap_or(existing.title);
        let next_subtitle = match update.subtitle {
            Some(subtitle) => subtitle,
            None => existing.subtitle,
        };
        let next_spec = update.spec.or(existing.spec);
        let next_html_meta = update.html_meta.or(existing.html_meta);
        let next_fallback = update
            .fallback_markdown
            .unwrap_or(existing.fallback_markdown);
        let next_status = update.status.unwrap_or(existing.status);
        let status_str = enum_to_db(&next_status)?;
        let spec_json = next_spec.as_ref().map(json_to_db).transpose()?;
        let html_meta_json = next_html_meta.as_ref().map(json_to_db).transpose()?;
        let now_ms = unix_timestamp_ms();

        tx.execute_cached(
            "
            UPDATE ui_surfaces
               SET title = ?1,
                   subtitle = ?2,
                   revision = ?3,
                   spec_json = ?4,
                   html_meta_json = ?5,
                   fallback_markdown = ?6,
                   status = ?7,
                   updated_at_ms = ?8
             WHERE id = ?9
            ",
            params![
                next_title,
                next_subtitle,
                next_revision,
                spec_json,
                html_meta_json,
                next_fallback,
                status_str,
                now_ms,
                update.surface_id.as_str(),
            ],
        )
        .map_err(storage_err(
            "ui_surface_update_failed",
            "failed to update ui_surface revision",
        ))?;

        tx.execute_cached(
            "
            INSERT INTO ui_surface_revisions (
                surface_id, revision, spec_json, fallback_markdown, created_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5)
            ",
            params![
                update.surface_id.as_str(),
                next_revision,
                spec_json,
                next_fallback,
                now_ms,
            ],
        )
        .map_err(storage_err(
            "ui_surface_revision_insert_failed",
            "failed to insert ui_surface revision row",
        ))?;

        let record = tx
            .query_row_cached_fixed_sql(
                &format!("SELECT {SELECT_SURFACE_COLUMNS} FROM ui_surfaces WHERE id = ?1"),
                params![update.surface_id.as_str()],
                Self::from_row,
            )
            .map_err(storage_err(
                "ui_surface_fetch_failed",
                "failed to read updated ui_surface record",
            ))?;

        tx.commit().map_err(storage_err(
            "ui_surface_commit_failed",
            "failed to commit ui_surface update",
        ))?;
        Ok(record)
    }

    pub fn get_surface(
        conn: &Connection,
        surface_id: &UiSurfaceId,
    ) -> VibexResult<Option<UiSurfaceRecord>> {
        conn.query_row_cached_fixed_sql(
            &format!("SELECT {SELECT_SURFACE_COLUMNS} FROM ui_surfaces WHERE id = ?1"),
            params![surface_id.as_str()],
            Self::from_row,
        )
        .optional()
        .map_err(storage_err(
            "ui_surface_fetch_failed",
            "failed to load ui_surface record",
        ))
    }

    pub fn list_session_surfaces(
        conn: &Connection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Vec<UiSurfaceRecord>> {
        let mut stmt = conn
            .prepare_cached(&format!(
                "SELECT {SELECT_SURFACE_COLUMNS} FROM ui_surfaces \
                 WHERE session_id = ?1 ORDER BY created_at_ms ASC, id ASC"
            ))
            .map_err(storage_err(
                "ui_surface_list_failed",
                "failed to prepare list_session_surfaces",
            ))?;
        let rows = stmt
            .query_map(params![session_id.as_str()], Self::from_row)
            .map_err(storage_err(
                "ui_surface_list_failed",
                "failed to query session ui_surfaces",
            ))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err(
            "ui_surface_list_failed",
            "failed to decode session ui_surfaces",
        ))
    }

    pub fn list_waiting_surfaces(
        conn: &Connection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Vec<UiSurfaceRecord>> {
        let waiting = enum_to_db(&UiSurfaceStatus::Waiting)?;
        let mut stmt = conn
            .prepare_cached(&format!(
                "SELECT {SELECT_SURFACE_COLUMNS} FROM ui_surfaces \
                 WHERE session_id = ?1 AND status = ?2 ORDER BY created_at_ms ASC, id ASC"
            ))
            .map_err(storage_err(
                "ui_surface_list_failed",
                "failed to prepare list_waiting_surfaces",
            ))?;
        let rows = stmt
            .query_map(params![session_id.as_str(), waiting], Self::from_row)
            .map_err(storage_err(
                "ui_surface_list_failed",
                "failed to query waiting ui_surfaces",
            ))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err(
            "ui_surface_list_failed",
            "failed to decode waiting ui_surfaces",
        ))
    }

    pub fn settle_surface_cas(
        conn: &mut Connection,
        request: UiSurfaceSettleCasRequest,
    ) -> VibexResult<UiSurfaceSettleOutcome> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "ui_surface_tx_failed",
                "failed to start ui_surface settle transaction",
            ))?;

        let Some(existing) = tx
            .query_row_cached_fixed_sql(
                &format!("SELECT {SELECT_SURFACE_COLUMNS} FROM ui_surfaces WHERE id = ?1"),
                params![request.surface_id.as_str()],
                Self::from_row,
            )
            .optional()
            .map_err(storage_err(
                "ui_surface_fetch_failed",
                "failed to load ui_surface for settlement",
            ))?
        else {
            return Ok(UiSurfaceSettleOutcome::NotFound);
        };

        if matches!(
            existing.status,
            UiSurfaceStatus::Settled | UiSurfaceStatus::Dismissed | UiSurfaceStatus::Error
        ) {
            return Ok(UiSurfaceSettleOutcome::AlreadySettled(existing));
        }

        if let Some(expected_rev) = request.expected_revision
            && expected_rev != existing.revision
        {
            return Ok(UiSurfaceSettleOutcome::RevisionMismatch { current: existing });
        }

        let next_status_str = enum_to_db(&request.next_status)?;
        let resolution_kind_str = enum_to_db(&request.resolution_kind)?;
        let values_json = if request.values.is_empty() {
            None
        } else {
            Some(json_to_db(&request.values)?)
        };
        let now_ms = unix_timestamp_ms();
        let current_status_str = enum_to_db(&existing.status)?;

        let updated = tx
            .execute_cached(
                "
                UPDATE ui_surfaces
                   SET status = ?1,
                       resolution_kind = ?2,
                       resolution_action_id = ?3,
                       resolution_values_json = ?4,
                       resolution_summary = ?5,
                       resolved_by_device_id = ?6,
                       resolved_at_ms = ?7,
                       updated_at_ms = ?8
                 WHERE id = ?9
                   AND revision = ?10
                   AND status = ?11
                ",
                params![
                    next_status_str,
                    resolution_kind_str,
                    request.action_id,
                    values_json,
                    request.summary,
                    request.resolved_by_device_id.as_ref().map(DeviceId::as_str),
                    now_ms,
                    now_ms,
                    request.surface_id.as_str(),
                    existing.revision,
                    current_status_str,
                ],
            )
            .map_err(storage_err(
                "ui_surface_settle_failed",
                "failed to settle ui_surface",
            ))?;

        let record = tx
            .query_row_cached_fixed_sql(
                &format!("SELECT {SELECT_SURFACE_COLUMNS} FROM ui_surfaces WHERE id = ?1"),
                params![request.surface_id.as_str()],
                Self::from_row,
            )
            .map_err(storage_err(
                "ui_surface_fetch_failed",
                "failed to read settled ui_surface",
            ))?;

        tx.commit().map_err(storage_err(
            "ui_surface_commit_failed",
            "failed to commit ui_surface settlement",
        ))?;

        if updated == 0 {
            Ok(UiSurfaceSettleOutcome::AlreadySettled(record))
        } else {
            Ok(UiSurfaceSettleOutcome::Settled(record))
        }
    }

    pub fn dismiss_waiting_surfaces_for_session(
        conn: &mut Connection,
        session_id: &VibexSessionId,
        reason_summary: &str,
    ) -> VibexResult<Vec<UiSurfaceRecord>> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "ui_surface_tx_failed",
                "failed to start dismiss_waiting_surfaces transaction",
            ))?;

        let waiting_str = enum_to_db(&UiSurfaceStatus::Waiting)?;
        let dismissed_str = enum_to_db(&UiSurfaceStatus::Dismissed)?;
        let dismiss_kind_str = enum_to_db(&UiResolutionKind::Dismiss)?;
        let now_ms = unix_timestamp_ms();

        let waiting_ids: Vec<String> = {
            let mut stmt = tx
                .prepare_cached(
                    "SELECT id FROM ui_surfaces WHERE session_id = ?1 AND status = ?2 ORDER BY created_at_ms ASC, id ASC",
                )
                .map_err(storage_err(
                    "ui_surface_list_failed",
                    "failed to query waiting ui_surface ids",
                ))?;
            let rows = stmt
                .query_map(params![session_id.as_str(), waiting_str], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(storage_err(
                    "ui_surface_list_failed",
                    "failed to read waiting ui_surface ids",
                ))?;
            rows.collect::<Result<Vec<_>, _>>().map_err(storage_err(
                "ui_surface_list_failed",
                "failed to collect waiting ui_surface ids",
            ))?
        };

        if waiting_ids.is_empty() {
            return Ok(Vec::new());
        }

        let mut dismissed = Vec::with_capacity(waiting_ids.len());
        for surface_id in waiting_ids {
            let changed = tx
                .execute_cached(
                    "
                    UPDATE ui_surfaces
                       SET status = ?1,
                           resolution_kind = ?2,
                           resolution_summary = ?3,
                           resolved_at_ms = ?4,
                           updated_at_ms = ?5
                     WHERE id = ?6 AND status = ?7
                    ",
                    params![
                        dismissed_str,
                        dismiss_kind_str,
                        reason_summary,
                        now_ms,
                        now_ms,
                        surface_id,
                        waiting_str,
                    ],
                )
                .map_err(storage_err(
                    "ui_surface_dismiss_failed",
                    "failed to dismiss waiting ui_surface",
                ))?;
            if changed > 0 {
                let record = tx
                    .query_row_cached_fixed_sql(
                        &format!("SELECT {SELECT_SURFACE_COLUMNS} FROM ui_surfaces WHERE id = ?1"),
                        params![surface_id],
                        Self::from_row,
                    )
                    .map_err(storage_err(
                        "ui_surface_fetch_failed",
                        "failed to read dismissed ui_surface",
                    ))?;
                dismissed.push(record);
            }
        }

        tx.commit().map_err(storage_err(
            "ui_surface_commit_failed",
            "failed to commit dismiss_waiting_surfaces",
        ))?;

        Ok(dismissed)
    }

    pub fn set_pinned(
        conn: &mut Connection,
        surface_id: &UiSurfaceId,
        pinned: bool,
    ) -> VibexResult<Option<UiSurfaceRecord>> {
        let now_ms = unix_timestamp_ms();
        let pinned_int: i64 = if pinned { 1 } else { 0 };
        let pinned_at_ms: Option<i64> = if pinned { Some(now_ms) } else { None };
        let changed = conn
            .execute_cached(
                "UPDATE ui_surfaces \
                 SET pinned = ?1, pinned_at_ms = ?2, updated_at_ms = ?3 \
                 WHERE id = ?4",
                params![pinned_int, pinned_at_ms, now_ms, surface_id.as_str()],
            )
            .map_err(storage_err(
                "ui_surface_pin_failed",
                "failed to update ui_surface pinned state",
            ))?;
        if changed == 0 {
            return Ok(None);
        }
        Self::get_surface(conn, surface_id)
    }

    pub fn list_pinned_surfaces(
        conn: &Connection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Vec<UiSurfaceRecord>> {
        let mut stmt = conn
            .prepare_cached(&format!(
                "SELECT {SELECT_SURFACE_COLUMNS} FROM ui_surfaces \
                 WHERE session_id = ?1 AND pinned = 1 \
                 ORDER BY pinned_at_ms DESC, updated_at_ms DESC, id ASC"
            ))
            .map_err(storage_err(
                "ui_surface_list_pinned_failed",
                "failed to prepare list_pinned_surfaces",
            ))?;
        let rows = stmt
            .query_map(params![session_id.as_str()], Self::from_row)
            .map_err(storage_err(
                "ui_surface_list_pinned_failed",
                "failed to query pinned ui_surfaces",
            ))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err(
            "ui_surface_list_pinned_failed",
            "failed to decode pinned ui_surfaces",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CURRENT_SCHEMA_VERSION, SessionRepository, WorkspaceRepository, apply_migrations,
        current_schema_version, open_database,
    };
    use vibex_core::{
        AgentId, AgentSession, AgentSessionSafety, AgentSessionState, SessionToolSettings,
        SessionTransport, UiGap, UiNode, UiNodeKind, UiStackDirection, WorkspaceMode,
    };

    fn seed_session(conn: &Connection, workspace_dir: &std::path::Path) -> VibexSessionId {
        let (project, workspace) =
            WorkspaceRepository::ensure(conn, workspace_dir, WorkspaceMode::CurrentCheckout)
                .expect("ensure workspace");
        let session_id = VibexSessionId::new();
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: session_id.clone(),
            title: "UI surface test".to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").expect("agent id"),
            transport: SessionTransport::Acp,
            terminal: None,
            tools: SessionToolSettings::default(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
        };
        SessionRepository::insert(conn, &session).expect("insert session");
        session_id
    }

    fn sample_payload(interaction: UiInteractionMode, status: UiSurfaceStatus) -> UiSurfacePayload {
        UiSurfacePayload {
            surface_id: UiSurfaceId::new(),
            revision: 1,
            mode: UiSurfaceMode::Spec,
            interaction,
            status,
            title: "Choose migration plan".to_string(),
            subtitle: Some("Pick one target".to_string()),
            origin_label: "Agent UI".to_string(),
            spec: Some(UiSpecDocument {
                version: 1,
                root: UiNode {
                    id: "root".to_string(),
                    kind: UiNodeKind::Stack {
                        direction: UiStackDirection::Vertical,
                        gap: UiGap::Md,
                        children: vec![UiNode {
                            id: "summary".to_string(),
                            kind: UiNodeKind::Text {
                                text: "Ready to run".to_string(),
                                tone: Default::default(),
                                emphasis: false,
                                monospace: false,
                            },
                        }],
                    },
                },
            }),
            html_meta: None,
            fallback_markdown: "**Choose migration plan**\n\nReady to run".to_string(),
            pinned: false,
        }
    }

    #[test]
    fn ui_surface_insert_update_and_cas_settlement() {
        let dir = std::env::temp_dir().join(format!("vibex-db-uisurf-{}", UiSurfaceId::new()));
        let workspace_dir = dir.join("ws");
        std::fs::create_dir_all(&workspace_dir).expect("create temp dir");
        let db_path = dir.join("vibex.db");
        let mut conn = open_database(&db_path).expect("open db");
        apply_migrations(&mut conn).expect("apply migrations");
        assert_eq!(
            current_schema_version(&conn).expect("schema version"),
            CURRENT_SCHEMA_VERSION
        );

        let session_id = seed_session(&conn, &workspace_dir);
        let payload = sample_payload(UiInteractionMode::Blocking, UiSurfaceStatus::Waiting);
        let inserted =
            UiSurfaceRepository::insert_surface(&mut conn, &session_id, None, None, &payload)
                .expect("insert surface");
        assert_eq!(inserted.revision, 1);
        assert_eq!(inserted.status, UiSurfaceStatus::Waiting);
        assert!(!inserted.pinned);

        let pinned = UiSurfaceRepository::set_pinned(&mut conn, &inserted.id, true)
            .expect("pin surface")
            .expect("surface exists");
        assert!(pinned.pinned);
        assert!(pinned.pinned_at_ms.is_some());
        let listed =
            UiSurfaceRepository::list_pinned_surfaces(&conn, &session_id).expect("list pinned");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, inserted.id);

        let unpinned = UiSurfaceRepository::set_pinned(&mut conn, &inserted.id, false)
            .expect("unpin surface")
            .expect("surface exists");
        assert!(!unpinned.pinned);
        assert!(unpinned.pinned_at_ms.is_none());
        assert!(
            UiSurfaceRepository::list_pinned_surfaces(&conn, &session_id)
                .expect("list pinned after unpin")
                .is_empty()
        );

        let updated = UiSurfaceRepository::update_surface_revision(
            &mut conn,
            UiSurfaceRevisionUpdate {
                surface_id: inserted.id.clone(),
                title: Some("Choose migration plan v2".to_string()),
                subtitle: None,
                spec: None,
                html_meta: None,
                fallback_markdown: Some("Updated markdown".to_string()),
                status: None,
            },
        )
        .expect("update revision");
        assert_eq!(updated.revision, 2);
        assert_eq!(updated.title, "Choose migration plan v2");

        let mismatch = UiSurfaceRepository::settle_surface_cas(
            &mut conn,
            UiSurfaceSettleCasRequest {
                surface_id: inserted.id.clone(),
                expected_revision: Some(1),
                next_status: UiSurfaceStatus::Settled,
                resolution_kind: UiResolutionKind::Submit,
                action_id: Some("confirm".to_string()),
                values: BTreeMap::from([("env".to_string(), Value::String("staging".to_string()))]),
                summary: "Submitted (env=staging)".to_string(),
                resolved_by_device_id: None,
            },
        )
        .expect("cas mismatch");
        assert!(matches!(
            mismatch,
            UiSurfaceSettleOutcome::RevisionMismatch { .. }
        ));

        let settled = UiSurfaceRepository::settle_surface_cas(
            &mut conn,
            UiSurfaceSettleCasRequest {
                surface_id: inserted.id.clone(),
                expected_revision: Some(2),
                next_status: UiSurfaceStatus::Settled,
                resolution_kind: UiResolutionKind::Submit,
                action_id: Some("confirm".to_string()),
                values: BTreeMap::from([("env".to_string(), Value::String("staging".to_string()))]),
                summary: "Submitted (env=staging)".to_string(),
                resolved_by_device_id: None,
            },
        )
        .expect("cas settle");
        assert!(matches!(settled, UiSurfaceSettleOutcome::Settled(_)));

        let second = UiSurfaceRepository::settle_surface_cas(
            &mut conn,
            UiSurfaceSettleCasRequest {
                surface_id: inserted.id.clone(),
                expected_revision: Some(2),
                next_status: UiSurfaceStatus::Dismissed,
                resolution_kind: UiResolutionKind::Dismiss,
                action_id: None,
                values: BTreeMap::new(),
                summary: "Dismissed".to_string(),
                resolved_by_device_id: None,
            },
        )
        .expect("second cas");
        assert!(matches!(second, UiSurfaceSettleOutcome::AlreadySettled(_)));

        let waiting_payload = sample_payload(UiInteractionMode::Blocking, UiSurfaceStatus::Waiting);
        UiSurfaceRepository::insert_surface(&mut conn, &session_id, None, None, &waiting_payload)
            .expect("insert waiting surface");
        let dismissed = UiSurfaceRepository::dismiss_waiting_surfaces_for_session(
            &mut conn,
            &session_id,
            "Dismissed because user sent a new message",
        )
        .expect("dismiss waiting");
        assert_eq!(dismissed.len(), 1);
        assert_eq!(dismissed[0].id, waiting_payload.surface_id);
        assert_eq!(dismissed[0].status, UiSurfaceStatus::Dismissed);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
