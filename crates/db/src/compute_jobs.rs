//! The runtime's ledger of compute-worker jobs (issue #45, migration 105).
//!
//! One row per `vibex_remote_exec` job this runtime started: which session and
//! worker it belongs to, its idempotency key and spec fingerprint, the
//! redacted command summary, its state, and the worker's wipe receipt once it
//! is wiped. Command text beyond the redacted summary, environment values and
//! output are never stored here.

use crate::CachedConnectionExt as _;
use rusqlite::{Connection, OptionalExtension, Row, params};
use vibex_core::{VibexResult, unix_timestamp_ms};

use crate::{AppliedMigrations, collect_rows, storage_err};

const VERSION: i64 = 105;
const NAME: &str = "compute_jobs";

const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS compute_jobs (
    job_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    worker_job_id TEXT NULL,
    idempotency_key TEXT NOT NULL,
    spec_fingerprint TEXT NOT NULL,
    command_summary TEXT NOT NULL,
    state TEXT NOT NULL,
    exit_code INTEGER NULL,
    error_code TEXT NULL,
    receipt_json TEXT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    finished_at_ms INTEGER NULL,
    UNIQUE (session_id, idempotency_key)
);
CREATE INDEX IF NOT EXISTS idx_compute_jobs_created ON compute_jobs(created_at_ms DESC);
";

pub(crate) fn apply_compute_jobs(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    if migrations.contains(VERSION) {
        return Ok(());
    }
    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start compute job ledger migration transaction",
    ))?;
    tx.execute_batch(SCHEMA_SQL).map_err(storage_err(
        "migration_apply_failed",
        "failed to create the compute job ledger",
    ))?;
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record compute job ledger migration",
    ))?;
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit compute job ledger migration",
    ))?;
    migrations.record(VERSION, NAME);
    Ok(())
}

/// One job in the runtime's compute ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputeJobLedgerRecord {
    pub job_id: String,
    pub session_id: String,
    /// The compute worker's device id.
    pub device_id: String,
    /// The id the worker gave the job once it was submitted.
    pub worker_job_id: Option<String>,
    pub idempotency_key: String,
    pub spec_fingerprint: String,
    /// Redacted, single-line, bounded; never an environment value.
    pub command_summary: String,
    pub state: String,
    pub exit_code: Option<i64>,
    pub error_code: Option<String>,
    /// The worker's `ComputeWipeReceipt`, as JSON.
    pub receipt_json: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

pub struct ComputeJobRepository;

const COLUMNS: &str = "job_id, session_id, device_id, worker_job_id, idempotency_key, \
    spec_fingerprint, command_summary, state, exit_code, error_code, receipt_json, \
    created_at_ms, updated_at_ms, finished_at_ms";

fn map_record(row: &Row<'_>) -> rusqlite::Result<ComputeJobLedgerRecord> {
    Ok(ComputeJobLedgerRecord {
        job_id: row.get(0)?,
        session_id: row.get(1)?,
        device_id: row.get(2)?,
        worker_job_id: row.get(3)?,
        idempotency_key: row.get(4)?,
        spec_fingerprint: row.get(5)?,
        command_summary: row.get(6)?,
        state: row.get(7)?,
        exit_code: row.get(8)?,
        error_code: row.get(9)?,
        receipt_json: row.get(10)?,
        created_at_ms: row.get(11)?,
        updated_at_ms: row.get(12)?,
        finished_at_ms: row.get(13)?,
    })
}

impl ComputeJobRepository {
    /// Inserts `record` unless the session already used its idempotency key.
    /// Returns the stored row and whether this call created it.
    pub fn insert_or_get(
        conn: &Connection,
        record: &ComputeJobLedgerRecord,
    ) -> VibexResult<(ComputeJobLedgerRecord, bool)> {
        let inserted =
            conn.prepare_cached(&format!(
                "INSERT OR IGNORE INTO compute_jobs ({COLUMNS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"
            ))
            .and_then(|mut stmt| {
                stmt.execute(params![
                    record.job_id,
                    record.session_id,
                    record.device_id,
                    record.worker_job_id,
                    record.idempotency_key,
                    record.spec_fingerprint,
                    record.command_summary,
                    record.state,
                    record.exit_code,
                    record.error_code,
                    record.receipt_json,
                    record.created_at_ms,
                    record.updated_at_ms,
                    record.finished_at_ms,
                ])
            })
            .map_err(storage_err(
                "compute_job_insert_failed",
                "failed to record a compute job",
            ))? == 1;
        let stored = conn
            .query_row_cached_fixed_sql(
                &format!(
                    "SELECT {COLUMNS} FROM compute_jobs \
                     WHERE session_id = ?1 AND idempotency_key = ?2"
                ),
                params![record.session_id, record.idempotency_key],
                map_record,
            )
            .map_err(storage_err(
                "compute_job_read_failed",
                "failed to read a compute job",
            ))?;
        Ok((stored, inserted))
    }

    pub fn get(conn: &Connection, job_id: &str) -> VibexResult<Option<ComputeJobLedgerRecord>> {
        conn.query_row_cached_fixed_sql(
            &format!("SELECT {COLUMNS} FROM compute_jobs WHERE job_id = ?1"),
            params![job_id],
            map_record,
        )
        .optional()
        .map_err(storage_err(
            "compute_job_read_failed",
            "failed to read a compute job",
        ))
    }

