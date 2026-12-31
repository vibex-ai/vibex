use std::fmt;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use rusqlite::Connection;
use vibex_core::VibexResult;

use crate::{DbConnection, open_database};

const DEFAULT_MAX_IDLE: usize = 4;
const DEFAULT_STATEMENT_CACHE_CAPACITY: usize = 64;

#[cfg(unix)]
type DbFileIdentity = (u64, u64);

#[cfg(not(unix))]
type DbFileIdentity = ();

fn db_file_identity(path: &Path) -> Option<DbFileIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;

        let metadata = std::fs::metadata(path).ok()?;
        Some((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(path).ok().map(|_| ())
    }
}

struct DbConnectionPoolState {
    idle: Vec<Connection>,
    file_identity: Option<DbFileIdentity>,
    generation: u64,
    migrated_generation: Option<u64>,
}

struct DbConnectionPoolInner {
    db_path: PathBuf,
    max_idle: usize,
    statement_cache_capacity: usize,
    state: Mutex<DbConnectionPoolState>,
}

impl fmt::Debug for DbConnectionPoolInner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DbConnectionPool")
            .field("db_path", &self.db_path)
            .field("max_idle", &self.max_idle)
            .field("statement_cache_capacity", &self.statement_cache_capacity)
            .finish_non_exhaustive()
    }
}

/// Thread-safe, per-service SQLite connection pool backed by `vibex_db::open_database`.
///
/// Connections checked out via [`DbConnectionPool::open`] are returned to the
/// idle list when dropped (provided they are in autocommit mode, match the
/// pool's current generation, and `idle.len() < max_idle`), preserving SQLite's
/// page cache and per-connection prepared statement cache across calls without
/// holding a lock across queries or keeping connections open after the pool is
/// dropped.
#[derive(Debug, Clone)]
pub struct DbConnectionPool(Arc<DbConnectionPoolInner>);

