//! Persistence for Vibex Forge & Repository Hub in `vibex.db` (schema migration 98).
//!
//! Stores workspace Forge bindings, stale-while-revalidate snapshot cache,
//! two-tier Session <-> PR/Issue links, post-merge worktree cleanup offers,
//! local review draft comments, per-file diff `Viewed` state, and the durable
//! write-operation idempotency ledger (`forge_action_ledger`).

use crate::CachedConnectionExt as _;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use uuid::Uuid;
use vibex_core::{
    ForgeActionLedgerEntry, ForgeActionState, ForgeEntityKind, ForgeKind, ForgeLinkSource,
    ForgeLinkStrength, ForgeRepoRef, ForgeReviewDraft, ForgeUsageAttribution,
    ForgeWorkspaceBinding, MergeCleanupOffer, MergeCleanupStatus, SessionForgeLink, VibexError,
    VibexResult, VibexSessionId, WorkspaceId, unix_timestamp_ms,
};

use crate::{AppliedMigrations, enum_from_db_sql, enum_to_db, parse_id_sql, storage_err};

const FORGE_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS forge_workspace_bindings (
    workspace_id TEXT PRIMARY KEY,
    forge_kind TEXT NOT NULL,
    host TEXT NOT NULL,
    owner TEXT NOT NULL,
    repo_name TEXT NOT NULL,
    remote_name TEXT NOT NULL,
    account_login TEXT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS forge_snapshot_cache (
    repo_key TEXT NOT NULL,
    entity_kind TEXT NOT NULL,
    entity_key TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    fetched_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    PRIMARY KEY (repo_key, entity_kind, entity_key)
);

CREATE INDEX IF NOT EXISTS idx_forge_snapshot_cache_expires
    ON forge_snapshot_cache(expires_at_ms);

CREATE TABLE IF NOT EXISTS forge_session_links (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    repo_key TEXT NOT NULL,
    entity_kind TEXT NOT NULL,
    entity_number INTEGER NOT NULL,
    strength TEXT NOT NULL,
    source TEXT NOT NULL,
    dismissed_at_ms INTEGER NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE (session_id, repo_key, entity_kind, entity_number)
);

CREATE INDEX IF NOT EXISTS idx_forge_session_links_session
    ON forge_session_links(session_id, dismissed_at_ms);

CREATE INDEX IF NOT EXISTS idx_forge_session_links_entity
    ON forge_session_links(repo_key, entity_kind, entity_number, dismissed_at_ms);

CREATE TABLE IF NOT EXISTS forge_pr_cleanup_offers (
    repo_key TEXT NOT NULL,
    pr_number INTEGER NOT NULL,
    worktree_path TEXT NOT NULL,
    status TEXT NOT NULL,
    decided_at_ms INTEGER NULL,
    decided_by_client TEXT NULL,
    PRIMARY KEY (repo_key, pr_number, worktree_path)
);

CREATE INDEX IF NOT EXISTS idx_forge_pr_cleanup_status
    ON forge_pr_cleanup_offers(status);

CREATE TABLE IF NOT EXISTS forge_review_drafts (
    id TEXT PRIMARY KEY,
    repo_key TEXT NOT NULL,
    pr_number INTEGER NOT NULL,
    head_sha TEXT NOT NULL,
    file_path TEXT NOT NULL,
    line_number INTEGER NULL,
    side TEXT NULL,
    body TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_forge_review_drafts_pr
    ON forge_review_drafts(repo_key, pr_number, created_at_ms ASC);

CREATE TABLE IF NOT EXISTS forge_viewed_files (
    repo_key TEXT NOT NULL,
    pr_number INTEGER NOT NULL,
    head_sha TEXT NOT NULL,
    file_path TEXT NOT NULL,
    viewed INTEGER NOT NULL DEFAULT 1,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (repo_key, pr_number, head_sha, file_path)
);

CREATE TABLE IF NOT EXISTS forge_action_ledger (
    idempotency_key TEXT PRIMARY KEY,
    action_kind TEXT NOT NULL,
    repo_key TEXT NOT NULL,
    entity_number INTEGER NULL,
    expected_head_sha TEXT NULL,
    op_marker TEXT NOT NULL,
    state TEXT NOT NULL,
    remote_ref_json TEXT NULL,
    last_error TEXT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_forge_action_ledger_state
    ON forge_action_ledger(state, updated_at_ms ASC);
"#;

pub(crate) fn apply_forge_foundation(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    const VERSION: i64 = 98;
    const NAME: &str = "forge_foundation";

    if migrations.contains(VERSION) {
        return Ok(());
    }

    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start forge foundation migration transaction",
    ))?;

    tx.execute_batch(FORGE_SCHEMA_SQL).map_err(storage_err(
        "migration_apply_failed",
        "failed to create forge tables",
    ))?;

    // Guarded additive column on `bot_items` for Issue <-> BotItem bindings.
    let bot_items_exists: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'bot_items'",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if bot_items_exists > 0 {
        let col_exists: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('bot_items') WHERE name = 'linked_issue_refs_json'",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if col_exists == 0 {
            tx.execute_batch(
                "ALTER TABLE bot_items ADD COLUMN linked_issue_refs_json TEXT NOT NULL DEFAULT '[]';",
            )
            .map_err(storage_err(
                "migration_apply_failed",
                "failed to add bot_items.linked_issue_refs_json column",
            ))?;
        }
    }

    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record forge foundation migration",
    ))?;
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit forge foundation migration",
    ))?;
    migrations.record(VERSION, NAME);
    Ok(())
}

