//! Durable persistence for Vibex plugins, installed version snapshots,
//! permission grants, non-secret settings, OS keychain secret references,
//! security advisories, atomic mutation ledger, and publish drafts
//! (schema migration 112).

use crate::CachedConnectionExt as _;
use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;
use vibex_core::{
    InstalledPlugin, PluginActionKind, PluginActionLedgerEntry, PluginActionStatus, PluginAdvisory,
    PluginAdvisorySeverity, PluginAutoUpdatePolicy, PluginCategory, PluginId, PluginLifecycleState,
    PluginManifest, PluginPermissionGrant, PluginPublishedDraft, PluginSecretStatus,
    PluginSettingEntry, PluginSourceKind, PluginTrustTier, PluginVersionRecord, PluginVisibility,
    VibexError, VibexResult, VibexSessionId, unix_timestamp_ms,
};

use crate::{
    AppliedMigrations, enum_from_db_sql, enum_to_db, json_from_db_sql, json_to_db, storage_err,
};

const VERSION: i64 = 112;
const NAME: &str = "plugin_system_foundation";

const PLUGIN_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS plugins (
    plugin_id               TEXT PRIMARY KEY,
    slug                    TEXT NOT NULL,
    display_name            TEXT NOT NULL,
    source_kind             TEXT NOT NULL,
    trust_tier              TEXT NOT NULL,
    category                TEXT NOT NULL,
    lifecycle_state         TEXT NOT NULL,
    installed_version       TEXT NOT NULL,
    pinned_version          TEXT NULL,
    auto_update_policy      TEXT NOT NULL DEFAULT 'default',
    expose_tools_to_agents  INTEGER NOT NULL DEFAULT 1,
    idle_keep_forever       INTEGER NOT NULL DEFAULT 0,
    source_uri              TEXT NULL,
    created_by_session_id   TEXT NULL,
    active_content_sha256   TEXT NOT NULL,
    manifest_json           TEXT NOT NULL,
    last_used_at_ms         INTEGER NULL,
    last_error_code         TEXT NULL,
    last_error_message      TEXT NULL,
    installed_at_ms         INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    deleted_at_ms           INTEGER NULL
);

CREATE INDEX IF NOT EXISTS idx_plugins_active_state
    ON plugins(deleted_at_ms, lifecycle_state, updated_at_ms DESC);

CREATE TABLE IF NOT EXISTS plugin_versions (
    plugin_id               TEXT NOT NULL,
    version                 TEXT NOT NULL,
    content_sha256          TEXT NOT NULL,
    install_dir             TEXT NOT NULL,
    signature_verified      INTEGER NOT NULL DEFAULT 0,
    manifest_json           TEXT NOT NULL,
    installed_at_ms         INTEGER NOT NULL,
    PRIMARY KEY (plugin_id, version)
);

CREATE INDEX IF NOT EXISTS idx_plugin_versions_plugin
    ON plugin_versions(plugin_id, installed_at_ms DESC);

CREATE TABLE IF NOT EXISTS plugin_permissions (
    plugin_id               TEXT NOT NULL,
    capability_key          TEXT NOT NULL,
    granted                 INTEGER NOT NULL,
    granted_version         TEXT NOT NULL,
    granted_at_ms           INTEGER NOT NULL,
    PRIMARY KEY (plugin_id, capability_key)
);

CREATE TABLE IF NOT EXISTS plugin_settings (
    plugin_id               TEXT NOT NULL,
    setting_key             TEXT NOT NULL,
    value_json              TEXT NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    PRIMARY KEY (plugin_id, setting_key)
);

CREATE TABLE IF NOT EXISTS plugin_secret_refs (
    secret_ref_id           TEXT PRIMARY KEY,
    plugin_id               TEXT NOT NULL,
    setting_key             TEXT NOT NULL,
    backend                 TEXT NOT NULL,
    setup_state             TEXT NOT NULL,
    lookup_key              TEXT NOT NULL,
    redacted_hint           TEXT NOT NULL,
    updated_at_ms           INTEGER NOT NULL,
    UNIQUE (plugin_id, setting_key)
);