impl DbConnectionPool {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        Self::with_capacity(db_path, DEFAULT_MAX_IDLE, DEFAULT_STATEMENT_CACHE_CAPACITY)
    }

    pub fn with_capacity(
        db_path: impl Into<PathBuf>,
        max_idle: usize,
        statement_cache_capacity: usize,
    ) -> Self {
        Self(Arc::new(DbConnectionPoolInner {
            db_path: db_path.into(),
            max_idle,
            statement_cache_capacity,
            state: Mutex::new(DbConnectionPoolState {
                idle: Vec::new(),
                file_identity: None,
                generation: 0,
                migrated_generation: None,
            }),
        }))
    }

    pub fn db_path(&self) -> &Path {
        &self.0.db_path
    }

    /// Checks out a warm idle connection if available and the underlying file
    /// identity matches, otherwise opens and configures a fresh connection.
    pub fn open(&self) -> VibexResult<PooledDbConnection> {
        Ok(self.open_with_migration_status()?.0)
    }

    /// Checks out a pooled connection guaranteed to be migrated to the current
    /// schema version, memoizing migration verification per pool file-identity
    /// generation so warm checkouts run zero schema-probe queries while atomic
    /// file replacements or [`Self::clear`] automatically re-verify migrations.
    pub fn open_migrated(&self) -> VibexResult<PooledDbConnection> {
        let (mut conn, already_migrated) = self.open_with_migration_status()?;
        if !already_migrated {
            let migration_result = crate::database_is_current(&conn).and_then(|current| {
                if current {
                    Ok(())
                } else {
                    crate::apply_migrations(&mut conn).map(|_| ())
                }
            });
            if let Err(err) = migration_result {
                conn.discard();
                return Err(err);
            }
            let mut state = self
                .0
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.generation == conn.generation {
                state.migrated_generation = Some(conn.generation);
            }
        }
        Ok(conn)
    }

    fn open_with_migration_status(&self) -> VibexResult<(PooledDbConnection, bool)> {
        let current_identity = db_file_identity(&self.0.db_path);
        let stale_before_open = {
            let mut state = self
                .0
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut stale = Vec::new();
            if current_identity.is_none() || state.file_identity != current_identity {
                stale = std::mem::take(&mut state.idle);
                state.file_identity = current_identity;
                state.generation = state.generation.wrapping_add(1);
                state.migrated_generation = None;
            }
            if let Some(conn) = state.idle.pop() {
                let generation = state.generation;
                let already_migrated = state.migrated_generation == Some(generation);
                drop(state);
                drop(stale);
                return Ok((
                    PooledDbConnection {
                        conn: Some(conn),
                        pool: Arc::downgrade(&self.0),
                        generation,
                    },
                    already_migrated,
                ));
            }
            stale
        };
        // Ensure any evicted connections close outside the pool mutex.
        drop(stale_before_open);

        let conn = open_database(&self.0.db_path)?;
        conn.set_prepared_statement_cache_capacity(self.0.statement_cache_capacity);

        let opened_identity = db_file_identity(&self.0.db_path);
        let (generation, already_migrated, stale_after_open) = {
            let mut state = self
                .0
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut stale = Vec::new();
            if state.file_identity.is_none() {
                state.file_identity = opened_identity;
            } else if state.file_identity != opened_identity {
                stale = std::mem::take(&mut state.idle);
                state.file_identity = opened_identity;
                state.generation = state.generation.wrapping_add(1);
                state.migrated_generation = None;
            }
            let generation = state.generation;
            let already_migrated = state.migrated_generation == Some(generation);
            (generation, already_migrated, stale)
        };
        drop(stale_after_open);

        Ok((
            PooledDbConnection {
                conn: Some(conn),
                pool: Arc::downgrade(&self.0),
                generation,
            },
            already_migrated,
        ))
    }

    /// Evicts all idle connections and invalidates any currently checked-out
    /// connections so they are closed instead of returned to the pool.
    pub fn clear(&self) {
        let stale = {
            let mut state = self
                .0
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.file_identity = None;
            state.generation = state.generation.wrapping_add(1);
            state.migrated_generation = None;
            std::mem::take(&mut state.idle)
        };
        drop(stale);
    }

    /// Returns the number of idle connections currently cached in the pool.
    pub fn idle_count(&self) -> usize {
        self.0
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .idle
            .len()
    }
}

/// RAII handle for a SQLite connection checked out from a [`DbConnectionPool`].
///
/// Dereferences directly to [`DbConnection`] (`rusqlite::Connection`) and
/// returns the connection to the pool on drop unless discarded, unwrapped,
/// invalidated by a generation change, or left inside an uncommitted
/// transaction.
pub struct PooledDbConnection {
    conn: Option<Connection>,
    pool: Weak<DbConnectionPoolInner>,
    generation: u64,
}

impl PooledDbConnection {
    /// Closes this connection immediately without returning it to the pool.
    pub fn discard(mut self) {
        drop(self.conn.take());
    }

    /// Detaches and returns the underlying `rusqlite::Connection` without
    /// returning it to the pool.
    pub fn into_inner(mut self) -> DbConnection {
        self.conn
            .take()
            .expect("PooledDbConnection already consumed")
    }
}

impl Deref for PooledDbConnection {
    type Target = DbConnection;

    fn deref(&self) -> &Self::Target {
        self.conn
            .as_ref()
            .expect("PooledDbConnection accessed after consumption")
    }
}

impl DerefMut for PooledDbConnection {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.conn
            .as_mut()
            .expect("PooledDbConnection accessed after consumption")
    }
}

impl fmt::Debug for PooledDbConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PooledDbConnection")
            .field("has_connection", &self.conn.is_some())
            .field("generation", &self.generation)
            .finish()
    }
}

impl Drop for PooledDbConnection {
    fn drop(&mut self) {
        let Some(conn) = self.conn.take() else {
            return;
        };
        // Never return a connection left inside an open explicit transaction.
        if !conn.is_autocommit() {
            drop(conn);
            return;
        }
        let Some(inner) = self.pool.upgrade() else {
            drop(conn);
            return;
        };
        let mut returned = Some(conn);
        {
            let mut state = inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.generation == self.generation
                && state.idle.len() < inner.max_idle
                && state.file_identity.is_some()
                && let Some(conn) = returned.take()
            {
                state.idle.push(conn);
            }
        }
        drop(returned);
    }
}