    pub fn get_by_key(
        conn: &Connection,
        session_id: &str,
        idempotency_key: &str,
    ) -> VibexResult<Option<ComputeJobLedgerRecord>> {
        conn.query_row_cached_fixed_sql(
            &format!(
                "SELECT {COLUMNS} FROM compute_jobs WHERE session_id = ?1 AND idempotency_key = ?2"
            ),
            params![session_id, idempotency_key],
            map_record,
        )
        .optional()
        .map_err(storage_err(
            "compute_job_read_failed",
            "failed to read a compute job",
        ))
    }

    /// Writes every mutable field of `record`.
    pub fn update(conn: &Connection, record: &ComputeJobLedgerRecord) -> VibexResult<()> {
        conn.execute_cached(
            "UPDATE compute_jobs SET worker_job_id = ?2, state = ?3, exit_code = ?4, \
             error_code = ?5, receipt_json = ?6, updated_at_ms = ?7, finished_at_ms = ?8 \
             WHERE job_id = ?1",
            params![
                record.job_id,
                record.worker_job_id,
                record.state,
                record.exit_code,
                record.error_code,
                record.receipt_json,
                record.updated_at_ms,
                record.finished_at_ms,
            ],
        )
        .map_err(storage_err(
            "compute_job_update_failed",
            "failed to update a compute job",
        ))?;
        Ok(())
    }

    /// The most recent jobs, newest first.
    pub fn list_recent(conn: &Connection, limit: i64) -> VibexResult<Vec<ComputeJobLedgerRecord>> {
        Self::query(
            conn,
            &format!("SELECT {COLUMNS} FROM compute_jobs ORDER BY created_at_ms DESC LIMIT ?1"),
            params![limit],
        )
    }

    /// Jobs that never reached a final state, oldest first.
    pub fn list_unfinished(conn: &Connection) -> VibexResult<Vec<ComputeJobLedgerRecord>> {
        Self::query(
            conn,
            &format!(
                "SELECT {COLUMNS} FROM compute_jobs WHERE finished_at_ms IS NULL \
                 ORDER BY created_at_ms ASC"
            ),
            [],
        )
    }

    pub fn session_has_jobs(conn: &Connection, session_id: &str) -> VibexResult<bool> {
        conn.query_row_cached(
            "SELECT 1 FROM compute_jobs WHERE session_id = ?1 LIMIT 1",
            params![session_id],
            |_| Ok(()),
        )
        .optional()
        .map(|found| found.is_some())
        .map_err(storage_err(
            "compute_job_read_failed",
            "failed to read a compute job",
        ))
    }

    fn query(
        conn: &Connection,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> VibexResult<Vec<ComputeJobLedgerRecord>> {
        let mut statement = conn.prepare_cached(sql).map_err(storage_err(
            "compute_job_list_failed",
            "failed to list compute jobs",
        ))?;
        let rows = statement
            .query_map(params, map_record)
            .map_err(storage_err(
                "compute_job_list_failed",
                "failed to list compute jobs",
            ))?;
        collect_rows(
            rows,
            "compute_job_decode_failed",
            "failed to decode a compute job",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(job_id: &str, key: &str) -> ComputeJobLedgerRecord {
        ComputeJobLedgerRecord {
            job_id: job_id.to_string(),
            session_id: "session-a".to_string(),
            device_id: "device-a".to_string(),
            worker_job_id: None,
            idempotency_key: key.to_string(),
            spec_fingerprint: "fp".to_string(),
            command_summary: "cargo test".to_string(),
            state: "preparing".to_string(),
            exit_code: None,
            error_code: None,
            receipt_json: None,
            created_at_ms: 1,
            updated_at_ms: 1,
            finished_at_ms: None,
        }
    }

    #[test]
    fn ledger_is_idempotent_per_session_key_and_tracks_unfinished_jobs() {
        let path =
            std::env::temp_dir().join(format!("vibex-compute-ledger-{}.db", uuid::Uuid::new_v4()));
        let mut conn = crate::open_database(&path).unwrap();
        crate::apply_migrations(&mut conn).unwrap();

        let (first, inserted) =
            ComputeJobRepository::insert_or_get(&conn, &record("job-1", "key")).unwrap();
        assert!(inserted);
        // Same session and key: the original row comes back, nothing is added.
        let (again, inserted) =
            ComputeJobRepository::insert_or_get(&conn, &record("job-2", "key")).unwrap();
        assert!(!inserted);
        assert_eq!(again.job_id, "job-1");
        assert!(ComputeJobRepository::session_has_jobs(&conn, "session-a").unwrap());
        assert!(!ComputeJobRepository::session_has_jobs(&conn, "session-b").unwrap());

        let mut finished = first.clone();
        finished.state = "succeeded".to_string();
        finished.exit_code = Some(0);
        finished.receipt_json = Some("{}".to_string());
        finished.finished_at_ms = Some(5);
        ComputeJobRepository::update(&conn, &finished).unwrap();
        ComputeJobRepository::insert_or_get(&conn, &record("job-3", "other")).unwrap();
        let unfinished = ComputeJobRepository::list_unfinished(&conn).unwrap();
        assert_eq!(
            unfinished
                .iter()
                .map(|job| job.job_id.as_str())
                .collect::<Vec<_>>(),
            vec!["job-3"]
        );
        assert_eq!(
            ComputeJobRepository::get(&conn, "job-1").unwrap(),
            Some(finished)
        );
        assert_eq!(
            ComputeJobRepository::list_recent(&conn, 10).unwrap().len(),
            2
        );
        drop(conn);
        crate::tests_support::cleanup(path);
    }
}