/// Cached Forge JSON payload with staleness metadata.
#[derive(Debug, Clone)]
pub struct ForgeCachedSnapshot {
    pub payload_json: String,
    pub fetched_at_ms: i64,
    pub expires_at_ms: i64,
}

impl ForgeCachedSnapshot {
    pub fn is_expired(&self, now_ms: i64) -> bool {
        now_ms >= self.expires_at_ms
    }
}

/// Result of attempting to reserve an idempotent Forge write operation.
#[derive(Debug, Clone)]
pub enum ForgeActionClaimOutcome {
    /// Freshly claimed (or reclaimed after `not_executed`) and ready to execute.
    Claimed(ForgeActionLedgerEntry),
    /// Already committed earlier; caller must replay cached remote outcome.
    AlreadyCommitted(ForgeActionLedgerEntry),
    /// Currently in-flight (`prepared` or `attempted`) by another caller.
    InFlight(ForgeActionLedgerEntry),
    /// Previous attempt crashed/timed out with uncertain outcome; reconcile before retrying.
    NeedsReconcile(ForgeActionLedgerEntry),
}

pub struct ForgeRepository;

impl ForgeRepository {
    // -----------------------------------------------------------------------
    // Workspace Bindings
    // -----------------------------------------------------------------------

    pub fn upsert_workspace_binding(
        conn: &Connection,
        binding: &ForgeWorkspaceBinding,
    ) -> VibexResult<()> {
        conn.execute_cached(
            "INSERT INTO forge_workspace_bindings (
                workspace_id, forge_kind, host, owner, repo_name, remote_name, account_login, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(workspace_id) DO UPDATE SET
                forge_kind = excluded.forge_kind,
                host = excluded.host,
                owner = excluded.owner,
                repo_name = excluded.repo_name,
                remote_name = excluded.remote_name,
                account_login = excluded.account_login,
                updated_at_ms = excluded.updated_at_ms",
            params![
                binding.workspace_id.as_str(),
                enum_to_db(&binding.repo.kind)?,
                binding.repo.host,
                binding.repo.owner,
                binding.repo.name,
                binding.repo.remote_name,
                binding.account_login,
                binding.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "forge_binding_upsert_failed",
            "failed to upsert forge workspace binding",
        ))?;
        Ok(())
    }

    pub fn get_workspace_binding(
        conn: &Connection,
        workspace_id: &WorkspaceId,
    ) -> VibexResult<Option<ForgeWorkspaceBinding>> {
        conn.query_row_cached(
            "SELECT workspace_id, forge_kind, host, owner, repo_name, remote_name, account_login, updated_at_ms
             FROM forge_workspace_bindings WHERE workspace_id = ?1",
            params![workspace_id.as_str()],
            map_binding_row,
        )
        .optional()
        .map_err(storage_err(
            "forge_binding_get_failed",
            "failed to get forge workspace binding",
        ))
    }

    pub fn set_workspace_account_login(
        conn: &Connection,
        workspace_id: &WorkspaceId,
        account_login: Option<&str>,
    ) -> VibexResult<bool> {
        let updated = conn
            .execute_cached(
                "UPDATE forge_workspace_bindings SET account_login = ?2, updated_at_ms = ?3 WHERE workspace_id = ?1",
                params![workspace_id.as_str(), account_login, unix_timestamp_ms()],
            )
            .map_err(storage_err(
                "forge_binding_account_update_failed",
                "failed to update forge workspace account binding",
            ))?;
        Ok(updated > 0)
    }