CREATE TABLE IF NOT EXISTS plugin_advisories (
    advisory_id             TEXT PRIMARY KEY,
    plugin_id               TEXT NOT NULL,
    affected_version_range  TEXT NOT NULL,
    severity                TEXT NOT NULL,
    reason                  TEXT NOT NULL,
    reference_url           TEXT NULL,
    fetched_at_ms           INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_plugin_advisories_plugin
    ON plugin_advisories(plugin_id, severity);

CREATE TABLE IF NOT EXISTS plugin_action_ledger (
    idempotency_key         TEXT PRIMARY KEY,
    plugin_id               TEXT NOT NULL,
    action_kind             TEXT NOT NULL,
    status                  TEXT NOT NULL,
    error_code              TEXT NULL,
    created_at_ms           INTEGER NOT NULL,
    updated_at_ms           INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_plugin_action_ledger_plugin
    ON plugin_action_ledger(plugin_id, created_at_ms DESC);

CREATE TABLE IF NOT EXISTS plugin_published_drafts (
    draft_id                TEXT PRIMARY KEY,
    slug                    TEXT NOT NULL,
    source_dir              TEXT NOT NULL,
    version                 TEXT NOT NULL,
    visibility              TEXT NOT NULL,
    release_notes           TEXT NOT NULL,
    last_check_json         TEXT NOT NULL,
    updated_at_ms           INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_plugin_published_drafts_slug
    ON plugin_published_drafts(slug, updated_at_ms DESC);
"#;

fn table_exists(conn: &Connection, table: &str) -> VibexResult<bool> {
    let found: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![table],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage_err(
            "migration_apply_failed",
            "failed to inspect existing SQLite tables",
        ))?;
    Ok(found.is_some())
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> VibexResult<bool> {
    let pragma = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&pragma).map_err(storage_err(
        "migration_apply_failed",
        "failed to inspect SQLite table columns",
    ))?;
    let mut rows = stmt.query([]).map_err(storage_err(
        "migration_apply_failed",
        "failed to query SQLite table columns",
    ))?;
    while let Some(row) = rows.next().map_err(storage_err(
        "migration_apply_failed",
        "failed to read SQLite table column info",
    ))? {
        let name: String = row.get(1).map_err(storage_err(
            "migration_apply_failed",
            "failed to decode SQLite table column name",
        ))?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Non-destructively archives a pre-v112 experimental plugin table whose column
/// layout differs from `PLUGIN_SCHEMA_SQL` so migration 112 can create the
/// authoritative schema cleanly without losing legacy rows.
fn archive_incompatible_legacy_table(
    conn: &Connection,
    table: &str,
    required_column: &str,
    archive_name: &str,
) -> VibexResult<()> {
    if !table_exists(conn, table)? || table_has_column(conn, table, required_column)? {
        return Ok(());
    }
    let sql = if table_exists(conn, archive_name)? {
        format!("DROP TABLE {table}")
    } else {
        format!("ALTER TABLE {table} RENAME TO {archive_name}")
    };
    conn.execute_batch(&sql).map_err(storage_err(
        "migration_apply_failed",
        "failed to archive incompatible legacy plugin table",
    ))?;
    Ok(())
}

pub(crate) fn apply_plugin_system(
    conn: &mut Connection,
    migrations: &mut AppliedMigrations,
) -> VibexResult<()> {
    if migrations.contains(VERSION) {
        return Ok(());
    }
    let tx = conn.transaction().map_err(storage_err(
        "migration_transaction_failed",
        "failed to start the plugin system migration transaction",
    ))?;
    archive_incompatible_legacy_table(
        &tx,
        "plugins",
        "lifecycle_state",
        "legacy_plugins_pre_v112",
    )?;
    archive_incompatible_legacy_table(
        &tx,
        "plugin_versions",
        "content_sha256",
        "legacy_plugin_versions_pre_v112",
    )?;
    tx.execute_batch(PLUGIN_SCHEMA_SQL).map_err(storage_err(
        "migration_apply_failed",
        "failed to create plugin system tables",
    ))?;
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at_ms) VALUES (?1, ?2, ?3)",
        params![VERSION, NAME, unix_timestamp_ms()],
    )
    .map_err(storage_err(
        "migration_record_failed",
        "failed to record the plugin system migration",
    ))?;
    tx.commit().map_err(storage_err(
        "migration_commit_failed",
        "failed to commit the plugin system migration",
    ))?;
    migrations.record_label(VERSION, format!("{VERSION}_{NAME}"));
    Ok(())
}

/// Outcome of attempting to atomically claim an idempotent plugin mutation in
/// `plugin_action_ledger`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginActionClaim {
    Claimed,
    AlreadyInFlight(PluginActionLedgerEntry),
    AlreadySettled(PluginActionLedgerEntry),
}

pub struct PluginRepository;

impl PluginRepository {
    pub fn upsert_plugin(conn: &Connection, plugin: &InstalledPlugin) -> VibexResult<()> {
        let source_kind = enum_to_db(&plugin.source_kind)?;
        let trust_tier = enum_to_db(&plugin.trust_tier)?;
        let category = enum_to_db(&plugin.category)?;
        let lifecycle_state = enum_to_db(&plugin.lifecycle_state)?;
        let auto_update_policy = enum_to_db(&plugin.auto_update_policy)?;
        let manifest_json = json_to_db(&plugin.manifest)?;

        conn.execute_cached(
            "
            INSERT INTO plugins (
                plugin_id, slug, display_name, source_kind, trust_tier, category,
                lifecycle_state, installed_version, pinned_version, auto_update_policy,
                expose_tools_to_agents, idle_keep_forever, source_uri, created_by_session_id,
                active_content_sha256, manifest_json, last_used_at_ms, last_error_code,
                last_error_message, installed_at_ms, updated_at_ms, deleted_at_ms
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10,
                ?11, ?12, ?13, ?14,
                ?15, ?16, ?17, ?18,
                ?19, ?20, ?21, NULL
            )
            ON CONFLICT(plugin_id) DO UPDATE SET
                slug = excluded.slug,
                display_name = excluded.display_name,
                source_kind = excluded.source_kind,
                trust_tier = excluded.trust_tier,
                category = excluded.category,
                lifecycle_state = excluded.lifecycle_state,
                installed_version = excluded.installed_version,
                pinned_version = excluded.pinned_version,
                auto_update_policy = excluded.auto_update_policy,
                expose_tools_to_agents = excluded.expose_tools_to_agents,
                idle_keep_forever = excluded.idle_keep_forever,
                source_uri = excluded.source_uri,
                created_by_session_id = excluded.created_by_session_id,
                active_content_sha256 = excluded.active_content_sha256,
                manifest_json = excluded.manifest_json,
                last_used_at_ms = excluded.last_used_at_ms,
                last_error_code = excluded.last_error_code,
                last_error_message = excluded.last_error_message,
                updated_at_ms = excluded.updated_at_ms,
                deleted_at_ms = NULL
            ",
            params![
                plugin.plugin_id.as_str(),
                plugin.slug,
                plugin.display_name,
                source_kind,
                trust_tier,
                category,
                lifecycle_state,
                plugin.installed_version,
                plugin.pinned_version,
                auto_update_policy,
                i64::from(plugin.expose_tools_to_agents),
                i64::from(plugin.idle_keep_forever),
                plugin.source_uri,
                plugin
                    .created_by_session_id
                    .as_ref()
                    .map(VibexSessionId::as_str),
                plugin.active_content_sha256,
                manifest_json,
                plugin.last_used_at_ms,
                plugin.last_error_code,
                plugin.last_error_message,
                plugin.installed_at_ms,
                plugin.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "plugin_upsert_failed",
            "failed to persist plugin record",
        ))?;
        Ok(())
    }

    pub fn get_plugin(
        conn: &Connection,
        plugin_id: &PluginId,
    ) -> VibexResult<Option<InstalledPlugin>> {
        conn.query_row_cached(
            "
            SELECT
                plugin_id, slug, display_name, source_kind, trust_tier, category,
                lifecycle_state, installed_version, pinned_version, auto_update_policy,
                expose_tools_to_agents, idle_keep_forever, source_uri, created_by_session_id,
                active_content_sha256, manifest_json, last_used_at_ms, last_error_code,
                last_error_message, installed_at_ms, updated_at_ms
            FROM plugins
            WHERE plugin_id = ?1 AND deleted_at_ms IS NULL
            ",
            params![plugin_id.as_str()],
            row_to_installed_plugin,
        )
        .optional()
        .map_err(storage_err(
            "plugin_lookup_failed",
            "failed to query plugin record",
        ))
    }

    pub fn list_plugins(conn: &Connection) -> VibexResult<Vec<InstalledPlugin>> {
        let mut stmt = conn
            .prepare_cached(
                "
                SELECT
                    plugin_id, slug, display_name, source_kind, trust_tier, category,
                    lifecycle_state, installed_version, pinned_version, auto_update_policy,
                    expose_tools_to_agents, idle_keep_forever, source_uri, created_by_session_id,
                    active_content_sha256, manifest_json, last_used_at_ms, last_error_code,
                    last_error_message, installed_at_ms, updated_at_ms
                FROM plugins
                WHERE deleted_at_ms IS NULL
                ORDER BY display_name COLLATE NOCASE ASC, plugin_id ASC
                ",
            )
            .map_err(storage_err(
                "plugin_list_prepare_failed",
                "failed to prepare plugin list query",
            ))?;
        let rows = stmt
            .query_map([], row_to_installed_plugin)
            .map_err(storage_err(
                "plugin_list_failed",
                "failed to read installed plugins",
            ))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err(
            "plugin_list_decode_failed",
            "failed to decode installed plugin row",
        ))
    }

    pub fn soft_delete_plugin(
        conn: &Connection,
        plugin_id: &PluginId,
        now_ms: i64,
    ) -> VibexResult<bool> {
        let affected = conn
            .execute_cached(
                "
                UPDATE plugins
                SET deleted_at_ms = ?2, updated_at_ms = ?2
                WHERE plugin_id = ?1 AND deleted_at_ms IS NULL
                ",
                params![plugin_id.as_str(), now_ms],
            )
            .map_err(storage_err(
                "plugin_delete_failed",
                "failed to soft-delete plugin record",
            ))?;
        Ok(affected > 0)
    }

    pub fn set_lifecycle_state(
        conn: &Connection,
        plugin_id: &PluginId,
        state: PluginLifecycleState,
        error_code: Option<&str>,
        error_message: Option<&str>,
        now_ms: i64,
    ) -> VibexResult<bool> {
        let state_str = enum_to_db(&state)?;
        let affected = conn
            .execute_cached(
                "
                UPDATE plugins
                SET lifecycle_state = ?2,
                    last_error_code = ?3,
                    last_error_message = ?4,
                    updated_at_ms = ?5
                WHERE plugin_id = ?1 AND deleted_at_ms IS NULL
                ",
                params![
                    plugin_id.as_str(),
                    state_str,
                    error_code,
                    error_message,
                    now_ms
                ],
            )
            .map_err(storage_err(
                "plugin_state_update_failed",
                "failed to update plugin lifecycle state",
            ))?;
        Ok(affected > 0)
    }

    pub fn set_pinned_version(
        conn: &Connection,
        plugin_id: &PluginId,
        pinned_version: Option<&str>,
        now_ms: i64,
    ) -> VibexResult<bool> {
        let affected = conn
            .execute_cached(
                "
                UPDATE plugins
                SET pinned_version = ?2, updated_at_ms = ?3
                WHERE plugin_id = ?1 AND deleted_at_ms IS NULL
                ",
                params![plugin_id.as_str(), pinned_version, now_ms],
            )
            .map_err(storage_err(
                "plugin_pin_update_failed",
                "failed to update pinned plugin version",
            ))?;
        Ok(affected > 0)
    }

    pub fn set_auto_update_policy(
        conn: &Connection,
        plugin_id: &PluginId,
        policy: PluginAutoUpdatePolicy,
        now_ms: i64,
    ) -> VibexResult<bool> {
        let policy_str = enum_to_db(&policy)?;
        let affected = conn
            .execute_cached(
                "
                UPDATE plugins
                SET auto_update_policy = ?2, updated_at_ms = ?3
                WHERE plugin_id = ?1 AND deleted_at_ms IS NULL
                ",
                params![plugin_id.as_str(), policy_str, now_ms],
            )
            .map_err(storage_err(
                "plugin_auto_update_failed",
                "failed to update plugin auto-update policy",
            ))?;
        Ok(affected > 0)
    }

    pub fn set_expose_tools_to_agents(
        conn: &Connection,
        plugin_id: &PluginId,
        expose: bool,
        now_ms: i64,
    ) -> VibexResult<bool> {
        let affected = conn
            .execute_cached(
                "
                UPDATE plugins
                SET expose_tools_to_agents = ?2, updated_at_ms = ?3
                WHERE plugin_id = ?1 AND deleted_at_ms IS NULL
                ",
                params![plugin_id.as_str(), i64::from(expose), now_ms],
            )
            .map_err(storage_err(
                "plugin_tools_exposure_failed",
                "failed to update plugin MCP tool exposure",
            ))?;
        Ok(affected > 0)
    }

    pub fn mark_idle_keep_forever(
        conn: &Connection,
        plugin_ids: &[PluginId],
        now_ms: i64,
    ) -> VibexResult<usize> {
        let mut updated = 0usize;
        for plugin_id in plugin_ids {
            updated += conn
                .execute_cached(
                    "
                    UPDATE plugins
                    SET idle_keep_forever = 1, updated_at_ms = ?2
                    WHERE plugin_id = ?1 AND deleted_at_ms IS NULL
                    ",
                    params![plugin_id.as_str(), now_ms],
                )
                .map_err(storage_err(
                    "plugin_keep_update_failed",
                    "failed to mark plugin as permanently kept",
                ))?;
        }
        Ok(updated)
    }

    pub fn touch_last_used(
        conn: &Connection,
        plugin_id: &PluginId,
        now_ms: i64,
    ) -> VibexResult<bool> {
        let affected = conn
            .execute_cached(
                "
                UPDATE plugins
                SET last_used_at_ms = ?2
                WHERE plugin_id = ?1 AND deleted_at_ms IS NULL
                ",
                params![plugin_id.as_str(), now_ms],
            )
            .map_err(storage_err(
                "plugin_last_used_failed",
                "failed to update plugin last-used timestamp",
            ))?;
        Ok(affected > 0)
    }

    // -----------------------------------------------------------------------
    // Installed Versions & Atomic Version Switching
    // -----------------------------------------------------------------------

    pub fn upsert_version(conn: &Connection, record: &PluginVersionRecord) -> VibexResult<()> {
        let manifest_json = json_to_db(&record.manifest)?;
        conn.execute_cached(
            "
            INSERT INTO plugin_versions (
                plugin_id, version, content_sha256, install_dir,
                signature_verified, manifest_json, installed_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(plugin_id, version) DO UPDATE SET
                content_sha256 = excluded.content_sha256,
                install_dir = excluded.install_dir,
                signature_verified = excluded.signature_verified,
                manifest_json = excluded.manifest_json,
                installed_at_ms = excluded.installed_at_ms
            ",
            params![
                record.plugin_id.as_str(),
                record.version,
                record.content_sha256,
                record.install_dir,
                i64::from(record.signature_verified),
                manifest_json,
                record.installed_at_ms,
            ],
        )
        .map_err(storage_err(
            "plugin_version_upsert_failed",
            "failed to persist plugin version record",
        ))?;
        Ok(())
    }

    pub fn list_versions(
        conn: &Connection,
        plugin_id: &PluginId,
    ) -> VibexResult<Vec<PluginVersionRecord>> {
        let mut stmt = conn
            .prepare_cached(
                "
                SELECT
                    plugin_id, version, content_sha256, install_dir,
                    signature_verified, manifest_json, installed_at_ms
                FROM plugin_versions
                WHERE plugin_id = ?1
                ORDER BY installed_at_ms DESC, version DESC
                ",
            )
            .map_err(storage_err(
                "plugin_versions_prepare_failed",
                "failed to prepare plugin versions query",
            ))?;
        let rows = stmt
            .query_map(params![plugin_id.as_str()], row_to_version_record)
            .map_err(storage_err(
                "plugin_versions_list_failed",
                "failed to list plugin versions",
            ))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err(
            "plugin_versions_decode_failed",
            "failed to decode plugin version row",
        ))
    }

    /// Atomically persists a staged version record and flips the active pointer
    /// on `plugins` without discarding persisted user settings.
    pub fn atomic_switch_active_version(
        conn: &mut Connection,
        record: &PluginVersionRecord,
        pin_version: Option<&str>,
        now_ms: i64,
    ) -> VibexResult<InstalledPlugin> {
        let tx = conn.transaction().map_err(storage_err(
            "plugin_switch_tx_failed",
            "failed to start plugin version switch transaction",
        ))?;
        Self::upsert_version(&tx, record)?;
        let manifest_json = json_to_db(&record.manifest)?;
        let affected = tx
            .execute_cached(
                "
                UPDATE plugins
                SET display_name = ?2,
                    installed_version = ?3,
                    pinned_version = ?4,
                    active_content_sha256 = ?5,
                    manifest_json = ?6,
                    last_error_code = NULL,
                    last_error_message = NULL,
                    updated_at_ms = ?7
                WHERE plugin_id = ?1 AND deleted_at_ms IS NULL
                ",
                params![
                    record.plugin_id.as_str(),
                    record.manifest.name,
                    record.version,
                    pin_version,
                    record.content_sha256,
                    manifest_json,
                    now_ms,
                ],
            )
            .map_err(storage_err(
                "plugin_switch_update_failed",
                "failed to update active plugin version",
            ))?;
        if affected == 0 {
            return Err(VibexError::validation(
                "plugin_not_found",
                format!("plugin `{}` does not exist", record.plugin_id),
            ));
        }
        let updated = Self::get_plugin(&tx, &record.plugin_id)?.ok_or_else(|| {
            VibexError::storage(
                "plugin_switch_reload_failed",
                "switched plugin could not be reloaded",
            )
        })?;
        tx.commit().map_err(storage_err(
            "plugin_switch_commit_failed",
            "failed to commit plugin version switch",
        ))?;
        Ok(updated)
    }

    // -----------------------------------------------------------------------
    // Permissions, Non-Secret Settings & Secret References
    // -----------------------------------------------------------------------

    pub fn set_permissions(
        conn: &mut Connection,
        plugin_id: &PluginId,
        grants: &BTreeMap<String, bool>,
        granted_version: &str,
        now_ms: i64,
    ) -> VibexResult<()> {
        let tx = conn.transaction().map_err(storage_err(
            "plugin_permissions_tx_failed",
            "failed to start plugin permissions transaction",
        ))?;
        for (capability_key, granted) in grants {
            tx.execute_cached(
                "
                INSERT INTO plugin_permissions (
                    plugin_id, capability_key, granted, granted_version, granted_at_ms
                ) VALUES (?1, ?2, ?3, ?4, ?5)
                ON CONFLICT(plugin_id, capability_key) DO UPDATE SET
                    granted = excluded.granted,
                    granted_version = excluded.granted_version,
                    granted_at_ms = excluded.granted_at_ms
                ",
                params![
                    plugin_id.as_str(),
                    capability_key,
                    i64::from(*granted),
                    granted_version,
                    now_ms,
                ],
            )
            .map_err(storage_err(
                "plugin_permissions_upsert_failed",
                "failed to persist plugin permission grant",
            ))?;
        }
        tx.commit().map_err(storage_err(
            "plugin_permissions_commit_failed",
            "failed to commit plugin permissions",
        ))?;
        Ok(())
    }

    pub fn list_permissions(
        conn: &Connection,
        plugin_id: &PluginId,
    ) -> VibexResult<Vec<PluginPermissionGrant>> {
        let mut stmt = conn
            .prepare_cached(
                "
                SELECT plugin_id, capability_key, granted, granted_version, granted_at_ms
                FROM plugin_permissions
                WHERE plugin_id = ?1
                ORDER BY capability_key ASC
                ",
            )
            .map_err(storage_err(
                "plugin_permissions_prepare_failed",
                "failed to prepare plugin permissions query",
            ))?;
        let rows = stmt
            .query_map(params![plugin_id.as_str()], |row| {
                let plugin_id_raw: String = row.get(0)?;
                let plugin_id = PluginId::parse(plugin_id_raw)
                    .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
                Ok(PluginPermissionGrant {
                    plugin_id,
                    capability_key: row.get(1)?,
                    granted: row.get::<_, i64>(2)? != 0,
                    granted_version: row.get(3)?,
                    granted_at_ms: row.get(4)?,
                })
            })
            .map_err(storage_err(
                "plugin_permissions_list_failed",
                "failed to list plugin permissions",
            ))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err(
            "plugin_permissions_decode_failed",
            "failed to decode plugin permission row",
        ))
    }

    pub fn upsert_settings(
        conn: &mut Connection,
        plugin_id: &PluginId,
        values: &BTreeMap<String, Value>,
        now_ms: i64,
    ) -> VibexResult<()> {
        let tx = conn.transaction().map_err(storage_err(
            "plugin_settings_tx_failed",
            "failed to start plugin settings transaction",
        ))?;
        for (key, value) in values {
            let value_json = json_to_db(value)?;
            tx.execute_cached(
                "
                INSERT INTO plugin_settings (plugin_id, setting_key, value_json, updated_at_ms)
                VALUES (?1, ?2, ?3, ?4)
                ON CONFLICT(plugin_id, setting_key) DO UPDATE SET
                    value_json = excluded.value_json,
                    updated_at_ms = excluded.updated_at_ms
                ",
                params![plugin_id.as_str(), key, value_json, now_ms],
            )
            .map_err(storage_err(
                "plugin_settings_upsert_failed",
                "failed to persist plugin setting",
            ))?;
        }
        tx.commit().map_err(storage_err(
            "plugin_settings_commit_failed",
            "failed to commit plugin settings",
        ))?;
        Ok(())
    }

    pub fn list_settings(
        conn: &Connection,
        plugin_id: &PluginId,
    ) -> VibexResult<Vec<PluginSettingEntry>> {
        let mut stmt = conn
            .prepare_cached(
                "
                SELECT plugin_id, setting_key, value_json, updated_at_ms
                FROM plugin_settings
                WHERE plugin_id = ?1
                ORDER BY setting_key ASC
                ",
            )
            .map_err(storage_err(
                "plugin_settings_prepare_failed",
                "failed to prepare plugin settings query",
            ))?;
        let rows = stmt
            .query_map(params![plugin_id.as_str()], |row| {
                let plugin_id_raw: String = row.get(0)?;
                let plugin_id = PluginId::parse(plugin_id_raw)
                    .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
                let value: Value = json_from_db_sql(row.get::<_, String>(2)?)?;
                Ok(PluginSettingEntry {
                    plugin_id,
                    setting_key: row.get(1)?,
                    value,
                    updated_at_ms: row.get(3)?,
                })
            })
            .map_err(storage_err(
                "plugin_settings_list_failed",
                "failed to list plugin settings",
            ))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err(
            "plugin_settings_decode_failed",
            "failed to decode plugin setting row",
        ))
    }

    pub fn delete_settings(conn: &Connection, plugin_id: &PluginId) -> VibexResult<()> {
        conn.execute_cached(
            "DELETE FROM plugin_settings WHERE plugin_id = ?1",
            params![plugin_id.as_str()],
        )
        .map_err(storage_err(
            "plugin_settings_delete_failed",
            "failed to delete plugin settings",
        ))?;
        Ok(())
    }

    pub fn upsert_secret_ref(conn: &Connection, secret: &PluginSecretStatus) -> VibexResult<()> {
        conn.execute_cached(
            "
            INSERT INTO plugin_secret_refs (
                secret_ref_id, plugin_id, setting_key, backend,
                setup_state, lookup_key, redacted_hint, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(plugin_id, setting_key) DO UPDATE SET
                secret_ref_id = excluded.secret_ref_id,
                backend = excluded.backend,
                setup_state = excluded.setup_state,
                lookup_key = excluded.lookup_key,
                redacted_hint = excluded.redacted_hint,
                updated_at_ms = excluded.updated_at_ms
            ",
            params![
                secret.secret_ref_id,
                secret.plugin_id.as_str(),
                secret.setting_key,
                secret.backend,
                secret.setup_state,
                secret.lookup_key,
                secret.redacted_hint,
                secret.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "plugin_secret_ref_upsert_failed",
            "failed to persist plugin secret reference",
        ))?;
        Ok(())
    }

    pub fn list_secret_refs(
        conn: &Connection,
        plugin_id: &PluginId,
    ) -> VibexResult<Vec<PluginSecretStatus>> {
        let mut stmt = conn
            .prepare_cached(
                "
                SELECT
                    secret_ref_id, plugin_id, setting_key, backend,
                    setup_state, lookup_key, redacted_hint, updated_at_ms
                FROM plugin_secret_refs
                WHERE plugin_id = ?1
                ORDER BY setting_key ASC
                ",
            )
            .map_err(storage_err(
                "plugin_secret_refs_prepare_failed",
                "failed to prepare plugin secret refs query",
            ))?;
        let rows = stmt
            .query_map(params![plugin_id.as_str()], |row| {
                let plugin_id_raw: String = row.get(1)?;
                let plugin_id = PluginId::parse(plugin_id_raw)
                    .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
                Ok(PluginSecretStatus {
                    secret_ref_id: row.get(0)?,
                    plugin_id,
                    setting_key: row.get(2)?,
                    backend: row.get(3)?,
                    setup_state: row.get(4)?,
                    lookup_key: row.get(5)?,
                    redacted_hint: row.get(6)?,
                    updated_at_ms: row.get(7)?,
                })
            })
            .map_err(storage_err(
                "plugin_secret_refs_list_failed",
                "failed to list plugin secret refs",
            ))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err(
            "plugin_secret_refs_decode_failed",
            "failed to decode plugin secret ref row",
        ))
    }

    pub fn delete_secret_ref(
        conn: &Connection,
        plugin_id: &PluginId,
        setting_key: &str,
    ) -> VibexResult<()> {
        conn.execute_cached(
            "DELETE FROM plugin_secret_refs WHERE plugin_id = ?1 AND setting_key = ?2",
            params![plugin_id.as_str(), setting_key],
        )
        .map_err(storage_err(
            "plugin_secret_ref_delete_failed",
            "failed to delete plugin secret reference",
        ))?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Security Advisories
    // -----------------------------------------------------------------------

    pub fn replace_advisories(
        conn: &mut Connection,
        advisories: &[PluginAdvisory],
    ) -> VibexResult<()> {
        let tx = conn.transaction().map_err(storage_err(
            "plugin_advisories_tx_failed",
            "failed to start plugin advisories transaction",
        ))?;
        tx.execute_cached("DELETE FROM plugin_advisories", [])
            .map_err(storage_err(
                "plugin_advisories_clear_failed",
                "failed to clear stale plugin advisories",
            ))?;
        for advisory in advisories {
            let severity = enum_to_db(&advisory.severity)?;
            tx.execute_cached(
                "
                INSERT INTO plugin_advisories (
                    advisory_id, plugin_id, affected_version_range,
                    severity, reason, reference_url, fetched_at_ms
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                ",
                params![
                    advisory.advisory_id,
                    advisory.plugin_id.as_str(),
                    advisory.affected_version_range,
                    severity,
                    advisory.reason,
                    advisory.reference_url,
                    advisory.fetched_at_ms,
                ],
            )
            .map_err(storage_err(
                "plugin_advisories_insert_failed",
                "failed to insert plugin security advisory",
            ))?;
        }
        tx.commit().map_err(storage_err(
            "plugin_advisories_commit_failed",
            "failed to commit plugin advisories",
        ))?;
        Ok(())
    }

    pub fn list_advisories(conn: &Connection) -> VibexResult<Vec<PluginAdvisory>> {
        let mut stmt = conn
            .prepare_cached(
                "
                SELECT
                    advisory_id, plugin_id, affected_version_range,
                    severity, reason, reference_url, fetched_at_ms
                FROM plugin_advisories
                ORDER BY fetched_at_ms DESC, advisory_id ASC
                ",
            )
            .map_err(storage_err(
                "plugin_advisories_prepare_failed",
                "failed to prepare plugin advisories query",
            ))?;
        let rows = stmt.query_map([], row_to_advisory).map_err(storage_err(
            "plugin_advisories_list_failed",
            "failed to list plugin advisories",
        ))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err(
            "plugin_advisories_decode_failed",
            "failed to decode plugin advisory row",
        ))
    }

    pub fn list_advisories_for_plugin(
        conn: &Connection,
        plugin_id: &PluginId,
    ) -> VibexResult<Vec<PluginAdvisory>> {
        let mut stmt = conn
            .prepare_cached(
                "
                SELECT
                    advisory_id, plugin_id, affected_version_range,
                    severity, reason, reference_url, fetched_at_ms
                FROM plugin_advisories
                WHERE plugin_id = ?1
                ORDER BY fetched_at_ms DESC, advisory_id ASC
                ",
            )
            .map_err(storage_err(
                "plugin_advisories_prepare_failed",
                "failed to prepare plugin advisories query",
            ))?;
        let rows = stmt
            .query_map(params![plugin_id.as_str()], row_to_advisory)
            .map_err(storage_err(
                "plugin_advisories_list_failed",
                "failed to list plugin advisories for plugin",
            ))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err(
            "plugin_advisories_decode_failed",
            "failed to decode plugin advisory row",
        ))
    }

    // -----------------------------------------------------------------------
    // Atomic Idempotency Action Ledger
    // -----------------------------------------------------------------------

    pub fn claim_action(
        conn: &mut Connection,
        idempotency_key: &str,
        plugin_id: &PluginId,
        action_kind: PluginActionKind,
        now_ms: i64,
    ) -> VibexResult<PluginActionClaim> {
        let tx = conn.transaction().map_err(storage_err(
            "plugin_ledger_tx_failed",
            "failed to start plugin action ledger transaction",
        ))?;
        let existing = tx
            .query_row_cached(
                "
                SELECT
                    idempotency_key, plugin_id, action_kind, status,
                    error_code, created_at_ms, updated_at_ms
                FROM plugin_action_ledger
                WHERE idempotency_key = ?1
                ",
                params![idempotency_key],
                row_to_action_ledger_entry,
            )
            .optional()
            .map_err(storage_err(
                "plugin_ledger_lookup_failed",
                "failed to read plugin action ledger",
            ))?;
        if let Some(entry) = existing {
            return Ok(match entry.status {
                PluginActionStatus::Claimed => PluginActionClaim::AlreadyInFlight(entry),
                PluginActionStatus::Succeeded | PluginActionStatus::Failed => {
                    PluginActionClaim::AlreadySettled(entry)
                }
            });
        }
        let kind_str = enum_to_db(&action_kind)?;
        let claimed_str = enum_to_db(&PluginActionStatus::Claimed)?;
        tx.execute_cached(
            "
            INSERT INTO plugin_action_ledger (
                idempotency_key, plugin_id, action_kind, status,
                error_code, created_at_ms, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?5)
            ",
            params![
                idempotency_key,
                plugin_id.as_str(),
                kind_str,
                claimed_str,
                now_ms
            ],
        )
        .map_err(storage_err(
            "plugin_ledger_claim_failed",
            "failed to claim plugin action ledger entry",
        ))?;
        tx.commit().map_err(storage_err(
            "plugin_ledger_commit_failed",
            "failed to commit plugin action claim",
        ))?;
        Ok(PluginActionClaim::Claimed)
    }

    pub fn settle_action(
        conn: &Connection,
        idempotency_key: &str,
        status: PluginActionStatus,
        error_code: Option<&str>,
        now_ms: i64,
    ) -> VibexResult<()> {
        let status_str = enum_to_db(&status)?;
        conn.execute_cached(
            "
            UPDATE plugin_action_ledger
            SET status = ?2, error_code = ?3, updated_at_ms = ?4
            WHERE idempotency_key = ?1
            ",
            params![idempotency_key, status_str, error_code, now_ms],
        )
        .map_err(storage_err(
            "plugin_ledger_settle_failed",
            "failed to settle plugin action ledger entry",
        ))?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Publish Drafts
    // -----------------------------------------------------------------------

    pub fn upsert_published_draft(
        conn: &Connection,
        draft: &PluginPublishedDraft,
    ) -> VibexResult<()> {
        let visibility = enum_to_db(&draft.visibility)?;
        let last_check_json = json_to_db(&draft.last_check)?;
        conn.execute_cached(
            "
            INSERT INTO plugin_published_drafts (
                draft_id, slug, source_dir, version, visibility,
                release_notes, last_check_json, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(draft_id) DO UPDATE SET
                slug = excluded.slug,
                source_dir = excluded.source_dir,
                version = excluded.version,
                visibility = excluded.visibility,
                release_notes = excluded.release_notes,
                last_check_json = excluded.last_check_json,
                updated_at_ms = excluded.updated_at_ms
            ",
            params![
                draft.draft_id,
                draft.slug,
                draft.source_dir,
                draft.version,
                visibility,
                draft.release_notes,
                last_check_json,
                draft.updated_at_ms,
            ],
        )
        .map_err(storage_err(
            "plugin_draft_upsert_failed",
            "failed to persist plugin publish draft",
        ))?;
        Ok(())
    }

    pub fn list_published_drafts(conn: &Connection) -> VibexResult<Vec<PluginPublishedDraft>> {
        let mut stmt = conn
            .prepare_cached(
                "
                SELECT
                    draft_id, slug, source_dir, version, visibility,
                    release_notes, last_check_json, updated_at_ms
                FROM plugin_published_drafts
                ORDER BY updated_at_ms DESC, draft_id ASC
                ",
            )
            .map_err(storage_err(
                "plugin_drafts_prepare_failed",
                "failed to prepare plugin drafts query",
            ))?;
        let rows = stmt
            .query_map([], |row| {
                let visibility: PluginVisibility = enum_from_db_sql(row.get::<_, String>(4)?)?;
                let last_check: Value = json_from_db_sql(row.get::<_, String>(6)?)?;
                Ok(PluginPublishedDraft {
                    draft_id: row.get(0)?,
                    slug: row.get(1)?,
                    source_dir: row.get(2)?,
                    version: row.get(3)?,
                    visibility,
                    release_notes: row.get(5)?,
                    last_check,
                    updated_at_ms: row.get(7)?,
                })
            })
            .map_err(storage_err(
                "plugin_drafts_list_failed",
                "failed to list plugin publish drafts",
            ))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err(
            "plugin_drafts_decode_failed",
            "failed to decode plugin publish draft row",
        ))
    }

    pub fn delete_published_draft(conn: &Connection, draft_id: &str) -> VibexResult<bool> {
        let affected = conn
            .execute_cached(
                "DELETE FROM plugin_published_drafts WHERE draft_id = ?1",
                params![draft_id],
            )
            .map_err(storage_err(
                "plugin_draft_delete_failed",
                "failed to delete plugin publish draft",
            ))?;
        Ok(affected > 0)
    }
}

