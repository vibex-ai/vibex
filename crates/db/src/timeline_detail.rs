//! The full text of a tool call, kept beside its timeline row.
//!
//! A timeline row cuts a tool's input and output to a few kilobytes, so pages,
//! live events and remote snapshots stay small. When a tool says more than
//! that, the event carries an [`AgentEventFullDetail`]; the writers in this
//! crate move it into `agent_timeline_item_details` and leave
//! `has_full_detail` on the row. A reader that opens the activity gets it back
//! through [`TimelineDetailRepository::fetch`].
//!
//! Rows go when their timeline item or session goes (`ON DELETE CASCADE`), so
//! deleting a session, rewinding its timeline or compacting its updates
//! cleans the details with them. A local fork copies them with its rows; a
//! session cloned from another instance starts without them, and its rows
//! drop the marker and keep their bounded text.

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use vibex_core::{AgentEventFullDetail, TimelineItemId, VibexResult, VibexSessionId};

use crate::{
    AppliedMigrations, CachedConnectionExt as _, json_from_db_sql, json_to_db, storage_err,
    unix_timestamp_ms,
};

const VERSION: i64 = 110;
const NAME: &str = "timeline_item_details";

pub(crate) fn apply_timeline_item_details(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    if migrations.contains(VERSION) {
        return Ok(());
    }
    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start the timeline detail migration transaction",
    ))?;
    tx.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS agent_timeline_item_details (
            timeline_item_id TEXT PRIMARY KEY
                REFERENCES agent_timeline_items(timeline_item_id) ON DELETE CASCADE,
            session_id TEXT NOT NULL
                REFERENCES agent_sessions(session_id) ON DELETE CASCADE,
            detail_json TEXT NOT NULL,
            byte_len INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_agent_timeline_item_details_session
            ON agent_timeline_item_details(session_id);
        ",
    )
    .map_err(storage_err(
        "migration_apply_failed",
        "failed to create the timeline detail table",
    ))?;
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record the timeline detail migration",
    ))?;
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit the timeline detail migration",
    ))?;
    migrations.record(VERSION, NAME);
    Ok(())
}

pub struct TimelineDetailRepository;

impl TimelineDetailRepository {
    /// Stores `detail` for an item, folded over what an earlier update of the
    /// same item stored.
    pub(crate) fn upsert(
        tx: &Transaction<'_>,
        session_id: &VibexSessionId,
        item_id: &TimelineItemId,
        detail: AgentEventFullDetail,
    ) -> VibexResult<()> {
        let merged = match Self::fetch(tx, item_id)? {
            Some(mut stored) => {
                stored.merge(detail);
                stored
            }
            None => detail,
        };
        Self::write(tx, session_id, item_id, &merged)
    }

    /// Stores `detail` for an item just written, which has none stored yet:
    /// there is nothing to read back and fold over.
    pub(crate) fn insert(
        tx: &Transaction<'_>,
        session_id: &VibexSessionId,
        item_id: &TimelineItemId,
        detail: AgentEventFullDetail,
    ) -> VibexResult<()> {
        Self::write(tx, session_id, item_id, &detail)
    }

    fn write(
        tx: &Transaction<'_>,
        session_id: &VibexSessionId,
        item_id: &TimelineItemId,
        detail: &AgentEventFullDetail,
    ) -> VibexResult<()> {
        if detail.is_empty() {
            return Ok(());
        }
        let json = json_to_db(detail)?;
        tx.execute_cached(
            "
            INSERT INTO agent_timeline_item_details (
                timeline_item_id, session_id, detail_json, byte_len, updated_at_ms
            )
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(timeline_item_id) DO UPDATE SET
                detail_json = excluded.detail_json,
                byte_len = excluded.byte_len,
                updated_at_ms = excluded.updated_at_ms
            ",
            params![
                item_id.as_str(),
                session_id.as_str(),
                json,
                i64::try_from(json.len()).unwrap_or(i64::MAX),
                unix_timestamp_ms()
            ],
        )
        .map_err(storage_err(
            "timeline_detail_write_failed",
            "failed to store the tool call's full detail",
        ))?;
        Ok(())
    }

    /// The full detail stored for an item, if any.
    pub fn fetch(
        conn: &Connection,
        item_id: &TimelineItemId,
    ) -> VibexResult<Option<AgentEventFullDetail>> {
        Self::fetch_json(conn, item_id)?
            .map(Self::decode)
            .transpose()
    }

    /// The stored text of an item's full detail, still encoded.
    ///
    /// Lets a reader that shares its connection give it back before paying
    /// for the decode, which runs to megabytes.
    pub fn fetch_json(conn: &Connection, item_id: &TimelineItemId) -> VibexResult<Option<String>> {
        conn.prepare_cached(
            "SELECT detail_json FROM agent_timeline_item_details WHERE timeline_item_id = ?1",
        )
        .and_then(|mut stmt| {
            stmt.query_row(params![item_id.as_str()], |row| row.get::<_, String>(0))
                .optional()
        })
        .map_err(storage_err(
            "timeline_detail_read_failed",
            "failed to read the tool call's full detail",
        ))
    }

    /// Decodes what [`Self::fetch_json`] read.
    pub fn decode(json: String) -> VibexResult<AgentEventFullDetail> {
        json_from_db_sql(json).map_err(storage_err(
            "timeline_detail_decode_failed",
            "failed to decode the tool call's full detail",
        ))
    }

    /// Whether storage keeps a full detail for an item.
    pub(crate) fn exists(conn: &Connection, item_id: &TimelineItemId) -> VibexResult<bool> {
        conn.query_row_cached(
            "SELECT EXISTS(SELECT 1 FROM agent_timeline_item_details WHERE timeline_item_id = ?1)",
            params![item_id.as_str()],
            |row| row.get::<_, bool>(0),
        )
        .map_err(storage_err(
            "timeline_detail_read_failed",
            "failed to look up the tool call's full detail",
        ))
    }

    /// Gives `target` a copy of the full detail stored for `source`, as a
    /// fork does for the rows it copies. The text is copied as stored.
    pub(crate) fn copy(
        tx: &Transaction<'_>,
        source: &TimelineItemId,
        session_id: &VibexSessionId,
        target: &TimelineItemId,
    ) -> VibexResult<()> {
        tx.execute_cached(
            "
            INSERT INTO agent_timeline_item_details (
                timeline_item_id, session_id, detail_json, byte_len, updated_at_ms
            )
            SELECT ?2, ?3, detail_json, byte_len, ?4
            FROM agent_timeline_item_details
            WHERE timeline_item_id = ?1
            ",
            params![
                source.as_str(),
                target.as_str(),
                session_id.as_str(),
                unix_timestamp_ms()
            ],
        )
        .map_err(storage_err(
            "timeline_detail_write_failed",
            "failed to copy the tool call's full detail",
        ))?;
        Ok(())
    }

    /// Bytes of full detail a session holds.
    pub fn session_bytes(conn: &Connection, session_id: &VibexSessionId) -> VibexResult<i64> {
        conn.query_row_cached(
            "SELECT COALESCE(SUM(byte_len), 0) FROM agent_timeline_item_details WHERE session_id = ?1",
            params![session_id.as_str()],
            |row| row.get::<_, i64>(0),
        )
        .map_err(storage_err(
            "timeline_detail_read_failed",
            "failed to measure the session's tool call detail",
        ))
    }
}