    pub fn find_account_login_for_repo(
        conn: &Connection,
        host: &str,
        owner: &str,
        repo_name: &str,
    ) -> VibexResult<Option<String>> {
        conn.query_row_cached(
            "SELECT account_login
             FROM forge_workspace_bindings
             WHERE lower(host) = lower(?1)
               AND lower(owner) = lower(?2)
               AND lower(repo_name) = lower(?3)
               AND account_login IS NOT NULL
             ORDER BY updated_at_ms DESC
             LIMIT 1",
            params![host, owner, repo_name],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map(|opt| opt.flatten())
        .map_err(storage_err(
            "forge_binding_account_lookup_failed",
            "failed to look up bound forge account for repository",
        ))
    }

    // -----------------------------------------------------------------------
    // Snapshot Cache (Stale-While-Revalidate)
    // -----------------------------------------------------------------------

    pub fn put_snapshot(
        conn: &Connection,
        repo_key: &str,
        entity_kind: &str,
        entity_key: &str,
        payload_json: &str,
        ttl_ms: i64,
    ) -> VibexResult<()> {
        let now = unix_timestamp_ms();
        let expires = now.saturating_add(ttl_ms.max(0));
        conn.execute_cached(
            "INSERT INTO forge_snapshot_cache (
                repo_key, entity_kind, entity_key, payload_json, fetched_at_ms, expires_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(repo_key, entity_kind, entity_key) DO UPDATE SET
                payload_json = excluded.payload_json,
                fetched_at_ms = excluded.fetched_at_ms,
                expires_at_ms = excluded.expires_at_ms",
            params![
                repo_key,
                entity_kind,
                entity_key,
                payload_json,
                now,
                expires
            ],
        )
        .map_err(storage_err(
            "forge_snapshot_put_failed",
            "failed to store forge snapshot cache entry",
        ))?;
        Ok(())
    }

    pub fn get_snapshot(
        conn: &Connection,
        repo_key: &str,
        entity_kind: &str,
        entity_key: &str,
    ) -> VibexResult<Option<ForgeCachedSnapshot>> {
        conn.query_row_cached(
            "SELECT payload_json, fetched_at_ms, expires_at_ms
             FROM forge_snapshot_cache
             WHERE repo_key = ?1 AND entity_kind = ?2 AND entity_key = ?3",
            params![repo_key, entity_kind, entity_key],
            |row| {
                Ok(ForgeCachedSnapshot {
                    payload_json: row.get(0)?,
                    fetched_at_ms: row.get(1)?,
                    expires_at_ms: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(storage_err(
            "forge_snapshot_get_failed",
            "failed to query forge snapshot cache",
        ))
    }

    // -----------------------------------------------------------------------
    // Two-Tier Session <-> Forge Entity Links
    // -----------------------------------------------------------------------

    pub fn upsert_session_link(
        conn: &Connection,
        session_id: &VibexSessionId,
        repo_key: &str,
        entity_kind: ForgeEntityKind,
        entity_number: u64,
        strength: ForgeLinkStrength,
        source: ForgeLinkSource,
    ) -> VibexResult<SessionForgeLink> {
        let now = unix_timestamp_ms();
        let id = format!("fsl_{}", Uuid::new_v4().simple());
        let kind_str = enum_to_db(&entity_kind)?;
        let strength_str = enum_to_db(&strength)?;
        let source_str = enum_to_db(&source)?;

        // Never resurrect a previously dismissed `suggested` link via automated scanning;
        // explicit `strong` links promote and clear dismissal.
        conn.execute_cached(
            "INSERT INTO forge_session_links (
                id, session_id, repo_key, entity_kind, entity_number, strength, source, dismissed_at_ms, created_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8)
            ON CONFLICT(session_id, repo_key, entity_kind, entity_number) DO UPDATE SET
                strength = CASE
                    WHEN excluded.strength = 'strong' THEN 'strong'
                    ELSE forge_session_links.strength
                END,
                source = CASE
                    WHEN excluded.strength = 'strong' THEN excluded.source
                    ELSE forge_session_links.source
                END,
                dismissed_at_ms = CASE
                    WHEN excluded.strength = 'strong' THEN NULL
                    ELSE forge_session_links.dismissed_at_ms
                END",
            params![
                id,
                session_id.as_str(),
                repo_key,
                kind_str,
                entity_number as i64,
                strength_str,
                source_str,
                now,
            ],
        )
        .map_err(storage_err(
            "forge_session_link_upsert_failed",
            "failed to upsert forge session link",
        ))?;

        conn.query_row_cached(
            "SELECT id, session_id, repo_key, entity_kind, entity_number, strength, source, dismissed_at_ms, created_at_ms
             FROM forge_session_links
             WHERE session_id = ?1 AND repo_key = ?2 AND entity_kind = ?3 AND entity_number = ?4",
            params![session_id.as_str(), repo_key, kind_str, entity_number as i64],
            map_session_link_row,
        )
        .map_err(storage_err(
            "forge_session_link_get_failed",
            "failed to reload forge session link",
        ))
    }

    pub fn dismiss_session_link(conn: &Connection, link_id: &str) -> VibexResult<bool> {
        let updated = conn
            .execute_cached(
                "UPDATE forge_session_links SET dismissed_at_ms = ?2 WHERE id = ?1",
                params![link_id, unix_timestamp_ms()],
            )
            .map_err(storage_err(
                "forge_session_link_dismiss_failed",
                "failed to dismiss forge session link",
            ))?;
        Ok(updated > 0)
    }

    pub fn list_links_for_session(
        conn: &Connection,
        session_id: &VibexSessionId,
        include_dismissed: bool,
    ) -> VibexResult<Vec<SessionForgeLink>> {
        let sql = if include_dismissed {
            "SELECT id, session_id, repo_key, entity_kind, entity_number, strength, source, dismissed_at_ms, created_at_ms
             FROM forge_session_links WHERE session_id = ?1 ORDER BY created_at_ms DESC"
        } else {
            "SELECT id, session_id, repo_key, entity_kind, entity_number, strength, source, dismissed_at_ms, created_at_ms
             FROM forge_session_links WHERE session_id = ?1 AND dismissed_at_ms IS NULL ORDER BY created_at_ms DESC"
        };
        let mut stmt = conn.prepare_cached(sql).map_err(storage_err(
            "forge_session_link_list_failed",
            "failed to prepare forge session links query",
        ))?;
        let rows = stmt
            .query_map(params![session_id.as_str()], map_session_link_row)
            .map_err(storage_err(
                "forge_session_link_list_failed",
                "failed to query forge session links",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "forge_session_link_list_failed",
                "failed to map forge session link",
            ))?);
        }
        Ok(out)
    }

    pub fn list_links_for_entity(
        conn: &Connection,
        repo_key: &str,
        entity_kind: ForgeEntityKind,
        entity_number: u64,
    ) -> VibexResult<Vec<SessionForgeLink>> {
        let kind_str = enum_to_db(&entity_kind)?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, session_id, repo_key, entity_kind, entity_number, strength, source, dismissed_at_ms, created_at_ms
                 FROM forge_session_links
                 WHERE repo_key = ?1 AND entity_kind = ?2 AND entity_number = ?3 AND dismissed_at_ms IS NULL
                 ORDER BY CASE WHEN strength = 'strong' THEN 0 ELSE 1 END, created_at_ms DESC",
            )
            .map_err(storage_err(
                "forge_entity_links_list_failed",
                "failed to prepare entity session links query",
            ))?;
        let rows = stmt
            .query_map(
                params![repo_key, kind_str, entity_number as i64],
                map_session_link_row,
            )
            .map_err(storage_err(
                "forge_entity_links_list_failed",
                "failed to query entity session links",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "forge_entity_links_list_failed",
                "failed to map entity session link",
            ))?);
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // Post-Merge Worktree Cleanup Offers
    // -----------------------------------------------------------------------

    pub fn ensure_cleanup_offer(
        conn: &Connection,
        repo_key: &str,
        pr_number: u64,
        worktree_path: &str,
    ) -> VibexResult<MergeCleanupOffer> {
        conn.execute_cached(
            "INSERT OR IGNORE INTO forge_pr_cleanup_offers (
                repo_key, pr_number, worktree_path, status, decided_at_ms, decided_by_client
            ) VALUES (?1, ?2, ?3, 'pending', NULL, NULL)",
            params![repo_key, pr_number as i64, worktree_path],
        )
        .map_err(storage_err(
            "forge_cleanup_offer_insert_failed",
            "failed to create merge cleanup offer",
        ))?;

        Self::get_cleanup_offer(conn, repo_key, pr_number, worktree_path)?.ok_or_else(|| {
            VibexError::storage(
                "forge_cleanup_offer_missing",
                "cleanup offer missing after insert",
            )
        })
    }