#[cfg(test)]
mod db_connection_pool {
    use std::time::Duration;

    use rusqlite::{Connection, params};

    use super::{DbConnectionPool, PooledDbConnection};
    use crate::tests_support::{cleanup, temp_db_path};

    fn assert_send<T: Send>() {}
    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn pool_and_connection_traits() {
        assert_send_sync::<DbConnectionPool>();
        assert_send::<PooledDbConnection>();
    }

    #[test]
    fn reuses_connections_caches_statements_and_enforces_max_idle() {
        let path = temp_db_path("pool_reuse_max_idle");
        let pool = DbConnectionPool::with_capacity(&path, 2, 64);
        assert_eq!(pool.idle_count(), 0);
        assert_eq!(pool.db_path(), path.as_ref());

        {
            let conn = pool.open().expect("open first pooled connection");
            assert_eq!(pool.idle_count(), 0);
            conn.execute_batch("CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT NOT NULL);")
                .expect("create table");
            let mut stmt = conn
                .prepare_cached("INSERT INTO items (id, label) VALUES (?1, ?2)")
                .expect("prepare cached insert");
            stmt.execute(params![1_i64, "first"]).expect("insert row");
        }
        assert_eq!(pool.idle_count(), 1);

        // Second checkout pops the warm idle connection and reuses prepared statements.
        {
            let conn = pool.open().expect("checkout warm connection");
            assert_eq!(pool.idle_count(), 0);
            let mut insert_stmt = conn
                .prepare_cached("INSERT INTO items (id, label) VALUES (?1, ?2)")
                .expect("reuse cached insert statement");
            insert_stmt
                .execute(params![2_i64, "second"])
                .expect("insert second row");
            let mut select_stmt = conn
                .prepare_cached("SELECT COUNT(*) FROM items")
                .expect("prepare cached select");
            let count: i64 = select_stmt
                .query_row([], |row| row.get(0))
                .expect("count rows");
            assert_eq!(count, 2);
        }
        assert_eq!(pool.idle_count(), 1);

        // Open 6 concurrent connections and drop all of them into a max_idle = 2 pool.
        let mut checked_out = Vec::new();
        for _ in 0..6 {
            checked_out.push(pool.open().expect("open concurrent connection"));
        }
        assert_eq!(pool.idle_count(), 0);
        drop(checked_out);
        assert_eq!(pool.idle_count(), 2);

        // Discard and into_inner do not return connections to the pool.
        let discarded = pool.open().expect("open for discard");
        assert_eq!(pool.idle_count(), 1);
        discarded.discard();
        assert_eq!(pool.idle_count(), 1);

        let detached = pool.open().expect("open for into_inner");
        assert_eq!(pool.idle_count(), 0);
        let raw = detached.into_inner();
        drop(raw);
        assert_eq!(pool.idle_count(), 0);

        cleanup(path);
    }