fn row_to_installed_plugin(row: &Row<'_>) -> rusqlite::Result<InstalledPlugin> {
    let plugin_id = PluginId::parse(row.get::<_, String>(0)?)
        .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
    let source_kind: PluginSourceKind = enum_from_db_sql(row.get::<_, String>(3)?)?;
    let trust_tier: PluginTrustTier = enum_from_db_sql(row.get::<_, String>(4)?)?;
    let category: PluginCategory = enum_from_db_sql(row.get::<_, String>(5)?)?;
    let lifecycle_state: PluginLifecycleState = enum_from_db_sql(row.get::<_, String>(6)?)?;
    let auto_update_policy: PluginAutoUpdatePolicy = enum_from_db_sql(row.get::<_, String>(9)?)?;
    let created_by_session_id = row
        .get::<_, Option<String>>(13)?
        .map(VibexSessionId::parse)
        .transpose()
        .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
    let manifest: PluginManifest = json_from_db_sql(row.get::<_, String>(15)?)?;

    Ok(InstalledPlugin {
        plugin_id,
        slug: row.get(1)?,
        display_name: row.get(2)?,
        source_kind,
        trust_tier,
        category,
        lifecycle_state,
        installed_version: row.get(7)?,
        pinned_version: row.get(8)?,
        auto_update_policy,
        expose_tools_to_agents: row.get::<_, i64>(10)? != 0,
        idle_keep_forever: row.get::<_, i64>(11)? != 0,
        source_uri: row.get(12)?,
        created_by_session_id,
        active_content_sha256: row.get(14)?,
        manifest,
        last_used_at_ms: row.get(16)?,
        last_error_code: row.get(17)?,
        last_error_message: row.get(18)?,
        installed_at_ms: row.get(19)?,
        updated_at_ms: row.get(20)?,
    })
}