    pub fn get_cleanup_offer(
        conn: &Connection,
        repo_key: &str,
        pr_number: u64,
        worktree_path: &str,
    ) -> VibexResult<Option<MergeCleanupOffer>> {
        conn.query_row_cached(
            "SELECT repo_key, pr_number, worktree_path, status, decided_at_ms, decided_by_client
             FROM forge_pr_cleanup_offers
             WHERE repo_key = ?1 AND pr_number = ?2 AND worktree_path = ?3",
            params![repo_key, pr_number as i64, worktree_path],
            map_cleanup_offer_row,
        )
        .optional()
        .map_err(storage_err(
            "forge_cleanup_offer_get_failed",
            "failed to fetch merge cleanup offer",
        ))
    }

    pub fn decide_cleanup_offer(
        conn: &Connection,
        repo_key: &str,
        pr_number: u64,
        worktree_path: &str,
        status: MergeCleanupStatus,
        client_id: Option<&str>,
    ) -> VibexResult<MergeCleanupOffer> {
        let now = unix_timestamp_ms();
        let status_str = enum_to_db(&status)?;
        conn.execute_cached(
            "INSERT INTO forge_pr_cleanup_offers (
                repo_key, pr_number, worktree_path, status, decided_at_ms, decided_by_client
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(repo_key, pr_number, worktree_path) DO UPDATE SET
                status = excluded.status,
                decided_at_ms = excluded.decided_at_ms,
                decided_by_client = excluded.decided_by_client",
            params![
                repo_key,
                pr_number as i64,
                worktree_path,
                status_str,
                now,
                client_id
            ],
        )
        .map_err(storage_err(
            "forge_cleanup_offer_decide_failed",
            "failed to record merge cleanup decision",
        ))?;
        Self::get_cleanup_offer(conn, repo_key, pr_number, worktree_path)?.ok_or_else(|| {
            VibexError::storage("forge_cleanup_offer_missing", "cleanup offer missing")
        })
    }