    #[test]
    fn discards_connection_dropped_mid_transaction() {
        let path = temp_db_path("pool_dirty_tx_discard");
        let pool = DbConnectionPool::new(&path);

        {
            let conn = pool.open().expect("initialize schema");
            conn.execute_batch("CREATE TABLE tx_test (id INTEGER PRIMARY KEY, val TEXT NOT NULL);")
                .expect("create tx_test table");
        }
        assert_eq!(pool.idle_count(), 1);

        // Start an explicit write transaction and drop without committing or rolling back.
        {
            let conn = pool.open().expect("checkout for uncommitted tx");
            assert_eq!(pool.idle_count(), 0);
            conn.execute_batch(
                "BEGIN IMMEDIATE; INSERT INTO tx_test (id, val) VALUES (1, 'dirty');",
            )
            .expect("begin immediate write");
            assert!(!conn.is_autocommit());
        }
        // Dirty connection must be discarded, not returned to idle.
        assert_eq!(pool.idle_count(), 0);

        // Next checkout gets a clean autocommit connection that writes without SQLITE_BUSY
        // and does not see the uncommitted row.
        {
            let conn = pool.open().expect("checkout clean connection");
            assert!(conn.is_autocommit());
            conn.execute(
                "INSERT INTO tx_test (id, val) VALUES (?1, ?2)",
                params![2_i64, "clean"],
            )
            .expect("write succeeds without SQLITE_BUSY");
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM tx_test", [], |row| row.get(0))
                .expect("count committed rows");
            assert_eq!(count, 1);
            let val: String = conn
                .query_row("SELECT val FROM tx_test WHERE id = 2", [], |row| row.get(0))
                .expect("read clean row");
            assert_eq!(val, "clean");
        }
        assert_eq!(pool.idle_count(), 1);

        cleanup(path);
    }

    #[cfg(unix)]
    #[test]
    fn invalidates_idle_and_inflight_connections_on_atomic_file_replacement() {
        let path = temp_db_path("pool_atomic_replace_primary");
        let replacement = temp_db_path("pool_atomic_replace_new");
        let pool = DbConnectionPool::new(&path);

        {
            let conn = pool.open().expect("open original db");
            conn.execute_batch(
                "CREATE TABLE marker (id INTEGER PRIMARY KEY CHECK (id = 1), label TEXT NOT NULL);
                 INSERT INTO marker (id, label) VALUES (1, 'old');",
            )
            .expect("seed original db");
        }
        assert_eq!(pool.idle_count(), 1);

        // Check out an in-flight connection BEFORE atomic replacement while also
        // leaving an idle connection in the pool.
        let inflight_old = pool.open().expect("open in-flight old connection");
        {
            let extra_old = pool.open().expect("open extra old connection");
            let label: String = extra_old
                .query_row("SELECT label FROM marker WHERE id = 1", [], |row| {
                    row.get(0)
                })
                .expect("read old marker");
            assert_eq!(label, "old");
        }
        assert_eq!(pool.idle_count(), 1);

        // Prepare replacement DB and close it so WAL is checkpointed into the main file.
        {
            let replacement_pool = DbConnectionPool::new(&replacement);
            let conn = replacement_pool.open().expect("open replacement db");
            conn.execute_batch(
                "CREATE TABLE marker (id INTEGER PRIMARY KEY CHECK (id = 1), label TEXT NOT NULL);
                 INSERT INTO marker (id, label) VALUES (1, 'new');",
            )
            .expect("seed replacement db");
        }

        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
        std::fs::rename(&replacement, &path).expect("atomically replace db file");
        let _ = std::fs::remove_file(format!("{}-wal", replacement.display()));
        let _ = std::fs::remove_file(format!("{}-shm", replacement.display()));

        // Next open must detect the new (dev, ino), evict the stale idle connection,
        // bump generation, and read the replacement contents.
        {
            let conn = pool.open().expect("open replacement db through pool");
            let label: String = conn
                .query_row("SELECT label FROM marker WHERE id = 1", [], |row| {
                    row.get(0)
                })
                .expect("read new marker");
            assert_eq!(label, "new");
        }
        assert_eq!(pool.idle_count(), 1);

        // Dropping the pre-rename in-flight connection must discard it rather than
        // returning it into the new generation's idle list.
        drop(inflight_old);
        assert_eq!(pool.idle_count(), 1);

        // Verify the sole idle connection belongs to the replacement DB, not the old one.
        {
            let conn = pool.open().expect("re-open replacement db");
            let label: String = conn
                .query_row("SELECT label FROM marker WHERE id = 1", [], |row| {
                    row.get(0)
                })
                .expect("read replacement marker");
            assert_eq!(label, "new");
        }

        cleanup(replacement);
        cleanup(path);
    }