fn row_to_version_record(row: &Row<'_>) -> rusqlite::Result<PluginVersionRecord> {
    let plugin_id = PluginId::parse(row.get::<_, String>(0)?)
        .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
    let manifest: PluginManifest = json_from_db_sql(row.get::<_, String>(5)?)?;
    Ok(PluginVersionRecord {
        plugin_id,
        version: row.get(1)?,
        content_sha256: row.get(2)?,
        install_dir: row.get(3)?,
        signature_verified: row.get::<_, i64>(4)? != 0,
        manifest,
        installed_at_ms: row.get(6)?,
    })
}

fn row_to_advisory(row: &Row<'_>) -> rusqlite::Result<PluginAdvisory> {
    let plugin_id = PluginId::parse(row.get::<_, String>(1)?)
        .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
    let severity: PluginAdvisorySeverity = enum_from_db_sql(row.get::<_, String>(3)?)?;
    Ok(PluginAdvisory {
        advisory_id: row.get(0)?,
        plugin_id,
        affected_version_range: row.get(2)?,
        severity,
        reason: row.get(4)?,
        reference_url: row.get(5)?,
        fetched_at_ms: row.get(6)?,
    })
}

fn row_to_action_ledger_entry(row: &Row<'_>) -> rusqlite::Result<PluginActionLedgerEntry> {
    let plugin_id = PluginId::parse(row.get::<_, String>(1)?)
        .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?;
    let action_kind: PluginActionKind = enum_from_db_sql(row.get::<_, String>(2)?)?;
    let status: PluginActionStatus = enum_from_db_sql(row.get::<_, String>(3)?)?;
    Ok(PluginActionLedgerEntry {
        idempotency_key: row.get(0)?,
        plugin_id,
        action_kind,
        status,
        error_code: row.get(4)?,
        created_at_ms: row.get(5)?,
        updated_at_ms: row.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vibex_core::{
        PLUGIN_MANIFEST_SCHEMA_VERSION, PluginCapabilities, PluginContributes, PluginManifest,
    };

    use crate::{CURRENT_SCHEMA_VERSION, apply_migrations, current_schema_version};

    fn sample_manifest(version: &str) -> PluginManifest {
        PluginManifest {
            schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            api_version: Some("1".to_owned()),
            id: PluginId::parse("acme.ink-mountain").unwrap(),
            slug: "ink-mountain".to_owned(),
            name: format!("Ink Mountain {version}"),
            name_locales: BTreeMap::new(),
            version: version.to_owned(),
            min_vibex_version: "0.2.0".to_owned(),
            nsh_runtime_version: Some("0.11.0".to_owned()),
            publisher: "acme".to_owned(),
            license: "MIT".to_owned(),
            description: "Theme plugin for testing".to_owned(),
            description_locales: BTreeMap::new(),
            readme_locales: BTreeMap::new(),
            screenshots: Vec::new(),
            category: PluginCategory::Theme,
            tags: vec!["theme".to_owned()],
            icon: None,
            icon_light: None,
            icon_dark: None,
            homepage: None,
            repository: Some("https://github.com/acme/vibex-plugin-ink-mountain".to_owned()),
            contributes: PluginContributes::default(),
            capabilities: PluginCapabilities::default(),
        }
    }

    fn sample_installed(version: &str) -> InstalledPlugin {
        let manifest = sample_manifest(version);
        InstalledPlugin {
            plugin_id: manifest.id.clone(),
            slug: manifest.slug.clone(),
            display_name: manifest.name.clone(),
            source_kind: PluginSourceKind::Marketplace,
            trust_tier: PluginTrustTier::Verified,
            category: PluginCategory::Theme,
            lifecycle_state: PluginLifecycleState::Enabled,
            installed_version: version.to_owned(),
            pinned_version: None,
            auto_update_policy: PluginAutoUpdatePolicy::Default,
            expose_tools_to_agents: true,
            idle_keep_forever: false,
            source_uri: manifest.repository.clone(),
            created_by_session_id: None,
            active_content_sha256: "aaaa1111".to_owned(),
            manifest,
            last_used_at_ms: Some(1_000),
            last_error_code: None,
            last_error_message: None,
            installed_at_ms: 1_000,
            updated_at_ms: 1_000,
        }
    }

    #[test]
    fn migration_v112_applies_idempotently_and_persists_full_plugin_lifecycle() {
        let mut conn = Connection::open_in_memory().expect("open in-memory db");
        apply_migrations(&mut conn).expect("first migration pass");
        assert_eq!(
            current_schema_version(&conn).expect("schema version"),
            CURRENT_SCHEMA_VERSION
        );
        let second = apply_migrations(&mut conn).expect("idempotent second migration pass");
        assert!(second.is_empty());

        let plugin = sample_installed("1.0.0");
        PluginRepository::upsert_plugin(&conn, &plugin).expect("upsert plugin");
        assert_eq!(PluginRepository::list_plugins(&conn).unwrap().len(), 1);

        let v1 = PluginVersionRecord {
            plugin_id: plugin.plugin_id.clone(),
            version: "1.0.0".to_owned(),
            content_sha256: "aaaa1111".to_owned(),
            install_dir: "plugins/store/acme.ink-mountain/1.0.0".to_owned(),
            signature_verified: true,
            manifest: sample_manifest("1.0.0"),
            installed_at_ms: 1_000,
        };
        PluginRepository::upsert_version(&conn, &v1).expect("record v1");

        // Persist settings, secret ref, and permissions before upgrading.
        let mut settings = BTreeMap::new();
        settings.insert("opacity".to_owned(), json!(0.2));
        PluginRepository::upsert_settings(&mut conn, &plugin.plugin_id, &settings, 1_100)
            .expect("upsert settings");

        let secret = PluginSecretStatus {
            secret_ref_id: "psec_1".to_owned(),
            plugin_id: plugin.plugin_id.clone(),
            setting_key: "token".to_owned(),
            backend: "os_keychain".to_owned(),
            setup_state: "configured".to_owned(),
            lookup_key: "vibex.plugin.acme.ink-mountain.token".to_owned(),
            redacted_hint: "••••9f2a".to_owned(),
            updated_at_ms: 1_150,
        };
        PluginRepository::upsert_secret_ref(&conn, &secret).expect("upsert secret ref");

        let mut perms = BTreeMap::new();
        perms.insert("theme.provide".to_owned(), true);
        PluginRepository::set_permissions(&mut conn, &plugin.plugin_id, &perms, "1.0.0", 1_200)
            .expect("set permissions");

        // Atomic version switch to v1.1.0 preserves settings and secret refs.
        let v2 = PluginVersionRecord {
            plugin_id: plugin.plugin_id.clone(),
            version: "1.1.0".to_owned(),
            content_sha256: "bbbb2222".to_owned(),
            install_dir: "plugins/store/acme.ink-mountain/1.1.0".to_owned(),
            signature_verified: true,
            manifest: sample_manifest("1.1.0"),
            installed_at_ms: 2_000,
        };
        let switched =
            PluginRepository::atomic_switch_active_version(&mut conn, &v2, Some("1.1.0"), 2_000)
                .expect("atomic switch");
        assert_eq!(switched.installed_version, "1.1.0");
        assert_eq!(switched.pinned_version.as_deref(), Some("1.1.0"));
        assert_eq!(
            PluginRepository::list_versions(&conn, &plugin.plugin_id)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            PluginRepository::list_settings(&conn, &plugin.plugin_id)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            PluginRepository::list_secret_refs(&conn, &plugin.plugin_id)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            PluginRepository::list_permissions(&conn, &plugin.plugin_id)
                .unwrap()
                .len(),
            1
        );

        // Toggle state, auto-update, tools exposure, and permanent keep.
        assert!(
            PluginRepository::set_auto_update_policy(
                &conn,
                &plugin.plugin_id,
                PluginAutoUpdatePolicy::Manual,
                2_100
            )
            .unwrap()
        );
        assert!(
            PluginRepository::set_expose_tools_to_agents(&conn, &plugin.plugin_id, false, 2_100)
                .unwrap()
        );
        assert_eq!(
            PluginRepository::mark_idle_keep_forever(
                &conn,
                std::slice::from_ref(&plugin.plugin_id),
                2_100
            )
            .unwrap(),
            1
        );
        let reloaded = PluginRepository::get_plugin(&conn, &plugin.plugin_id)
            .unwrap()
            .unwrap();
        assert_eq!(reloaded.auto_update_policy, PluginAutoUpdatePolicy::Manual);
        assert!(!reloaded.expose_tools_to_agents);
        assert!(reloaded.idle_keep_forever);

        // Advisories replace cleanly.
        let advisory = PluginAdvisory {
            advisory_id: "VIBEX-ADV-2026-0001".to_owned(),
            plugin_id: plugin.plugin_id.clone(),
            affected_version_range: "<1.1.0".to_owned(),
            severity: PluginAdvisorySeverity::Critical,
            reason: "Blocked test advisory".to_owned(),
            reference_url: Some("https://github.com/vibex-ai/vibex-plugins".to_owned()),
            fetched_at_ms: 2_200,
        };
        PluginRepository::replace_advisories(&mut conn, &[advisory]).expect("replace advisories");
        assert_eq!(
            PluginRepository::list_advisories_for_plugin(&conn, &plugin.plugin_id)
                .unwrap()
                .len(),
            1
        );

        // Action ledger enforces atomic idempotency.
        assert_eq!(
            PluginRepository::claim_action(
                &mut conn,
                "idem-install-1",
                &plugin.plugin_id,
                PluginActionKind::Update,
                2_300
            )
            .unwrap(),
            PluginActionClaim::Claimed
        );
        assert!(matches!(
            PluginRepository::claim_action(
                &mut conn,
                "idem-install-1",
                &plugin.plugin_id,
                PluginActionKind::Update,
                2_301
            )
            .unwrap(),
            PluginActionClaim::AlreadyInFlight(_)
        ));
        PluginRepository::settle_action(
            &conn,
            "idem-install-1",
            PluginActionStatus::Succeeded,
            None,
            2_400,
        )
        .unwrap();
        assert!(matches!(
            PluginRepository::claim_action(
                &mut conn,
                "idem-install-1",
                &plugin.plugin_id,
                PluginActionKind::Update,
                2_500
            )
            .unwrap(),
            PluginActionClaim::AlreadySettled(_)
        ));

        // Publish drafts CRUD.
        let draft = PluginPublishedDraft {
            draft_id: "draft_1".to_owned(),
            slug: "ink-mountain".to_owned(),
            source_dir: "plugins/ink-mountain".to_owned(),
            version: "1.2.0".to_owned(),
            visibility: PluginVisibility::Public,
            release_notes: "Initial public release".to_owned(),
            last_check: json!({ "valid": true }),
            updated_at_ms: 2_600,
        };
        PluginRepository::upsert_published_draft(&conn, &draft).unwrap();
        assert_eq!(
            PluginRepository::list_published_drafts(&conn)
                .unwrap()
                .len(),
            1
        );
        assert!(PluginRepository::delete_published_draft(&conn, "draft_1").unwrap());
        assert!(
            PluginRepository::list_published_drafts(&conn)
                .unwrap()
                .is_empty()
        );

        // Soft delete hides the plugin from active listings.
        assert!(PluginRepository::soft_delete_plugin(&conn, &plugin.plugin_id, 3_000).unwrap());
        assert!(
            PluginRepository::get_plugin(&conn, &plugin.plugin_id)
                .unwrap()
                .is_none()
        );
        assert!(PluginRepository::list_plugins(&conn).unwrap().is_empty());
    }

    #[test]
    fn migration_112_archives_incompatible_legacy_plugin_tables() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                applied_at_ms INTEGER NOT NULL
            );
            CREATE TABLE plugins (
                plugin_id TEXT PRIMARY KEY,
                display_name TEXT NOT NULL,
                version TEXT NOT NULL,
                kind TEXT NOT NULL,
                source TEXT NOT NULL,
                status TEXT NOT NULL,
                installed_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                deleted_at_ms INTEGER NULL
            );
            CREATE INDEX idx_plugins_deleted ON plugins(deleted_at_ms, updated_at_ms);
            INSERT INTO plugins (plugin_id, display_name, version, kind, source, status, installed_at_ms, updated_at_ms)
            VALUES ('vibex.system.git', 'Git', '0.1.2', 'native', 'bundled', 'enabled', 1, 1);

            CREATE TABLE plugin_versions (
                plugin_id TEXT NOT NULL,
                version TEXT NOT NULL,
                path TEXT NOT NULL,
                sha256 TEXT NOT NULL,
                signature_status TEXT NOT NULL,
                active INTEGER NOT NULL DEFAULT 0,
                installed_at_ms INTEGER NOT NULL,
                PRIMARY KEY (plugin_id, version)
            );
            CREATE INDEX idx_plugin_versions_active ON plugin_versions(plugin_id, active);
            INSERT INTO plugin_versions (plugin_id, version, path, sha256, signature_status, active, installed_at_ms)
            VALUES ('dev.vibex.todo', '1.1.1', 'legacy/todo/1.1.1', 'abc', 'verified', 1, 1);
            "#,
        )
        .unwrap();

        let mut migrations = AppliedMigrations::load(&conn).unwrap();
        apply_plugin_system(&mut conn, &mut migrations).unwrap();
        assert_eq!(
            migrations.into_applied(),
            vec!["112_plugin_system_foundation"]
        );

        // Legacy tables were archived with their rows intact.
        let archived_plugins: i64 = conn
            .query_row("SELECT COUNT(*) FROM legacy_plugins_pre_v112", [], |r| {
                r.get(0)
            })
            .unwrap();
        let archived_versions: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM legacy_plugin_versions_pre_v112",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(archived_plugins, 1);
        assert_eq!(archived_versions, 1);

        // New v112 tables are ready for immediate use.
        let plugin = sample_installed("1.0.0");
        PluginRepository::upsert_plugin(&conn, &plugin).unwrap();
        assert_eq!(PluginRepository::list_plugins(&conn).unwrap().len(), 1);
    }
}