    pub fn list_pending_cleanup_offers(conn: &Connection) -> VibexResult<Vec<MergeCleanupOffer>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT repo_key, pr_number, worktree_path, status, decided_at_ms, decided_by_client
                 FROM forge_pr_cleanup_offers WHERE status = 'pending'",
            )
            .map_err(storage_err(
                "forge_cleanup_offer_list_failed",
                "failed to prepare pending cleanup offers query",
            ))?;
        let rows = stmt
            .query_map([], map_cleanup_offer_row)
            .map_err(storage_err(
                "forge_cleanup_offer_list_failed",
                "failed to query pending cleanup offers",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "forge_cleanup_offer_list_failed",
                "failed to map cleanup offer row",
            ))?);
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // Local Review Drafts & Viewed File State
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn add_review_draft(
        conn: &Connection,
        repo_key: &str,
        pr_number: u64,
        head_sha: &str,
        file_path: &str,
        line_number: Option<u32>,
        side: Option<&str>,
        body: &str,
    ) -> VibexResult<ForgeReviewDraft> {
        let now = unix_timestamp_ms();
        let draft = ForgeReviewDraft {
            id: format!("frd_{}", Uuid::new_v4().simple()),
            repo_key: repo_key.to_string(),
            pr_number,
            head_sha: head_sha.to_string(),
            file_path: file_path.to_string(),
            line_number,
            side: side.map(String::from),
            body: body.to_string(),
            created_at_ms: now,
        };
        conn.execute_cached(
            "INSERT INTO forge_review_drafts (
                id, repo_key, pr_number, head_sha, file_path, line_number, side, body, created_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                draft.id,
                draft.repo_key,
                draft.pr_number as i64,
                draft.head_sha,
                draft.file_path,
                draft.line_number.map(i64::from),
                draft.side,
                draft.body,
                draft.created_at_ms,
            ],
        )
        .map_err(storage_err(
            "forge_review_draft_insert_failed",
            "failed to insert forge review draft",
        ))?;
        Ok(draft)
    }

    pub fn list_review_drafts(
        conn: &Connection,
        repo_key: &str,
        pr_number: u64,
    ) -> VibexResult<Vec<ForgeReviewDraft>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, repo_key, pr_number, head_sha, file_path, line_number, side, body, created_at_ms
                 FROM forge_review_drafts
                 WHERE repo_key = ?1 AND pr_number = ?2
                 ORDER BY created_at_ms ASC",
            )
            .map_err(storage_err(
                "forge_review_draft_list_failed",
                "failed to prepare review drafts query",
            ))?;
        let rows = stmt
            .query_map(params![repo_key, pr_number as i64], map_review_draft_row)
            .map_err(storage_err(
                "forge_review_draft_list_failed",
                "failed to query review drafts",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "forge_review_draft_list_failed",
                "failed to map review draft row",
            ))?);
        }
        Ok(out)
    }

    pub fn delete_review_draft(conn: &Connection, draft_id: &str) -> VibexResult<bool> {
        let deleted = conn
            .execute_cached(
                "DELETE FROM forge_review_drafts WHERE id = ?1",
                params![draft_id],
            )
            .map_err(storage_err(
                "forge_review_draft_delete_failed",
                "failed to delete forge review draft",
            ))?;
        Ok(deleted > 0)
    }

    pub fn clear_review_drafts(
        conn: &Connection,
        repo_key: &str,
        pr_number: u64,
    ) -> VibexResult<usize> {
        conn.execute_cached(
            "DELETE FROM forge_review_drafts WHERE repo_key = ?1 AND pr_number = ?2",
            params![repo_key, pr_number as i64],
        )
        .map_err(storage_err(
            "forge_review_draft_clear_failed",
            "failed to clear forge review drafts",
        ))
    }

    pub fn set_file_viewed(
        conn: &Connection,
        repo_key: &str,
        pr_number: u64,
        head_sha: &str,
        file_path: &str,
        viewed: bool,
    ) -> VibexResult<()> {
        conn.execute_cached(
            "INSERT INTO forge_viewed_files (
                repo_key, pr_number, head_sha, file_path, viewed, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(repo_key, pr_number, head_sha, file_path) DO UPDATE SET
                viewed = excluded.viewed,
                updated_at_ms = excluded.updated_at_ms",
            params![
                repo_key,
                pr_number as i64,
                head_sha,
                file_path,
                if viewed { 1_i64 } else { 0_i64 },
                unix_timestamp_ms(),
            ],
        )
        .map_err(storage_err(
            "forge_viewed_file_set_failed",
            "failed to persist viewed file state",
        ))?;
        Ok(())
    }

    pub fn list_viewed_files(
        conn: &Connection,
        repo_key: &str,
        pr_number: u64,
        head_sha: &str,
    ) -> VibexResult<Vec<String>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT file_path FROM forge_viewed_files
                 WHERE repo_key = ?1 AND pr_number = ?2 AND head_sha = ?3 AND viewed = 1",
            )
            .map_err(storage_err(
                "forge_viewed_file_list_failed",
                "failed to prepare viewed files query",
            ))?;
        let rows = stmt
            .query_map(params![repo_key, pr_number as i64, head_sha], |row| {
                row.get::<_, String>(0)
            })
            .map_err(storage_err(
                "forge_viewed_file_list_failed",
                "failed to query viewed files",
            ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "forge_viewed_file_list_failed",
                "failed to read viewed file row",
            ))?);
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // Write-Operation Idempotency Ledger
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn claim_action_prepared(
        conn: &mut Connection,
        idempotency_key: &str,
        action_kind: &str,
        repo_key: &str,
        entity_number: Option<u64>,
        expected_head_sha: Option<&str>,
        op_marker: &str,
    ) -> VibexResult<ForgeActionClaimOutcome> {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_err(
                "forge_ledger_tx_failed",
                "failed to start forge action ledger transaction",
            ))?;

        let existing = tx
            .query_row_cached(
                "SELECT idempotency_key, action_kind, repo_key, entity_number, expected_head_sha,
                        op_marker, state, remote_ref_json, last_error, created_at_ms, updated_at_ms
                 FROM forge_action_ledger WHERE idempotency_key = ?1",
                params![idempotency_key],
                map_ledger_row,
            )
            .optional()
            .map_err(storage_err(
                "forge_ledger_get_failed",
                "failed to inspect forge action ledger",
            ))?;

        let now = unix_timestamp_ms();
        if let Some(entry) = existing {
            let outcome = match entry.state {
                ForgeActionState::Committed => ForgeActionClaimOutcome::AlreadyCommitted(entry),
                ForgeActionState::Prepared | ForgeActionState::Attempted => {
                    ForgeActionClaimOutcome::InFlight(entry)
                }
                ForgeActionState::Unknown => ForgeActionClaimOutcome::NeedsReconcile(entry),
                ForgeActionState::NotExecuted => {
                    tx.execute_cached(
                        "UPDATE forge_action_ledger
                         SET state = 'prepared', last_error = NULL, updated_at_ms = ?2
                         WHERE idempotency_key = ?1",
                        params![idempotency_key, now],
                    )
                    .map_err(storage_err(
                        "forge_ledger_reclaim_failed",
                        "failed to reclaim not_executed forge ledger entry",
                    ))?;
                    let mut reclaimed = entry;
                    reclaimed.state = ForgeActionState::Prepared;
                    reclaimed.last_error = None;
                    reclaimed.updated_at_ms = now;
                    ForgeActionClaimOutcome::Claimed(reclaimed)
                }
            };
            tx.commit().map_err(storage_err(
                "forge_ledger_commit_failed",
                "failed to commit forge ledger transaction",
            ))?;
            return Ok(outcome);
        }

        let entry = ForgeActionLedgerEntry {
            idempotency_key: idempotency_key.to_string(),
            action_kind: action_kind.to_string(),
            repo_key: repo_key.to_string(),
            entity_number,
            expected_head_sha: expected_head_sha.map(String::from),
            op_marker: op_marker.to_string(),
            state: ForgeActionState::Prepared,
            remote_ref_json: None,
            last_error: None,
            created_at_ms: now,
            updated_at_ms: now,
        };

        tx.execute_cached(
            "INSERT INTO forge_action_ledger (
                idempotency_key, action_kind, repo_key, entity_number, expected_head_sha,
                op_marker, state, remote_ref_json, last_error, created_at_ms, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'prepared', NULL, NULL, ?7, ?8)",
            params![
                entry.idempotency_key,
                entry.action_kind,
                entry.repo_key,
                entry.entity_number.map(|n| n as i64),
                entry.expected_head_sha,
                entry.op_marker,
                entry.created_at_ms,
                entry.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "forge_ledger_insert_failed",
            "failed to insert forge action ledger row",
        ))?;

        tx.commit().map_err(storage_err(
            "forge_ledger_commit_failed",
            "failed to commit forge ledger claim",
        ))?;
        Ok(ForgeActionClaimOutcome::Claimed(entry))
    }

    pub fn mark_action_attempted(conn: &Connection, idempotency_key: &str) -> VibexResult<()> {
        conn.execute_cached(
            "UPDATE forge_action_ledger SET state = 'attempted', updated_at_ms = ?2 WHERE idempotency_key = ?1",
            params![idempotency_key, unix_timestamp_ms()],
        )
        .map_err(storage_err(
            "forge_ledger_attempted_failed",
            "failed to transition forge action to attempted",
        ))?;
        Ok(())
    }

    pub fn mark_action_committed(
        conn: &Connection,
        idempotency_key: &str,
        entity_number: Option<u64>,
        remote_ref_json: Option<&str>,
    ) -> VibexResult<()> {
        conn.execute_cached(
            "UPDATE forge_action_ledger
             SET state = 'committed',
                 entity_number = COALESCE(?2, entity_number),
                 remote_ref_json = ?3,
                 last_error = NULL,
                 updated_at_ms = ?4
             WHERE idempotency_key = ?1",
            params![
                idempotency_key,
                entity_number.map(|n| n as i64),
                remote_ref_json,
                unix_timestamp_ms(),
            ],
        )
        .map_err(storage_err(
            "forge_ledger_committed_failed",
            "failed to transition forge action to committed",
        ))?;
        Ok(())
    }

    pub fn mark_action_not_executed(
        conn: &Connection,
        idempotency_key: &str,
        error: &str,
    ) -> VibexResult<()> {
        conn.execute_cached(
            "UPDATE forge_action_ledger
             SET state = 'not_executed', last_error = ?2, updated_at_ms = ?3
             WHERE idempotency_key = ?1",
            params![idempotency_key, error, unix_timestamp_ms()],
        )
        .map_err(storage_err(
            "forge_ledger_not_executed_failed",
            "failed to transition forge action to not_executed",
        ))?;
        Ok(())
    }

    pub fn mark_action_unknown(
        conn: &Connection,
        idempotency_key: &str,
        error: &str,
    ) -> VibexResult<()> {
        conn.execute_cached(
            "UPDATE forge_action_ledger
             SET state = 'unknown', last_error = ?2, updated_at_ms = ?3
             WHERE idempotency_key = ?1",
            params![idempotency_key, error, unix_timestamp_ms()],
        )
        .map_err(storage_err(
            "forge_ledger_unknown_failed",
            "failed to transition forge action to unknown",
        ))?;
        Ok(())
    }

    pub fn list_unknown_actions(conn: &Connection) -> VibexResult<Vec<ForgeActionLedgerEntry>> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT idempotency_key, action_kind, repo_key, entity_number, expected_head_sha,
                        op_marker, state, remote_ref_json, last_error, created_at_ms, updated_at_ms
                 FROM forge_action_ledger
                 WHERE state IN ('unknown', 'attempted')
                 ORDER BY updated_at_ms ASC",
            )
            .map_err(storage_err(
                "forge_ledger_list_unknown_failed",
                "failed to prepare unknown actions query",
            ))?;
        let rows = stmt.query_map([], map_ledger_row).map_err(storage_err(
            "forge_ledger_list_unknown_failed",
            "failed to query unknown actions",
        ))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage_err(
                "forge_ledger_list_unknown_failed",
                "failed to map ledger row",
            ))?);
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // PR / Issue AI Usage Attribution Rollup
    // -----------------------------------------------------------------------

    pub fn rollup_usage_for_entity(
        conn: &Connection,
        repo_key: &str,
        entity_kind: ForgeEntityKind,
        entity_number: u64,
    ) -> VibexResult<ForgeUsageAttribution> {
        let kind_str = enum_to_db(&entity_kind)?;
        let linked_sessions: Vec<String> = {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT DISTINCT session_id
                     FROM forge_session_links
                     WHERE repo_key = ?1
                       AND entity_kind = ?2
                       AND entity_number = ?3
                       AND strength = 'strong'
                       AND dismissed_at_ms IS NULL",
                )
                .map_err(storage_err(
                    "forge_usage_links_failed",
                    "failed to query linked sessions for usage rollup",
                ))?;
            let rows = stmt
                .query_map(params![repo_key, kind_str, entity_number as i64], |r| {
                    r.get::<_, String>(0)
                })
                .map_err(storage_err(
                    "forge_usage_links_failed",
                    "failed to read linked sessions for usage rollup",
                ))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row.map_err(storage_err(
                    "forge_usage_links_failed",
                    "failed to map linked session id",
                ))?);
            }
            ids
        };

        if linked_sessions.is_empty() {
            return Ok(ForgeUsageAttribution::default());
        }

        let mut total_in = 0u64;
        let mut total_out = 0u64;
        let mut total_cache = 0u64;
        let mut total_all = 0u64;

        for session_id in &linked_sessions {
            let (i, o, c, t): (i64, i64, i64, i64) = conn
                .query_row_cached(
                    "SELECT
                        COALESCE(SUM(input_delta), 0),
                        COALESCE(SUM(output_delta), 0),
                        COALESCE(SUM(cached_read_delta), 0),
                        COALESCE(SUM(total_delta), 0)
                     FROM agent_turn_usage_facts
                     WHERE session_id = ?1",
                    params![session_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .unwrap_or((0, 0, 0, 0));
            total_in = total_in.saturating_add(u64::try_from(i).unwrap_or(0));
            total_out = total_out.saturating_add(u64::try_from(o).unwrap_or(0));
            total_cache = total_cache.saturating_add(u64::try_from(c).unwrap_or(0));
            let row_total = u64::try_from(t).unwrap_or(0);
            total_all = total_all.saturating_add(if row_total > 0 {
                row_total
            } else {
                u64::try_from(i)
                    .unwrap_or(0)
                    .saturating_add(u64::try_from(o).unwrap_or(0))
            });
        }

        // Conservative blended cost estimate in micro-USD ($3/M input, $15/M output, $0.30/M cache read)
        // when exact provider billing tables aren't attached to the fact row.
        let est_micro_usd = total_in
            .saturating_mul(3)
            .saturating_add(total_out.saturating_mul(15))
            .saturating_add(total_cache / 3);

        Ok(ForgeUsageAttribution {
            linked_session_count: linked_sessions.len() as u32,
            input_tokens: total_in,
            output_tokens: total_out,
            cache_read_tokens: total_cache,
            total_tokens: total_all,
            estimated_cost_micro_usd: est_micro_usd,
            ci_autofix_attempts: 0,
        })
    }
}