    #[test]
    fn closes_idle_connections_deterministically_on_pool_drop() {
        let path = temp_db_path("pool_deterministic_drop");
        let pool = DbConnectionPool::new(&path);

        {
            let conn = pool.open().expect("open pooled connection");
            conn.execute_batch(
                "CREATE TABLE drop_check (id INTEGER PRIMARY KEY);
                 INSERT INTO drop_check (id) VALUES (1);",
            )
            .expect("seed drop_check");
        }
        assert_eq!(pool.idle_count(), 1);

        // While the pool holds an idle connection, switching journal_mode out of WAL
        // with zero busy timeout must fail because another connection is still open.
        let probe_while_alive = Connection::open(&path).expect("open probe connection");
        probe_while_alive
            .busy_timeout(Duration::ZERO)
            .expect("set zero busy timeout");
        let mode_change_while_alive: Result<String, _> =
            probe_while_alive.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0));
        assert!(
            mode_change_while_alive.is_err()
                || mode_change_while_alive
                    .as_deref()
                    .is_ok_and(|mode| mode.eq_ignore_ascii_case("wal")),
            "expected WAL mode to remain locked while pool holds an idle connection, got {mode_change_while_alive:?}"
        );
        drop(probe_while_alive);

        // Dropping the pool with only idle connections must close every idle
        // SQLite connection immediately so transitioning out of WAL succeeds.
        drop(pool);
        let probe_after_idle_drop = Connection::open(&path).expect("open probe after pool drop");
        probe_after_idle_drop
            .busy_timeout(Duration::ZERO)
            .expect("set zero busy timeout");
        let switched_mode: String = probe_after_idle_drop
            .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))
            .expect("transition out of WAL after deterministic pool drop");
        assert!(
            switched_mode.eq_ignore_ascii_case("delete"),
            "expected DELETE journal mode after pool drop closed idle connections, got {switched_mode}"
        );
        drop(probe_after_idle_drop);

        // A connection checked out before pool drop stays usable via Weak back-reference
        // and closes cleanly when dropped.
        let second_pool = DbConnectionPool::new(&path);
        let surviving = second_pool.open().expect("checkout surviving connection");
        {
            let extra = second_pool.open().expect("checkout extra connection");
            drop(extra);
        }
        assert_eq!(second_pool.idle_count(), 1);
        drop(second_pool);

        let count: i64 = surviving
            .query_row("SELECT COUNT(*) FROM drop_check", [], |row| row.get(0))
            .expect("surviving connection still readable after pool drop");
        assert_eq!(count, 1);
        drop(surviving);

        let probe_after_surviving_drop =
            Connection::open(&path).expect("open probe after surviving drop");
        probe_after_surviving_drop
            .busy_timeout(Duration::ZERO)
            .expect("set zero busy timeout");
        let switched_mode_again: String = probe_after_surviving_drop
            .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))
            .expect("transition out of WAL after surviving connection drop");
        assert!(
            switched_mode_again.eq_ignore_ascii_case("delete"),
            "expected DELETE journal mode after surviving connection closed, got {switched_mode_again}"
        );
        drop(probe_after_surviving_drop);

        cleanup(path);
    }

    #[test]
    fn clear_evicts_idle_and_invalidates_checked_out_connections() {
        let path = temp_db_path("pool_clear");
        let pool = DbConnectionPool::new(&path);

        let inflight = pool.open().expect("open inflight");
        {
            let _idle_candidate = pool.open().expect("open second");
        }
        assert_eq!(pool.idle_count(), 1);

        pool.clear();
        assert_eq!(pool.idle_count(), 0);

        drop(inflight);
        assert_eq!(pool.idle_count(), 0);

        cleanup(path);
    }

    #[test]
    fn open_migrated_memoizes_per_generation_and_reapplies_on_atomic_file_replacement() {
        let path = temp_db_path("pool_open_migrated_primary");
        let replacement = temp_db_path("pool_open_migrated_replacement");
        let pool = DbConnectionPool::new(&path);

        // Fresh unmigrated database: open_migrated() creates and migrates it once.
        let initial_generation = {
            let conn = pool.open_migrated().expect("migrate fresh database");
            assert!(
                crate::database_is_current(&conn).expect("schema current after first open"),
                "open_migrated() must apply migrations to a fresh DB"
            );
            assert!(
                crate::current_schema_version(&conn).expect("read schema version")
                    >= crate::CURRENT_SCHEMA_VERSION
            );
            conn.generation
        };
        assert_eq!(pool.idle_count(), 1);
        {
            let state = pool.0.state.lock().unwrap_or_else(|p| p.into_inner());
            assert_eq!(state.generation, initial_generation);
            assert_eq!(state.migrated_generation, Some(initial_generation));
        }

        // Warm re-checkout takes the zero-SQL fast path (already_migrated == true).
        {
            let (conn, already_migrated) = pool
                .open_with_migration_status()
                .expect("warm checkout status");
            assert!(
                already_migrated,
                "warm checkout on same generation must skip schema probe queries"
            );
            assert_eq!(conn.generation, initial_generation);
        }
        {
            let conn = pool.open_migrated().expect("warm open_migrated");
            assert_eq!(conn.generation, initial_generation);
            assert!(crate::database_is_current(&conn).expect("schema remains current"));
        }

        // Clearing the pool resets migrated_generation so the next open_migrated re-checks.
        pool.clear();
        {
            let state = pool.0.state.lock().unwrap_or_else(|p| p.into_inner());
            assert_eq!(state.migrated_generation, None);
        }
        let post_clear_generation = {
            let conn = pool.open_migrated().expect("open_migrated after clear");
            assert!(crate::database_is_current(&conn).expect("schema current after clear"));
            conn.generation
        };
        assert_ne!(post_clear_generation, initial_generation);

        // Atomic replacement with a brand-new unmigrated SQLite file must invalidate
        // migrated_generation and automatically apply migrations on the new file.
        #[cfg(unix)]
        {
            {
                let raw_replacement =
                    crate::open_database(&replacement).expect("create unmigrated replacement db");
                assert!(
                    !crate::database_is_current(&raw_replacement)
                        .expect("replacement starts unmigrated")
                );
            }
            let _ = std::fs::remove_file(format!("{}-wal", path.display()));
            let _ = std::fs::remove_file(format!("{}-shm", path.display()));
            std::fs::rename(&replacement, &path).expect("atomically replace db with unmigrated db");
            let _ = std::fs::remove_file(format!("{}-wal", replacement.display()));
            let _ = std::fs::remove_file(format!("{}-shm", replacement.display()));

            let replaced_generation = {
                let conn = pool
                    .open_migrated()
                    .expect("open_migrated on atomically replaced unmigrated db");
                assert!(
                    crate::database_is_current(&conn)
                        .expect("open_migrated must migrate replacement db"),
                    "open_migrated() must re-apply migrations after atomic file replacement"
                );
                assert!(
                    crate::current_schema_version(&conn).expect("read replaced schema version")
                        >= crate::CURRENT_SCHEMA_VERSION
                );
                conn.generation
            };
            assert_ne!(replaced_generation, post_clear_generation);

            // Subsequent warm checkouts on the replacement generation take the fast path again.
            let (conn, already_migrated) = pool
                .open_with_migration_status()
                .expect("warm checkout after replacement migration");
            assert!(already_migrated);
            assert_eq!(conn.generation, replaced_generation);
            drop(conn);
        }

        cleanup(replacement);
        cleanup(path);
    }

    #[test]
    fn batch_migrations_rewound_reapply_and_cached_timeline_upsert() {
        use vibex_core::{
            AgentId, AgentSession, AgentSessionSafety, AgentSessionState, ReasoningPayload,
            SessionTransport, TimelinePayload, TimelineRedactionState, TimelineSource,
            VibexSessionId, WorkspaceMode, unix_timestamp_ms,
        };

        let path = temp_db_path("pool_batch_migrations_and_cached_timeline");
        let pool = DbConnectionPool::new(&path);

        {
            let mut conn = pool.open_migrated().expect("initial migration via pool");
            // Second call on an already-migrated DB uses batch lookup and applies nothing.
            let second_pass = crate::apply_migrations(&mut conn).expect("idempotent second pass");
            assert!(
                second_pass.is_empty(),
                "expected no migrations on already-current DB, got {second_pass:?}"
            );

            // Rewind a recorded migration version and verify batch lookup detects and re-applies it.
            conn.execute("DELETE FROM schema_migrations WHERE version = 110", [])
                .expect("rewind version 110");
            assert!(
                !crate::migration_applied(&conn, 110).expect("check rewound version"),
                "rewound version 110 must report unapplied"
            );
            let reapplied = crate::apply_migrations(&mut conn).expect("re-apply rewound migration");
            assert_eq!(reapplied, vec!["110:timeline_item_details".to_string()]);
            assert!(
                crate::migration_applied(&conn, 110).expect("check re-applied version"),
                "version 110 must be recorded after re-application"
            );
            let third_pass = crate::apply_migrations(&mut conn).expect("post-reapply pass");
            assert!(third_pass.is_empty());

            // Exercise the streaming timeline hot path (timeline_end_sequence,
            // upsert_by_provider_correlation lookup + update, append_timeline_in_transaction)
            // repeatedly on the same pooled connection with prepare_cached enabled.
            let (project, workspace) = crate::WorkspaceRepository::ensure(
                &conn,
                "/tmp/vibex-perf-test",
                WorkspaceMode::CurrentCheckout,
            )
            .expect("create workspace");
            let now = unix_timestamp_ms();
            let session = AgentSession {
                id: VibexSessionId::new(),
                title: "Streaming Perf Session".to_string(),
                project_id: project.id,
                workspace_id: workspace.id.clone(),
                workspace_root: workspace.root_path.clone(),
                workspace_mode: workspace.mode,
                agent_id: AgentId::parse("claude").expect("agent id"),
                state: AgentSessionState::Idle,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms: now,
                updated_at_ms: now,
                last_message_at_ms: now,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: Default::default(),
                transport: SessionTransport::Acp,
                terminal: None,
            };
            crate::SessionRepository::insert(&conn, &session).expect("create session");

            let first = crate::TimelineRepository::upsert_by_provider_correlation(
                &mut conn,
                &session.id,
                TimelineSource::Agent,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "Step 1 ".to_string(),
                    is_final: false,
                }),
                "thought-1",
                0,
                TimelineRedactionState::Redacted,
                None,
            )
            .expect("insert initial reasoning chunk");
            assert_eq!(first.sequence, 1);

            let second = crate::TimelineRepository::upsert_by_provider_correlation(
                &mut conn,
                &session.id,
                TimelineSource::Agent,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "Step 2".to_string(),
                    is_final: false,
                }),
                "thought-1",
                0,
                TimelineRedactionState::Redacted,
                None,
            )
            .expect("fold second reasoning chunk via cached update");
            assert_eq!(second.sequence, 1);
            match &second.payload {
                TimelinePayload::Reasoning(reasoning) => {
                    assert_eq!(reasoning.text, "Step 1 Step 2");
                    assert!(!reasoning.is_final);
                }
                other => panic!("expected Reasoning payload, got {other:?}"),
            }

            let closing = crate::TimelineRepository::upsert_by_provider_correlation(
                &mut conn,
                &session.id,
                TimelineSource::Agent,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "Done".to_string(),
                    is_final: true,
                }),
                "thought-1",
                0,
                TimelineRedactionState::Redacted,
                None,
            )
            .expect("append final reasoning chunk");
            assert_eq!(closing.sequence, 2);

            let end_seq = crate::TimelineRepository::timeline_end_sequence(&conn, &session.id)
                .expect("read timeline end sequence");
            assert_eq!(end_seq, 2);
        }

        // Warm re-checkout from the pool reads the committed timeline end sequence.
        assert_eq!(pool.idle_count(), 1);
        cleanup(path);
    }
}