// ---------------------------------------------------------------------------
// Row Mappers
// ---------------------------------------------------------------------------

fn map_binding_row(row: &Row<'_>) -> rusqlite::Result<ForgeWorkspaceBinding> {
    let kind: ForgeKind = enum_from_db_sql(row.get("forge_kind")?)?;
    Ok(ForgeWorkspaceBinding {
        workspace_id: parse_id_sql(row.get("workspace_id")?, WorkspaceId::parse)?,
        repo: ForgeRepoRef {
            kind,
            host: row.get("host")?,
            owner: row.get("owner")?,
            name: row.get("repo_name")?,
            remote_name: row.get("remote_name")?,
        },
        account_login: row.get("account_login")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn map_session_link_row(row: &Row<'_>) -> rusqlite::Result<SessionForgeLink> {
    let entity_number: i64 = row.get("entity_number")?;
    Ok(SessionForgeLink {
        id: row.get("id")?,
        session_id: parse_id_sql(row.get("session_id")?, VibexSessionId::parse)?,
        repo_key: row.get("repo_key")?,
        entity_kind: enum_from_db_sql(row.get("entity_kind")?)?,
        entity_number: u64::try_from(entity_number).unwrap_or(0),
        strength: enum_from_db_sql(row.get("strength")?)?,
        source: enum_from_db_sql(row.get("source")?)?,
        dismissed_at_ms: row.get("dismissed_at_ms")?,
        created_at_ms: row.get("created_at_ms")?,
    })
}

fn map_cleanup_offer_row(row: &Row<'_>) -> rusqlite::Result<MergeCleanupOffer> {
    let pr_number: i64 = row.get("pr_number")?;
    Ok(MergeCleanupOffer {
        repo_key: row.get("repo_key")?,
        pr_number: u64::try_from(pr_number).unwrap_or(0),
        worktree_path: row.get("worktree_path")?,
        status: enum_from_db_sql(row.get("status")?)?,
        decided_at_ms: row.get("decided_at_ms")?,
        decided_by_client: row.get("decided_by_client")?,
    })
}

fn map_review_draft_row(row: &Row<'_>) -> rusqlite::Result<ForgeReviewDraft> {
    let pr_number: i64 = row.get("pr_number")?;
    let line: Option<i64> = row.get("line_number")?;
    Ok(ForgeReviewDraft {
        id: row.get("id")?,
        repo_key: row.get("repo_key")?,
        pr_number: u64::try_from(pr_number).unwrap_or(0),
        head_sha: row.get("head_sha")?,
        file_path: row.get("file_path")?,
        line_number: line.and_then(|v| u32::try_from(v).ok()),
        side: row.get("side")?,
        body: row.get("body")?,
        created_at_ms: row.get("created_at_ms")?,
    })
}

fn map_ledger_row(row: &Row<'_>) -> rusqlite::Result<ForgeActionLedgerEntry> {
    let entity_number: Option<i64> = row.get("entity_number")?;
    Ok(ForgeActionLedgerEntry {
        idempotency_key: row.get("idempotency_key")?,
        action_kind: row.get("action_kind")?,
        repo_key: row.get("repo_key")?,
        entity_number: entity_number.and_then(|v| u64::try_from(v).ok()),
        expected_head_sha: row.get("expected_head_sha")?,
        op_marker: row.get("op_marker")?,
        state: enum_from_db_sql(row.get("state")?)?,
        remote_ref_json: row.get("remote_ref_json")?,
        last_error: row.get("last_error")?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_in_memory_database() -> VibexResult<Connection> {
        let mut conn = Connection::open_in_memory()
            .map_err(|e| VibexError::storage("db_open_in_memory_failed", e.to_string()))?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| VibexError::storage("db_pragma_failed", e.to_string()))?;
        crate::apply_migrations(&mut conn)?;
        Ok(conn)
    }

    #[test]
    fn workspace_binding_supports_nullable_account_rollback() {
        let conn = open_in_memory_database().unwrap();
        let ws_id = WorkspaceId::new();
        let binding = ForgeWorkspaceBinding {
            workspace_id: ws_id.clone(),
            repo: ForgeRepoRef {
                kind: ForgeKind::GitHub,
                host: "github.com".to_string(),
                owner: "vibex-ai".to_string(),
                name: "vibex".to_string(),
                remote_name: "origin".to_string(),
            },
            account_login: Some("work-octocat".to_string()),
            updated_at_ms: unix_timestamp_ms(),
        };
        ForgeRepository::upsert_workspace_binding(&conn, &binding).unwrap();
        let loaded = ForgeRepository::get_workspace_binding(&conn, &ws_id)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.account_login.as_deref(), Some("work-octocat"));

        // Rollback to CLI default (`NULL`).
        assert!(ForgeRepository::set_workspace_account_login(&conn, &ws_id, None).unwrap());
        let cleared = ForgeRepository::get_workspace_binding(&conn, &ws_id)
            .unwrap()
            .unwrap();
        assert_eq!(cleared.account_login, None);
    }

    #[test]
    fn action_ledger_enforces_idempotency_and_reclaim() {
        let mut conn = open_in_memory_database().unwrap();
        let key = "comment:github.com/a/b#1:req-1";
        let marker = "<!-- vibex-op:12345678 -->";

        let c1 = ForgeRepository::claim_action_prepared(
            &mut conn,
            key,
            "post_comment",
            "github.com/a/b",
            Some(1),
            None,
            marker,
        )
        .unwrap();
        assert!(matches!(c1, ForgeActionClaimOutcome::Claimed(_)));

        // Concurrent claim sees InFlight.
        let c2 = ForgeRepository::claim_action_prepared(
            &mut conn,
            key,
            "post_comment",
            "github.com/a/b",
            Some(1),
            None,
            marker,
        )
        .unwrap();
        assert!(matches!(c2, ForgeActionClaimOutcome::InFlight(_)));

        // Fail safely before remote execution -> reclaimable.
        ForgeRepository::mark_action_not_executed(&conn, key, "422 validation").unwrap();
        let c3 = ForgeRepository::claim_action_prepared(
            &mut conn,
            key,
            "post_comment",
            "github.com/a/b",
            Some(1),
            None,
            marker,
        )
        .unwrap();
        assert!(matches!(c3, ForgeActionClaimOutcome::Claimed(_)));

        // Commit -> subsequent calls replay AlreadyCommitted.
        ForgeRepository::mark_action_attempted(&conn, key).unwrap();
        ForgeRepository::mark_action_committed(&conn, key, Some(1), Some(r#"{"url":"https://x"}"#))
            .unwrap();
        let c4 = ForgeRepository::claim_action_prepared(
            &mut conn,
            key,
            "post_comment",
            "github.com/a/b",
            Some(1),
            None,
            marker,
        )
        .unwrap();
        assert!(matches!(c4, ForgeActionClaimOutcome::AlreadyCommitted(_)));
    }

    #[test]
    fn session_links_preserve_dismissal_until_promoted_strong() {
        let conn = open_in_memory_database().unwrap();
        let sid = VibexSessionId::new();
        let link = ForgeRepository::upsert_session_link(
            &conn,
            &sid,
            "github.com/vibex-ai/vibex",
            ForgeEntityKind::Pr,
            418,
            ForgeLinkStrength::Suggested,
            ForgeLinkSource::TranscriptScan,
        )
        .unwrap();
        ForgeRepository::dismiss_session_link(&conn, &link.id).unwrap();
        assert!(
            ForgeRepository::list_links_for_session(&conn, &sid, false)
                .unwrap()
                .is_empty()
        );

        // Automated rescan must not resurrect dismissed suggestion.
        ForgeRepository::upsert_session_link(
            &conn,
            &sid,
            "github.com/vibex-ai/vibex",
            ForgeEntityKind::Pr,
            418,
            ForgeLinkStrength::Suggested,
            ForgeLinkSource::TranscriptScan,
        )
        .unwrap();
        assert!(
            ForgeRepository::list_links_for_session(&conn, &sid, false)
                .unwrap()
                .is_empty()
        );

        // Explicit Strong link clears dismissal and promotes.
        let promoted = ForgeRepository::upsert_session_link(
            &conn,
            &sid,
            "github.com/vibex-ai/vibex",
            ForgeEntityKind::Pr,
            418,
            ForgeLinkStrength::Strong,
            ForgeLinkSource::Manual,
        )
        .unwrap();
        assert_eq!(promoted.strength, ForgeLinkStrength::Strong);
        assert_eq!(
            ForgeRepository::list_links_for_session(&conn, &sid, false)
                .unwrap()
                .len(),
            1
        );
    }
}
