use crate::CachedConnectionExt as _;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use vibex_core::{
    AgentAccountKind, AgentAuthContext, AgentAuthContextId, AgentAuthContextStatus,
    AgentAuthModelCatalogSnapshot, AgentAuthModelDescriptor, AgentAuthVerificationSource,
    AgentAuthenticationOperation, AgentAuthenticationOperationId,
    AgentAuthenticationOperationState, AgentId, SessionConfigValue, SessionRuntimeFeature,
    VibexError, VibexResult, VibexSessionId, unix_timestamp_ms,
};

use crate::{enum_from_db, enum_to_db, json_from_db, json_to_db, parse_id, storage_err};

/// Structured non-secret account metadata populated by local credential
/// discovery without touching or persisting raw credentials.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentAuthContextMetadataUpdate {
    pub account_hint: Option<String>,
    pub account_kind: Option<AgentAccountKind>,
    pub plan_label: Option<String>,
    pub plan_tier: Option<String>,
    pub account_email: Option<String>,
    pub sign_in_expires_at_ms: Option<i64>,
    /// When `true`, explicitly replaces any previously persisted
    /// `sign_in_expires_at_ms` with `self.sign_in_expires_at_ms` (clearing it
    /// to `NULL` when `None`, e.g., for refreshable OAuth logins or upgrades
    /// from v0.2.0 rows that persisted a short-lived token `exp`).
    pub clear_sign_in_expires_at: bool,
    pub authenticated_via_method: Option<String>,
}

pub struct AgentAuthContextRepository;

impl AgentAuthContextRepository {
    /// Returns the one durable default account context for an Agent, creating
    /// it when first needed. The UNIQUE(agent_id) constraint is the final
    /// concurrency fence against multiple account rows.
    pub fn ensure_default(conn: &Connection, agent_id: &AgentId) -> VibexResult<AgentAuthContext> {
        let now = unix_timestamp_ms();
        let context_id = AgentAuthContextId::new();
        conn.execute_cached(
            "INSERT INTO agent_auth_contexts (
                auth_context_id, agent_id, status, revision, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, 'unverified', 1, ?3, ?3)
             ON CONFLICT(agent_id) DO NOTHING",
            params![context_id.as_str(), agent_id.as_str(), now],
        )
        .map_err(storage_err(
            "agent_auth_context_create_failed",
            "failed to create the Agent default authentication context",
        ))?;
        Self::get_by_agent(conn, agent_id)?.ok_or_else(|| {
            VibexError::storage(
                "agent_auth_context_create_failed",
                "Agent default authentication context was not persisted",
            )
        })
    }

    pub fn get_by_agent(
        conn: &Connection,
        agent_id: &AgentId,
    ) -> VibexResult<Option<AgentAuthContext>> {
        Self::query_one(conn, "agent_id = ?1", agent_id.as_str())
    }

    pub fn get_by_id(
        conn: &Connection,
        auth_context_id: &AgentAuthContextId,
    ) -> VibexResult<Option<AgentAuthContext>> {
        Self::query_one(conn, "auth_context_id = ?1", auth_context_id.as_str())
    }

    pub fn list(conn: &Connection) -> VibexResult<Vec<AgentAuthContext>> {
        let mut statement = conn
            .prepare_cached(&format!(
                "SELECT {} FROM agent_auth_contexts ORDER BY agent_id ASC",
                Self::COLUMNS
            ))
            .map_err(storage_err(
                "agent_auth_context_list_failed",
                "failed to list Agent authentication contexts",
            ))?;
        let rows = statement
            .query_map([], Self::read_row)
            .map_err(storage_err(
                "agent_auth_context_list_failed",
                "failed to list Agent authentication contexts",
            ))?;
        rows.map(|row| {
            row.map_err(storage_err(
                "agent_auth_context_list_failed",
                "failed to read an Agent authentication context",
            ))
            .and_then(Self::decode_row)
        })
        .collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compare_and_set(
        conn: &Connection,
        auth_context_id: &AgentAuthContextId,
        expected_revision: i64,
        status: AgentAuthContextStatus,
        account_hint: Option<&str>,
        authenticated_via_method: Option<&str>,
        last_verified_at_ms: Option<i64>,
        increment_revision: bool,
    ) -> VibexResult<AgentAuthContext> {
        if expected_revision <= 0 {
            return Err(VibexError::validation(
                "agent_auth_context_revision_invalid",
                "Agent authentication context revision must be positive",
            ));
        }
        let next_revision = expected_revision + i64::from(increment_revision);
        let clear_metadata =
            status == AgentAuthContextStatus::AuthenticationRequired && account_hint.is_none();
        let verification_source_update = if status == AgentAuthContextStatus::Authenticated {
            Some(enum_to_db(&AgentAuthVerificationSource::AcpVerify)?)
        } else {
            None
        };
        let changed = if clear_metadata {
            conn.execute_cached(
                "UPDATE agent_auth_contexts
                 SET status = ?3,
                     account_hint_redacted = ?4,
                     authenticated_via_method = ?5,
                     revision = ?6,
                     last_verified_at_ms = ?7,
                     updated_at_ms = ?8,
                     account_kind = NULL,
                     plan_label = NULL,
                     plan_tier = NULL,
                     account_email = NULL,
                     sign_in_expires_at_ms = NULL,
                     verification_source = NULL
                 WHERE auth_context_id = ?1 AND revision = ?2",
                params![
                    auth_context_id.as_str(),
                    expected_revision,
                    enum_to_db(&status)?,
                    account_hint,
                    authenticated_via_method,
                    next_revision,
                    last_verified_at_ms,
                    unix_timestamp_ms(),
                ],
            )
        } else {
            conn.execute_cached(
                "UPDATE agent_auth_contexts
                 SET status = ?3,
                     account_hint_redacted = ?4,
                     authenticated_via_method = ?5,
                     revision = ?6,
                     last_verified_at_ms = ?7,
                     updated_at_ms = ?8,
                     verification_source = COALESCE(?9, verification_source)
                 WHERE auth_context_id = ?1 AND revision = ?2",
                params![
                    auth_context_id.as_str(),
                    expected_revision,
                    enum_to_db(&status)?,
                    account_hint,
                    authenticated_via_method,
                    next_revision,
                    last_verified_at_ms,
                    unix_timestamp_ms(),
                    verification_source_update,
                ],
            )
        }
        .map_err(storage_err(
            "agent_auth_context_update_failed",
            "failed to update the Agent authentication context",
        ))?;
        if changed == 0 {
            return Err(VibexError::conflict(
                "agent_auth_context_revision_conflict",
                "Agent authentication context changed concurrently",
            ));
        }
        if increment_revision {
            AgentAuthModelCatalogRepository::delete_context(conn, auth_context_id)?;
        }
        Self::get_by_id(conn, auth_context_id)?.ok_or_else(|| {
            VibexError::storage(
                "agent_auth_context_update_failed",
                "updated Agent authentication context could not be read",
            )
        })
    }

    /// Applies Tier 0 local credential discovery metadata to an existing
    /// `AgentAuthContext`.
    ///
    /// When `promote_to_authenticated` is `true` and the current status is
    /// `Unverified` or transiently `Unavailable`, transitions the context to
    /// `Authenticated` with `LocalConfigFastPath` without bumping `revision`.
    /// When already `Authenticated`, enriches structured display fields
    /// without changing status or revision. Never overrides an explicit
    /// `AuthenticationRequired` state (such as after user logout or an
    /// explicit auth failure) or an in-progress `Verifying` state.
    pub fn apply_local_discovery(
        conn: &Connection,
        auth_context_id: &AgentAuthContextId,
        expected_revision: i64,
        promote_to_authenticated: bool,
        metadata: &AgentAuthContextMetadataUpdate,
    ) -> VibexResult<Option<AgentAuthContext>> {
        if expected_revision <= 0 {
            return Err(VibexError::validation(
                "agent_auth_context_revision_invalid",
                "Agent authentication context revision must be positive",
            ));
        }
        let Some(current) = Self::get_by_id(conn, auth_context_id)? else {
            return Ok(None);
        };
        if current.revision != expected_revision {
            return Ok(None);
        }
        if current.status == AgentAuthContextStatus::AuthenticationRequired
            || current.status == AgentAuthContextStatus::Verifying
        {
            return Ok(Some(current));
        }
        let now = unix_timestamp_ms();
        let should_promote = promote_to_authenticated
            && matches!(
                current.status,
                AgentAuthContextStatus::Unverified | AgentAuthContextStatus::Unavailable
            );
        let next_status = if should_promote {
            AgentAuthContextStatus::Authenticated
        } else {
            current.status
        };
        let next_verification_source = if should_promote {
            Some(AgentAuthVerificationSource::LocalConfigFastPath)
        } else {
            current.verification_source
        };
        let next_verified_at_ms = if should_promote {
            Some(now)
        } else {
            current.last_verified_at_ms
        };
        let next_hint = metadata
            .account_hint
            .as_deref()
            .or(current.account_hint.as_deref());
        let next_method = current
            .authenticated_via_method
            .as_deref()
            .or(metadata.authenticated_via_method.as_deref());
        let next_kind = metadata.account_kind.or(current.account_kind);
        let next_plan_label = metadata
            .plan_label
            .as_deref()
            .or(current.plan_label.as_deref());
        let next_plan_tier = metadata
            .plan_tier
            .as_deref()
            .or(current.plan_tier.as_deref());
        let next_email = metadata
            .account_email
            .as_deref()
            .or(current.account_email.as_deref());
        let next_expires = if metadata.clear_sign_in_expires_at {
            metadata.sign_in_expires_at_ms
        } else {
            metadata
                .sign_in_expires_at_ms
                .or(current.sign_in_expires_at_ms)
        };

        let account_kind_db = next_kind.map(|kind| enum_to_db(&kind)).transpose()?;
        let verification_source_db = next_verification_source
            .map(|source| enum_to_db(&source))
            .transpose()?;

        let changed = conn
            .execute_cached(
                "UPDATE agent_auth_contexts
                 SET status = ?3,
                     account_hint_redacted = ?4,
                     authenticated_via_method = ?5,
                     last_verified_at_ms = ?6,
                     updated_at_ms = ?7,
                     account_kind = ?8,
                     plan_label = ?9,
                     plan_tier = ?10,
                     account_email = ?11,
                     sign_in_expires_at_ms = ?12,
                     verification_source = ?13
                 WHERE auth_context_id = ?1 AND revision = ?2",
                params![
                    auth_context_id.as_str(),
                    expected_revision,
                    enum_to_db(&next_status)?,
                    next_hint,
                    next_method,
                    next_verified_at_ms,
                    now,
                    account_kind_db,
                    next_plan_label,
                    next_plan_tier,
                    next_email,
                    next_expires,
                    verification_source_db,
                ],
            )
            .map_err(storage_err(
                "agent_auth_context_update_failed",
                "failed to persist local credential discovery metadata",
            ))?;
        if changed == 0 {
            return Ok(None);
        }
        Self::get_by_id(conn, auth_context_id)
    }

    /// Promotes an `Unverified` context to `Authenticated` after an optimistic
    /// ACP session launch succeeds, keeping `revision` stable so the active
    /// session fence remains valid.
    pub fn promote_optimistic_session(
        conn: &Connection,
        auth_context_id: &AgentAuthContextId,
        expected_revision: i64,
    ) -> VibexResult<Option<AgentAuthContext>> {
        if expected_revision <= 0 {
            return Ok(None);
        }
        let now = unix_timestamp_ms();
        let changed = conn
            .execute_cached(
                "UPDATE agent_auth_contexts
                 SET status = 'authenticated',
                     last_verified_at_ms = COALESCE(last_verified_at_ms, ?3),
                     updated_at_ms = ?3,
                     verification_source = COALESCE(verification_source, ?4)
                 WHERE auth_context_id = ?1
                   AND revision = ?2
                   AND status = 'unverified'",
                params![
                    auth_context_id.as_str(),
                    expected_revision,
                    now,
                    enum_to_db(&AgentAuthVerificationSource::OptimisticSession)?,
                ],
            )
            .map_err(storage_err(
                "agent_auth_context_update_failed",
                "failed to promote optimistically verified Agent authentication context",
            ))?;
        if changed == 0 {
            return Ok(None);
        }
        Self::get_by_id(conn, auth_context_id)
    }

    pub fn delete_agent(conn: &Connection, agent_id: &AgentId) -> VibexResult<()> {
        conn.execute_cached(
            "DELETE FROM agent_auth_contexts WHERE agent_id = ?1",
            params![agent_id.as_str()],
        )
        .map_err(storage_err(
            "agent_auth_context_delete_failed",
            "failed to delete the Agent authentication context",
        ))?;
        Ok(())
    }

    /// Returns every visible logical session whose desired/effective selection
    /// or historical binding references this account context. Hidden Bot
    /// `standby_topic` pre-warm rows are excluded so background standby
    /// allocation/eviction never skews account impact counts or logout guards.
    /// The query exposes only Vibex session ids; native ids and credential
    /// state stay private.
    pub fn referencing_session_ids(
        conn: &Connection,
        auth_context_id: &AgentAuthContextId,
    ) -> VibexResult<Vec<VibexSessionId>> {
        let mut statement = conn
            .prepare_cached(
                "SELECT refs.session_id
                 FROM (
                     SELECT session_id FROM session_runtime_bindings
                     WHERE auth_source_kind = 'agent_account' AND auth_source_id = ?1
                     UNION
                     SELECT session_id FROM agent_sessions
                     WHERE (
                        json_extract(desired_runtime_selection_json, '$.authSource.kind') = 'agent_account'
                        AND json_extract(desired_runtime_selection_json, '$.authSource.authContextId') = ?1
                     ) OR (
                        json_extract(effective_runtime_selection_json, '$.authSource.kind') = 'agent_account'
                        AND json_extract(effective_runtime_selection_json, '$.authSource.authContextId') = ?1
                     )
                 ) AS refs
                 WHERE NOT EXISTS (
                     SELECT 1
                     FROM bot_sessions bs
                     WHERE bs.session_id = refs.session_id
                       AND bs.kind = 'standby_topic'
                 )
                 ORDER BY refs.session_id ASC",
            )
            .map_err(storage_err(
                "agent_auth_context_impact_query_failed",
                "failed to inspect sessions using the Agent account",
            ))?;
        let rows = statement
            .query_map(params![auth_context_id.as_str()], |row| {
                row.get::<_, String>(0)
            })
            .map_err(storage_err(
                "agent_auth_context_impact_query_failed",
                "failed to inspect sessions using the Agent account",
            ))?;
        rows.map(|row| {
            row.map_err(storage_err(
                "agent_auth_context_impact_query_failed",
                "failed to read a session using the Agent account",
            ))
            .and_then(|session_id| parse_id(session_id, VibexSessionId::parse))
        })
        .collect()
    }

    const COLUMNS: &'static str = "
        auth_context_id, agent_id, status, account_hint_redacted,
        authenticated_via_method, revision, last_verified_at_ms,
        created_at_ms, updated_at_ms, account_kind, plan_label,
        plan_tier, account_email, sign_in_expires_at_ms, verification_source
    ";

    fn query_one(
        conn: &Connection,
        predicate: &str,
        value: &str,
    ) -> VibexResult<Option<AgentAuthContext>> {
        conn.query_row_cached_fixed_sql(
            &format!(
                "SELECT {} FROM agent_auth_contexts WHERE {predicate}",
                Self::COLUMNS
            ),
            params![value],
            Self::read_row,
        )
        .optional()
        .map_err(storage_err(
            "agent_auth_context_get_failed",
            "failed to read the Agent authentication context",
        ))?
        .map(Self::decode_row)
        .transpose()
    }

    fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawAgentAuthContext> {
        Ok(RawAgentAuthContext {
            auth_context_id: row.get(0)?,
            agent_id: row.get(1)?,
            status: row.get(2)?,
            account_hint: row.get(3)?,
            authenticated_via_method: row.get(4)?,
            revision: row.get(5)?,
            last_verified_at_ms: row.get(6)?,
            created_at_ms: row.get(7)?,
            updated_at_ms: row.get(8)?,
            account_kind: row.get(9)?,
            plan_label: row.get(10)?,
            plan_tier: row.get(11)?,
            account_email: row.get(12)?,
            sign_in_expires_at_ms: row.get(13)?,
            verification_source: row.get(14)?,
        })
    }

    fn decode_row(raw: RawAgentAuthContext) -> VibexResult<AgentAuthContext> {
        Ok(AgentAuthContext {
            id: parse_id(raw.auth_context_id, AgentAuthContextId::parse)?,
            agent_id: parse_id(raw.agent_id, AgentId::parse)?,
            status: enum_from_db(raw.status)?,
            account_hint: raw.account_hint,
            authenticated_via_method: raw.authenticated_via_method,
            revision: raw.revision,
            last_verified_at_ms: raw.last_verified_at_ms,
            created_at_ms: raw.created_at_ms,
            updated_at_ms: raw.updated_at_ms,
            account_kind: raw.account_kind.map(enum_from_db).transpose()?,
            plan_label: raw.plan_label,
            plan_tier: raw.plan_tier,
            account_email: raw.account_email,
            sign_in_expires_at_ms: raw.sign_in_expires_at_ms,
            verification_source: raw.verification_source.map(enum_from_db).transpose()?,
        })
    }
}

struct RawAgentAuthContext {
    auth_context_id: String,
    agent_id: String,
    status: String,
    account_hint: Option<String>,
    authenticated_via_method: Option<String>,
    revision: i64,
    last_verified_at_ms: Option<i64>,
    created_at_ms: i64,
    updated_at_ms: i64,
    account_kind: Option<String>,
    plan_label: Option<String>,
    plan_tier: Option<String>,
    account_email: Option<String>,
    sign_in_expires_at_ms: Option<i64>,
    verification_source: Option<String>,
}

/// Durable key/value store for one-time runtime bootstrap milestones (such as
/// first-start Agent auto-discovery).
pub struct RuntimeBootstrapStateRepository;

impl RuntimeBootstrapStateRepository {
    pub const FIRST_START_AGENT_DISCOVERY_KEY: &'static str = "first_start_agent_discovery_v1";

    pub fn get(conn: &Connection, key: &str) -> VibexResult<Option<String>> {
        conn.query_row_cached(
            "SELECT value_text FROM runtime_bootstrap_state WHERE key = ?1",
            params![key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(storage_err(
            "runtime_bootstrap_state_get_failed",
            "failed to read runtime bootstrap state",
        ))
    }

    pub fn set(conn: &Connection, key: &str, value: &str) -> VibexResult<()> {
        conn.execute_cached(
            "INSERT INTO runtime_bootstrap_state (key, value_text, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
                value_text = excluded.value_text,
                updated_at_ms = excluded.updated_at_ms",
            params![key, value, unix_timestamp_ms()],
        )
        .map_err(storage_err(
            "runtime_bootstrap_state_set_failed",
            "failed to persist runtime bootstrap state",
        ))?;
        Ok(())
    }

    pub fn set_if_absent(conn: &Connection, key: &str, value: &str) -> VibexResult<bool> {
        let changed = conn
            .execute_cached(
                "INSERT OR IGNORE INTO runtime_bootstrap_state (key, value_text, updated_at_ms)
                 VALUES (?1, ?2, ?3)",
                params![key, value, unix_timestamp_ms()],
            )
            .map_err(storage_err(
                "runtime_bootstrap_state_set_failed",
                "failed to persist runtime bootstrap state",
            ))?;
        Ok(changed > 0)
    }
}

pub struct AgentAuthenticationOperationRepository;

impl AgentAuthenticationOperationRepository {
    pub fn get_active_for_context(
        conn: &Connection,
        auth_context_id: &AgentAuthContextId,
    ) -> VibexResult<Option<AgentAuthenticationOperation>> {
        let operation_id = conn
            .query_row_cached(
                "SELECT operation_id
                 FROM agent_authentication_operations
                 WHERE auth_context_id = ?1 AND state IN (
                    'queued', 'discovering_methods', 'authenticating', 'awaiting_user',
                    'verifying', 'cancelling'
                 )
                 LIMIT 1",
                params![auth_context_id.as_str()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(storage_err(
                "agent_authentication_operation_get_failed",
                "failed to read the active Agent authentication operation",
            ))?
            .map(|value| parse_id(value, AgentAuthenticationOperationId::parse))
            .transpose()?;
        operation_id
            .as_ref()
            .map(|operation_id| Self::get(conn, operation_id))
            .transpose()
            .map(Option::flatten)
    }

    pub fn insert(conn: &Connection, operation: &AgentAuthenticationOperation) -> VibexResult<()> {
        conn.execute_cached(
            "INSERT INTO agent_authentication_operations (
                operation_id, auth_context_id, expected_context_revision,
                method_id, state, error_code, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                operation.operation_id.as_str(),
                operation.auth_context_id.as_str(),
                operation.expected_context_revision,
                operation.method_id,
                enum_to_db(&operation.state)?,
                operation.error_code,
                operation.created_at_ms,
                operation.updated_at_ms,
            ],
        )
        .map_err(|error| {
            if error
                .to_string()
                .contains("idx_agent_authentication_operations_active")
            {
                VibexError::conflict(
                    "agent_authentication_operation_in_progress",
                    "another authentication operation is already active for this Agent",
                )
            } else {
                storage_err(
                    "agent_authentication_operation_insert_failed",
                    "failed to persist the Agent authentication operation",
                )(error)
            }
        })?;
        Ok(())
    }

    pub fn get(
        conn: &Connection,
        operation_id: &AgentAuthenticationOperationId,
    ) -> VibexResult<Option<AgentAuthenticationOperation>> {
        conn.query_row_cached(
            "SELECT auth_context_id, expected_context_revision, method_id, state,
                    error_code, created_at_ms, updated_at_ms
             FROM agent_authentication_operations WHERE operation_id = ?1",
            params![operation_id.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            },
        )
        .optional()
        .map_err(storage_err(
            "agent_authentication_operation_get_failed",
            "failed to read the Agent authentication operation",
        ))?
        .map(|raw| {
            Ok(AgentAuthenticationOperation {
                operation_id: operation_id.clone(),
                auth_context_id: parse_id(raw.0, AgentAuthContextId::parse)?,
                expected_context_revision: raw.1,
                method_id: raw.2,
                state: enum_from_db(raw.3)?,
                error_code: raw.4,
                created_at_ms: raw.5,
                updated_at_ms: raw.6,
                browser_handoff: None,
            })
        })
        .transpose()
    }

    pub fn update_state(
        conn: &Connection,
        operation_id: &AgentAuthenticationOperationId,
        expected: AgentAuthenticationOperationState,
        next: AgentAuthenticationOperationState,
        error_code: Option<&str>,
    ) -> VibexResult<()> {
        let changed = conn
            .execute_cached(
                "UPDATE agent_authentication_operations
                 SET state = ?3, error_code = ?4, updated_at_ms = ?5
                 WHERE operation_id = ?1 AND state = ?2",
                params![
                    operation_id.as_str(),
                    enum_to_db(&expected)?,
                    enum_to_db(&next)?,
                    error_code,
                    unix_timestamp_ms(),
                ],
            )
            .map_err(storage_err(
                "agent_authentication_operation_update_failed",
                "failed to update the Agent authentication operation",
            ))?;
        if changed == 0 {
            return Err(VibexError::conflict(
                "agent_authentication_operation_state_conflict",
                "Agent authentication operation state changed concurrently",
            ));
        }
        Ok(())
    }

    pub fn cancel_incomplete_on_startup(conn: &Connection) -> VibexResult<usize> {
        conn.execute_cached(
            "UPDATE agent_authentication_operations
             SET state = 'cancelled', error_code = 'application_restarted', updated_at_ms = ?1
             WHERE state IN (
                'queued', 'discovering_methods', 'authenticating', 'awaiting_user',
                'verifying', 'cancelling'
             )",
            params![unix_timestamp_ms()],
        )
        .map_err(storage_err(
            "agent_authentication_operation_reconcile_failed",
            "failed to reconcile Agent authentication operations",
        ))
    }
}

pub struct AgentAuthModelCatalogRepository;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentAuthModelCatalogPayload {
    models: Vec<AgentAuthModelDescriptor>,
    #[serde(default)]
    runtime_options_complete: bool,
    #[serde(default)]
    model_names_complete: bool,
    #[serde(default)]
    default_reasoning_efforts: Vec<SessionConfigValue>,
    #[serde(default)]
    default_modes: Vec<SessionConfigValue>,
    #[serde(default)]
    default_features: Vec<SessionRuntimeFeature>,
}

impl AgentAuthModelCatalogRepository {
    pub fn upsert(conn: &Connection, snapshot: &AgentAuthModelCatalogSnapshot) -> VibexResult<()> {
        conn.execute_cached(
            "INSERT INTO agent_auth_model_catalog_snapshots (
                auth_context_id, auth_context_revision, runtime_fingerprint,
                discovery_source, status, catalog_json, last_success_at_ms,
                last_attempt_at_ms, last_error_code
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(auth_context_id, auth_context_revision, runtime_fingerprint)
             DO UPDATE SET
                discovery_source = excluded.discovery_source,
                status = excluded.status,
                catalog_json = excluded.catalog_json,
                last_success_at_ms = excluded.last_success_at_ms,
                last_attempt_at_ms = excluded.last_attempt_at_ms,
                last_error_code = excluded.last_error_code",
            params![
                snapshot.auth_context_id.as_str(),
                snapshot.auth_context_revision,
                snapshot.runtime_fingerprint,
                enum_to_db(&snapshot.discovery_source)?,
                enum_to_db(&snapshot.status)?,
                json_to_db(&AgentAuthModelCatalogPayload {
                    models: snapshot.models.clone(),
                    runtime_options_complete: snapshot.runtime_options_complete,
                    model_names_complete: snapshot.model_names_complete,
                    default_reasoning_efforts: snapshot.default_reasoning_efforts.clone(),
                    default_modes: snapshot.default_modes.clone(),
                    default_features: snapshot.default_features.clone(),
                })?,
                snapshot.last_success_at_ms,
                snapshot.last_attempt_at_ms,
                snapshot.last_error_code,
            ],
        )
        .map_err(storage_err(
            "agent_auth_model_catalog_upsert_failed",
            "failed to persist the Agent account model catalog",
        ))?;
        Ok(())
    }

    pub fn get(
        conn: &Connection,
        auth_context_id: &AgentAuthContextId,
        auth_context_revision: i64,
        runtime_fingerprint: &str,
    ) -> VibexResult<Option<AgentAuthModelCatalogSnapshot>> {
        conn.query_row_cached(
            "SELECT discovery_source, status, catalog_json, last_success_at_ms,
                    last_attempt_at_ms, last_error_code
             FROM agent_auth_model_catalog_snapshots
             WHERE auth_context_id = ?1 AND auth_context_revision = ?2
               AND runtime_fingerprint = ?3",
            params![
                auth_context_id.as_str(),
                auth_context_revision,
                runtime_fingerprint
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            },
        )
        .optional()
        .map_err(storage_err(
            "agent_auth_model_catalog_get_failed",
            "failed to read the Agent account model catalog",
        ))?
        .map(|raw| {
            decode_catalog_snapshot_json(
                &raw.2,
                AgentAuthModelCatalogSnapshot {
                    auth_context_id: auth_context_id.clone(),
                    auth_context_revision,
                    runtime_fingerprint: runtime_fingerprint.to_string(),
                    discovery_source: enum_from_db(raw.0)?,
                    status: enum_from_db(raw.1)?,
                    models: Vec::new(),
                    runtime_options_complete: false,
                    model_names_complete: false,
                    default_reasoning_efforts: Vec::new(),
                    default_modes: Vec::new(),
                    default_features: Vec::new(),
                    last_success_at_ms: raw.3,
                    last_attempt_at_ms: raw.4,
                    last_error_code: raw.5,
                },
            )
        })
        .transpose()
    }

    /// The newest complete catalogue for a context revision, whatever launch
    /// identity produced it.
    ///
    /// A managed Agent update or an application upgrade changes the launch
    /// fingerprint before the background refresh has re-discovered the
    /// catalogue. The exact lookup then finds nothing even though the previous
    /// catalogue still names the reader's Model. This is the fallback that keeps
    /// an existing configuration usable until the refresh writes the snapshot
    /// for the new identity; callers still prefer [`Self::get`] for the exact
    /// fingerprint.
    ///
    /// Only complete snapshots that actually describe a usable catalogue are
    /// returned. An `Available` snapshot is preferred over an
    /// `AgentDefaultOnly` one, so an explicit Model selection is not shadowed
    /// by a newer snapshot that lists no Models at all.
    pub fn latest_usable(
        conn: &Connection,
        auth_context_id: &AgentAuthContextId,
        auth_context_revision: i64,
    ) -> VibexResult<Option<AgentAuthModelCatalogSnapshot>> {
        conn.query_row_cached(
            "SELECT runtime_fingerprint, discovery_source, status, catalog_json,
                    last_success_at_ms, last_attempt_at_ms, last_error_code
             FROM agent_auth_model_catalog_snapshots
             WHERE auth_context_id = ?1 AND auth_context_revision = ?2
               AND status IN ('available', 'agent_default_only')
               AND json_extract(catalog_json, '$.runtimeOptionsComplete') = 1
               AND json_extract(catalog_json, '$.modelNamesComplete') = 1
             ORDER BY CASE status WHEN 'available' THEN 0 ELSE 1 END,
                      COALESCE(last_success_at_ms, 0) DESC,
                      last_attempt_at_ms DESC
             LIMIT 1",
            params![auth_context_id.as_str(), auth_context_revision],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .optional()
        .map_err(storage_err(
            "agent_auth_model_catalog_get_failed",
            "failed to read the Agent account model catalog",
        ))?
        .map(|raw| {
            decode_catalog_snapshot_json(
                &raw.3,
                AgentAuthModelCatalogSnapshot {
                    auth_context_id: auth_context_id.clone(),
                    auth_context_revision,
                    runtime_fingerprint: raw.0,
                    discovery_source: enum_from_db(raw.1)?,
                    status: enum_from_db(raw.2)?,
                    models: Vec::new(),
                    runtime_options_complete: false,
                    model_names_complete: false,
                    default_reasoning_efforts: Vec::new(),
                    default_modes: Vec::new(),
                    default_features: Vec::new(),
                    last_success_at_ms: raw.4,
                    last_attempt_at_ms: raw.5,
                    last_error_code: raw.6,
                },
            )
        })
        .transpose()
    }

    pub fn list_current(
        conn: &Connection,
        contexts: &[AgentAuthContext],
    ) -> VibexResult<Vec<AgentAuthModelCatalogSnapshot>> {
        let mut snapshots = Vec::new();
        for context in contexts {
            let mut statement = conn
                .prepare_cached(
                    "SELECT runtime_fingerprint, discovery_source, status, catalog_json,
                            last_success_at_ms, last_attempt_at_ms, last_error_code
                     FROM agent_auth_model_catalog_snapshots
                     WHERE auth_context_id = ?1 AND auth_context_revision = ?2
                     ORDER BY last_attempt_at_ms DESC",
                )
                .map_err(storage_err(
                    "agent_auth_model_catalog_list_failed",
                    "failed to list Agent account model catalogs",
                ))?;
            let rows = statement
                .query_map(params![context.id.as_str(), context.revision], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, Option<String>>(6)?,
                    ))
                })
                .map_err(storage_err(
                    "agent_auth_model_catalog_list_failed",
                    "failed to list Agent account model catalogs",
                ))?;
            for row in rows {
                let raw = row.map_err(storage_err(
                    "agent_auth_model_catalog_list_failed",
                    "failed to read an Agent account model catalog",
                ))?;
                snapshots.push(decode_catalog_snapshot_json(
                    &raw.3,
                    AgentAuthModelCatalogSnapshot {
                        auth_context_id: context.id.clone(),
                        auth_context_revision: context.revision,
                        runtime_fingerprint: raw.0,
                        discovery_source: enum_from_db(raw.1)?,
                        status: enum_from_db(raw.2)?,
                        models: Vec::new(),
                        runtime_options_complete: false,
                        model_names_complete: false,
                        default_reasoning_efforts: Vec::new(),
                        default_modes: Vec::new(),
                        default_features: Vec::new(),
                        last_success_at_ms: raw.4,
                        last_attempt_at_ms: raw.5,
                        last_error_code: raw.6,
                    },
                )?);
            }
        }
        Ok(snapshots)
    }

    pub fn delete_context(
        conn: &Connection,
        auth_context_id: &AgentAuthContextId,
    ) -> VibexResult<()> {
        conn.execute_cached(
            "DELETE FROM agent_auth_model_catalog_snapshots WHERE auth_context_id = ?1",
            params![auth_context_id.as_str()],
        )
        .map_err(storage_err(
            "agent_auth_model_catalog_delete_failed",
            "failed to invalidate the Agent account model catalog",
        ))?;
        Ok(())
    }
}

fn decode_catalog_snapshot_json(
    raw: &str,
    mut metadata: AgentAuthModelCatalogSnapshot,
) -> VibexResult<AgentAuthModelCatalogSnapshot> {
    if raw.trim_start().starts_with('[') {
        metadata.models = json_from_db(raw.to_string())?;
        return Ok(metadata);
    }
    let payload: AgentAuthModelCatalogPayload = json_from_db(raw.to_string())?;
    metadata.models = payload.models;
    metadata.runtime_options_complete = payload.runtime_options_complete;
    metadata.model_names_complete = payload.model_names_complete;
    metadata.default_reasoning_efforts = payload.default_reasoning_efforts;
    metadata.default_modes = payload.default_modes;
    metadata.default_features = payload.default_features;
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentAuthModelCatalogStatus, AgentModelDiscoverySource, SessionRuntimeFeatureKind,
    };

    fn migrated_connection() -> Connection {
        let mut connection = Connection::open_in_memory().unwrap();
        crate::apply_migrations(&mut connection).unwrap();
        connection
    }

    #[test]
    fn one_default_context_is_reused_and_the_database_rejects_a_second_account() {
        let connection = migrated_connection();
        let agent_id = AgentId::parse("codex").unwrap();

        let first = AgentAuthContextRepository::ensure_default(&connection, &agent_id).unwrap();
        let second = AgentAuthContextRepository::ensure_default(&connection, &agent_id).unwrap();

        assert_eq!(first.id, second.id);
        assert_eq!(
            AgentAuthContextRepository::list(&connection).unwrap(),
            vec![first]
        );
        let duplicate = connection.execute(
            "INSERT INTO agent_auth_contexts (
                auth_context_id, agent_id, status, revision, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, 'unverified', 1, 1, 1)",
            params![AgentAuthContextId::new().as_str(), agent_id.as_str()],
        );
        assert!(
            duplicate.is_err(),
            "UNIQUE(agent_id) must reject a second account"
        );
    }

    #[test]
    fn revision_change_invalidates_models_and_stale_writers_fail_closed() {
        let connection = migrated_connection();
        let context = AgentAuthContextRepository::ensure_default(
            &connection,
            &AgentId::parse("codex").unwrap(),
        )
        .unwrap();
        AgentAuthModelCatalogRepository::upsert(
            &connection,
            &AgentAuthModelCatalogSnapshot {
                auth_context_id: context.id.clone(),
                auth_context_revision: context.revision,
                runtime_fingerprint: "runtime-v1".to_string(),
                discovery_source: AgentModelDiscoverySource::AgentDefault,
                status: AgentAuthModelCatalogStatus::AgentDefaultOnly,
                models: Vec::new(),
                runtime_options_complete: false,
                model_names_complete: false,
                default_reasoning_efforts: Vec::new(),
                default_modes: Vec::new(),
                default_features: Vec::new(),
                last_success_at_ms: Some(1),
                last_attempt_at_ms: 1,
                last_error_code: None,
            },
        )
        .unwrap();

        let updated = AgentAuthContextRepository::compare_and_set(
            &connection,
            &context.id,
            context.revision,
            AgentAuthContextStatus::Authenticated,
            Some("work account"),
            Some("browser"),
            Some(2),
            true,
        )
        .unwrap();
        assert_eq!(updated.revision, context.revision + 1);
        assert!(
            AgentAuthModelCatalogRepository::get(
                &connection,
                &context.id,
                context.revision,
                "runtime-v1",
            )
            .unwrap()
            .is_none()
        );

        let stale = AgentAuthContextRepository::compare_and_set(
            &connection,
            &context.id,
            context.revision,
            AgentAuthContextStatus::Unavailable,
            None,
            None,
            None,
            false,
        )
        .unwrap_err();
        assert_eq!(stale.code, "agent_auth_context_revision_conflict");
    }

    #[test]
    fn model_catalog_round_trips_default_runtime_controls_and_reads_legacy_rows() {
        let connection = migrated_connection();
        let context = AgentAuthContextRepository::ensure_default(
            &connection,
            &AgentId::parse("opencode").unwrap(),
        )
        .unwrap();
        let snapshot = AgentAuthModelCatalogSnapshot {
            auth_context_id: context.id.clone(),
            auth_context_revision: context.revision,
            runtime_fingerprint: "runtime-controls".to_string(),
            discovery_source: AgentModelDiscoverySource::AgentDefault,
            status: AgentAuthModelCatalogStatus::AgentDefaultOnly,
            models: Vec::new(),
            runtime_options_complete: true,
            model_names_complete: true,
            default_reasoning_efforts: vec![SessionConfigValue {
                value: "high".to_string(),
                label: Some("High".to_string()),
            }],
            default_modes: vec![SessionConfigValue {
                value: "build".to_string(),
                label: Some("Build".to_string()),
            }],
            default_features: vec![SessionRuntimeFeature {
                id: "auto_apply".to_string(),
                label: "Auto apply".to_string(),
                description: None,
                kind: SessionRuntimeFeatureKind::Toggle,
                current_value: None,
                default_value: None,
                values: Vec::new(),
            }],
            last_success_at_ms: Some(10),
            last_attempt_at_ms: 10,
            last_error_code: None,
        };
        AgentAuthModelCatalogRepository::upsert(&connection, &snapshot).unwrap();

        assert_eq!(
            AgentAuthModelCatalogRepository::get(
                &connection,
                &context.id,
                context.revision,
                "runtime-controls",
            )
            .unwrap(),
            Some(snapshot)
        );

        connection
            .execute(
                "INSERT INTO agent_auth_model_catalog_snapshots (
                    auth_context_id, auth_context_revision, runtime_fingerprint,
                    discovery_source, status, catalog_json, last_success_at_ms,
                    last_attempt_at_ms, last_error_code
                 ) VALUES (?1, ?2, 'legacy-runtime', 'agent_default',
                    'agent_default_only', '[]', 11, 11, NULL)",
                params![context.id.as_str(), context.revision],
            )
            .unwrap();
        let legacy = AgentAuthModelCatalogRepository::get(
            &connection,
            &context.id,
            context.revision,
            "legacy-runtime",
        )
        .unwrap()
        .unwrap();
        assert!(legacy.models.is_empty());
        assert!(legacy.default_reasoning_efforts.is_empty());
        assert!(legacy.default_modes.is_empty());
        assert!(legacy.default_features.is_empty());
        // A row written before the Agent's own Model names travelled with the
        // catalog reads as incomplete, which is what schedules its one refresh.
        assert!(!legacy.model_names_complete);
    }

    /// A launch-identity change must not make a complete catalogue disappear
    /// while the background refresh is still re-discovering it.
    #[test]
    fn latest_usable_catalog_prefers_a_complete_available_snapshot() {
        let connection = migrated_connection();
        let context = AgentAuthContextRepository::ensure_default(
            &connection,
            &AgentId::parse("opencode").unwrap(),
        )
        .unwrap();
        let snapshot = |fingerprint: &str,
                        status: AgentAuthModelCatalogStatus,
                        model: Option<&str>,
                        complete: bool,
                        last_success: i64| AgentAuthModelCatalogSnapshot {
            auth_context_id: context.id.clone(),
            auth_context_revision: context.revision,
            runtime_fingerprint: fingerprint.to_string(),
            discovery_source: AgentModelDiscoverySource::SessionConfig,
            status,
            models: model
                .map(|model_id| {
                    vec![vibex_core::AgentAuthModelDescriptor {
                        model_id: model_id.to_string(),
                        label: model_id.to_string(),
                        reasoning_efforts: Vec::new(),
                        modes: Vec::new(),
                        features: Vec::new(),
                    }]
                })
                .unwrap_or_default(),
            runtime_options_complete: complete,
            model_names_complete: complete,
            default_reasoning_efforts: Vec::new(),
            default_modes: Vec::new(),
            default_features: Vec::new(),
            last_success_at_ms: Some(last_success),
            last_attempt_at_ms: last_success,
            last_error_code: None,
        };

        AgentAuthModelCatalogRepository::upsert(
            &connection,
            &snapshot(
                "sha256:old",
                AgentAuthModelCatalogStatus::Available,
                Some("deepseek-flash"),
                true,
                5,
            ),
        )
        .unwrap();
        AgentAuthModelCatalogRepository::upsert(
            &connection,
            &snapshot(
                "sha256:new-but-empty",
                AgentAuthModelCatalogStatus::AgentDefaultOnly,
                None,
                true,
                10,
            ),
        )
        .unwrap();
        AgentAuthModelCatalogRepository::upsert(
            &connection,
            &snapshot(
                "sha256:incomplete",
                AgentAuthModelCatalogStatus::Available,
                Some("later-model"),
                false,
                20,
            ),
        )
        .unwrap();

        let usable = AgentAuthModelCatalogRepository::latest_usable(
            &connection,
            &context.id,
            context.revision,
        )
        .unwrap()
        .expect("the old complete catalogue is still usable");
        assert_eq!(usable.runtime_fingerprint, "sha256:old");
        assert_eq!(usable.models[0].model_id, "deepseek-flash");

        assert!(
            AgentAuthModelCatalogRepository::latest_usable(
                &connection,
                &context.id,
                context.revision + 1,
            )
            .unwrap()
            .is_none(),
            "another revision must not read this catalogue"
        );
    }

    #[test]
    fn active_authentication_operation_query_tracks_only_incomplete_states() {
        let connection = migrated_connection();
        let context = AgentAuthContextRepository::ensure_default(
            &connection,
            &AgentId::parse("codex").unwrap(),
        )
        .unwrap();
        let operation = AgentAuthenticationOperation {
            operation_id: AgentAuthenticationOperationId::new(),
            auth_context_id: context.id.clone(),
            expected_context_revision: context.revision,
            method_id: "browser".to_string(),
            state: AgentAuthenticationOperationState::Queued,
            error_code: None,
            created_at_ms: 1,
            updated_at_ms: 1,
            browser_handoff: None,
        };
        AgentAuthenticationOperationRepository::insert(&connection, &operation).unwrap();

        assert_eq!(
            AgentAuthenticationOperationRepository::get_active_for_context(
                &connection,
                &context.id,
            )
            .unwrap(),
            Some(operation.clone())
        );

        AgentAuthenticationOperationRepository::update_state(
            &connection,
            &operation.operation_id,
            AgentAuthenticationOperationState::Queued,
            AgentAuthenticationOperationState::Succeeded,
            None,
        )
        .unwrap();
        assert!(
            AgentAuthenticationOperationRepository::get_active_for_context(
                &connection,
                &context.id,
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn local_discovery_and_optimistic_promotion_preserve_revision_and_clear_on_logout() {
        let connection = migrated_connection();
        let agent_id = AgentId::parse("claude").unwrap();
        let initial = AgentAuthContextRepository::ensure_default(&connection, &agent_id).unwrap();
        assert_eq!(initial.status, AgentAuthContextStatus::Unverified);
        assert_eq!(initial.account_kind, None);
        assert_eq!(initial.verification_source, None);

        let metadata = AgentAuthContextMetadataUpdate {
            account_hint: Some("alice@example.com · Max".to_string()),
            account_kind: Some(AgentAccountKind::Subscription),
            plan_label: Some("Claude Max".to_string()),
            plan_tier: Some("max".to_string()),
            account_email: Some("alice@example.com".to_string()),
            sign_in_expires_at_ms: Some(1_900_000_000_000),
            clear_sign_in_expires_at: false,
            authenticated_via_method: Some("local_oauth".to_string()),
        };
        let promoted = AgentAuthContextRepository::apply_local_discovery(
            &connection,
            &initial.id,
            initial.revision,
            true,
            &metadata,
        )
        .unwrap()
        .expect("local discovery should update context");
        assert_eq!(promoted.status, AgentAuthContextStatus::Authenticated);
        assert_eq!(promoted.revision, initial.revision);
        assert_eq!(promoted.account_kind, Some(AgentAccountKind::Subscription));
        assert_eq!(promoted.plan_label.as_deref(), Some("Claude Max"));
        assert_eq!(promoted.plan_tier.as_deref(), Some("max"));
        assert_eq!(promoted.account_email.as_deref(), Some("alice@example.com"));
        assert_eq!(promoted.sign_in_expires_at_ms, Some(1_900_000_000_000));
        assert_eq!(
            promoted.verification_source,
            Some(AgentAuthVerificationSource::LocalConfigFastPath)
        );
        assert_eq!(
            promoted.display_account_summary().as_deref(),
            Some("alice@example.com · Claude Max")
        );

        // Signing out clears structured metadata and prevents local discovery
        // from silently re-promoting an explicitly signed-out context.
        let logged_out = AgentAuthContextRepository::compare_and_set(
            &connection,
            &promoted.id,
            promoted.revision,
            AgentAuthContextStatus::AuthenticationRequired,
            None,
            None,
            None,
            true,
        )
        .unwrap();
        assert_eq!(logged_out.account_email, None);
        assert_eq!(logged_out.plan_label, None);
        assert_eq!(logged_out.account_kind, None);
        assert_eq!(logged_out.verification_source, None);

        let unchanged = AgentAuthContextRepository::apply_local_discovery(
            &connection,
            &logged_out.id,
            logged_out.revision,
            true,
            &metadata,
        )
        .unwrap()
        .expect("signed-out context should be returned unchanged");
        assert_eq!(
            unchanged.status,
            AgentAuthContextStatus::AuthenticationRequired
        );
        assert_eq!(unchanged.account_email, None);

        // Optimistic session promotion transitions Unverified -> Authenticated
        // without changing revision.
        let codex = AgentId::parse("codex").unwrap();
        let unverified = AgentAuthContextRepository::ensure_default(&connection, &codex).unwrap();
        let optimistic = AgentAuthContextRepository::promote_optimistic_session(
            &connection,
            &unverified.id,
            unverified.revision,
        )
        .unwrap()
        .expect("unverified context should promote optimistically");
        assert_eq!(optimistic.status, AgentAuthContextStatus::Authenticated);
        assert_eq!(optimistic.revision, unverified.revision);
        assert_eq!(
            optimistic.verification_source,
            Some(AgentAuthVerificationSource::OptimisticSession)
        );
        assert!(
            AgentAuthContextRepository::promote_optimistic_session(
                &connection,
                &optimistic.id,
                optimistic.revision,
            )
            .unwrap()
            .is_none(),
            "second promotion on already authenticated context is a no-op"
        );
    }

    #[test]
    fn local_discovery_recovers_unavailable_context_without_overriding_verifying() {
        let connection = migrated_connection();
        let opencode = AgentId::parse("opencode").unwrap();
        let initial = AgentAuthContextRepository::ensure_default(&connection, &opencode).unwrap();
        let unavailable = AgentAuthContextRepository::compare_and_set(
            &connection,
            &initial.id,
            initial.revision,
            AgentAuthContextStatus::Unavailable,
            None,
            None,
            None,
            true,
        )
        .unwrap();
        assert_eq!(unavailable.status, AgentAuthContextStatus::Unavailable);
        assert_eq!(unavailable.revision, initial.revision + 1);
        assert_eq!(unavailable.verification_source, None);
        assert_eq!(unavailable.last_verified_at_ms, None);

        let metadata = AgentAuthContextMetadataUpdate {
            account_hint: Some("OpenCode (bai, ephone)".to_string()),
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("OpenCode (bai, ephone)".to_string()),
            plan_tier: None,
            account_email: None,
            sign_in_expires_at_ms: None,
            clear_sign_in_expires_at: false,
            authenticated_via_method: Some("local_opencode_auth".to_string()),
        };

        // Metadata-only update without promotion keeps Unavailable intact.
        let metadata_only = AgentAuthContextRepository::apply_local_discovery(
            &connection,
            &unavailable.id,
            unavailable.revision,
            false,
            &metadata,
        )
        .unwrap()
        .expect("metadata-only discovery should update context");
        assert_eq!(metadata_only.status, AgentAuthContextStatus::Unavailable);
        assert_eq!(metadata_only.revision, unavailable.revision);
        assert_eq!(
            metadata_only.plan_label.as_deref(),
            Some("OpenCode (bai, ephone)")
        );

        // Positive local credential detection recovers Unavailable -> Authenticated
        // without bumping revision so any waiting session fence remains consistent.
        let recovered = AgentAuthContextRepository::apply_local_discovery(
            &connection,
            &unavailable.id,
            unavailable.revision,
            true,
            &metadata,
        )
        .unwrap()
        .expect("local discovery should recover unavailable context");
        assert_eq!(recovered.status, AgentAuthContextStatus::Authenticated);
        assert_eq!(recovered.revision, unavailable.revision);
        assert_eq!(
            recovered.verification_source,
            Some(AgentAuthVerificationSource::LocalConfigFastPath)
        );
        assert!(recovered.last_verified_at_ms.is_some());
        assert_eq!(
            recovered.authenticated_via_method.as_deref(),
            Some("local_opencode_auth")
        );

        // An active interactive verification must never be overwritten.
        let verifying = AgentAuthContextRepository::compare_and_set(
            &connection,
            &recovered.id,
            recovered.revision,
            AgentAuthContextStatus::Verifying,
            recovered.account_hint.as_deref(),
            recovered.authenticated_via_method.as_deref(),
            None,
            true,
        )
        .unwrap();
        let untouched = AgentAuthContextRepository::apply_local_discovery(
            &connection,
            &verifying.id,
            verifying.revision,
            true,
            &metadata,
        )
        .unwrap()
        .expect("verifying context should be returned unchanged");
        assert_eq!(untouched.status, AgentAuthContextStatus::Verifying);
        assert_eq!(untouched.revision, verifying.revision);
    }

    #[test]
    fn migration_103_leaves_fresh_db_ready_for_first_start_and_marks_legacy_db() {
        let fresh = migrated_connection();
        assert_eq!(
            RuntimeBootstrapStateRepository::get(
                &fresh,
                RuntimeBootstrapStateRepository::FIRST_START_AGENT_DISCOVERY_KEY,
            )
            .unwrap(),
            None
        );
        assert!(
            RuntimeBootstrapStateRepository::set_if_absent(
                &fresh,
                RuntimeBootstrapStateRepository::FIRST_START_AGENT_DISCOVERY_KEY,
                "completed",
            )
            .unwrap()
        );
        assert!(
            !RuntimeBootstrapStateRepository::set_if_absent(
                &fresh,
                RuntimeBootstrapStateRepository::FIRST_START_AGENT_DISCOVERY_KEY,
                "second",
            )
            .unwrap()
        );
        assert_eq!(
            RuntimeBootstrapStateRepository::get(
                &fresh,
                RuntimeBootstrapStateRepository::FIRST_START_AGENT_DISCOVERY_KEY,
            )
            .unwrap()
            .as_deref(),
            Some("completed")
        );

        // Simulate upgrading a database that already had a configured agent at v102.
        let mut legacy = migrated_connection();
        legacy
            .execute(
                "DELETE FROM schema_migrations WHERE version = 103",
                params![],
            )
            .unwrap();
        legacy
            .execute("DELETE FROM runtime_bootstrap_state", params![])
            .unwrap();
        legacy
            .execute(
                "INSERT INTO agent_configs (
                    agent_id, runtime_kind, source_kind, enabled, order_index,
                    env_json, params_json, created_at_ms, updated_at_ms, program_preference
                 ) VALUES ('claude', 'acp', 'builtin', 1, 0, '{}', '{}', 1, 1, 'prefer_user')",
                params![],
            )
            .unwrap();

        let applied = crate::apply_migrations(&mut legacy).unwrap();
        assert!(
            applied
                .iter()
                .any(|entry| entry == "103:zero_config_bootstrap_and_auth_metadata"),
            "expected migration 103 to run on legacy v102 database: {applied:?}"
        );
        assert_eq!(
            RuntimeBootstrapStateRepository::get(
                &legacy,
                RuntimeBootstrapStateRepository::FIRST_START_AGENT_DISCOVERY_KEY,
            )
            .unwrap()
            .as_deref(),
            Some("legacy_upgrade")
        );
    }

    #[test]
    fn referencing_session_ids_excludes_hidden_bot_standby_topics() {
        let mut connection = migrated_connection();
        let agent_id = AgentId::parse("codex").unwrap();
        let context = AgentAuthContextRepository::ensure_default(&connection, &agent_id).unwrap();
        let (_project, workspace) = crate::WorkspaceRepository::ensure(
            &connection,
            "~/tmp/vibex-auth-standby-filter-test",
            vibex_core::WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let now = unix_timestamp_ms();
        let bot_id = vibex_core::BotId::new();
        let bot = vibex_core::BotRecord {
            id: bot_id.clone(),
            slug: "auth-standby-filter-bot".to_string(),
            name: "Auth Standby Bot".to_string(),
            description: String::new(),
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
            template_id: None,
            avatar: vibex_core::BotAvatar::default(),
            reply_style: vibex_core::BotReplyStyle::Concise,
            soul: String::new(),
            soul_sha256: String::new(),
            paused: false,
            first_look_completed: false,
            default_runtime: None,
            autonomy_preset: vibex_core::BotAutonomyPreset::default(),
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: Default::default(),
            execution_policy: Default::default(),
            allowed_project_ids: vec![workspace.project_id.clone()],
            skill_project_ids: Vec::new(),
            home_workspace_id: workspace.id.clone(),
            home_session_id: None,
            accepted_offers: Vec::new(),
            memory_config: Default::default(),
            look_around: Default::default(),
            peer_link_preset: Default::default(),
            created_at_ms: now,
            updated_at_ms: now,
            archived_at_ms: None,
        };
        crate::BotRepository::insert(&connection, &bot).unwrap();

        let make_session = |title: &str| vibex_core::AgentSession {
            id: VibexSessionId::new(),
            title: title.to_string(),
            project_id: workspace.project_id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: agent_id.clone(),
            state: vibex_core::AgentSessionState::Idle,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };

        let visible_session = make_session("Visible Project Session");
        let bot_home_session = make_session("Visible Bot Home");
        let standby_by_selection = make_session("Hidden Standby Selection");
        let standby_by_binding = make_session("Hidden Standby Binding");

        for session in [
            &visible_session,
            &bot_home_session,
            &standby_by_selection,
            &standby_by_binding,
        ] {
            crate::SessionRepository::insert(&connection, session).unwrap();
        }
        crate::BotSessionRepository::link(
            &connection,
            &vibex_core::BotSessionLink {
                bot_id: bot_id.clone(),
                session_id: bot_home_session.id.clone(),
                kind: vibex_core::BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: now,
            },
        )
        .unwrap();
        crate::BotSessionRepository::link(
            &connection,
            &vibex_core::BotSessionLink {
                bot_id: bot_id.clone(),
                session_id: standby_by_selection.id.clone(),
                kind: vibex_core::BotSessionKind::StandbyTopic,
                external_ref: Some("fp-sel".to_string()),
                is_home: false,
                created_at_ms: now,
            },
        )
        .unwrap();
        crate::BotSessionRepository::link(
            &connection,
            &vibex_core::BotSessionLink {
                bot_id: bot_id.clone(),
                session_id: standby_by_binding.id.clone(),
                kind: vibex_core::BotSessionKind::StandbyTopic,
                external_ref: Some("fp-bind".to_string()),
                is_home: false,
                created_at_ms: now,
            },
        )
        .unwrap();

        let selection_json =
            serde_json::to_string(&vibex_core::SessionRuntimeSelection::agent_default(
                agent_id.clone(),
                context.id.clone(),
            ))
            .unwrap();
        for sid in [&visible_session.id, &standby_by_selection.id] {
            connection
                .execute(
                    "UPDATE agent_sessions
                     SET desired_runtime_selection_json = ?2,
                         effective_runtime_selection_json = ?2
                     WHERE session_id = ?1",
                    params![sid.as_str(), selection_json],
                )
                .unwrap();
        }
        for sid in [&bot_home_session.id, &standby_by_binding.id] {
            crate::RuntimeBindingRepository::insert(
                &connection,
                &vibex_core::RuntimeBinding {
                    binding_id: vibex_core::RuntimeBindingId::new(),
                    session_id: sid.clone(),
                    agent_id: agent_id.clone(),
                    transport_kind: vibex_core::TransportKind::Acp,
                    auth_source: vibex_core::RuntimeAuthSource::agent_account(context.id.clone()),
                    auth_source_revision: context.revision,
                    adapter_id: vibex_core::AcpAdapterId::parse("codex-acp").unwrap(),
                    adapter_version: "1.0.0".to_string(),
                    adapter_compatibility_identity: "codex-acp@v1".to_string(),
                    native_session_id: Some(format!("native-{}", sid.as_str())),
                    native_state_home_id: vibex_core::NativeStateHomeId::new(),
                    provider_resume_identity: None,
                    process_spawn_fingerprint: "fp-test".to_string(),
                    session_runtime_config_state: Default::default(),
                    capability_snapshot: None,
                    restore_compatibility_key: None,
                    last_context_sequence: 0,
                    last_summary_sequence: 0,
                    context_bridge_version: 0,
                    activation_generation: 0,
                    binding_state: vibex_core::BindingState::Current,
                    created_by_switch_id: None,
                    created_at_ms: now,
                    updated_at_ms: now,
                },
            )
            .unwrap();
        }

        let mut expected = vec![visible_session.id.clone(), bot_home_session.id.clone()];
        expected.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        assert_eq!(
            AgentAuthContextRepository::referencing_session_ids(&connection, &context.id).unwrap(),
            expected,
            "referencing_session_ids must exclude hidden standby_topic rows from both selection and binding arms"
        );

        // Once a standby topic is atomically claimed into a visible direct topic,
        // it immediately counts as a referencing session.
        assert!(
            crate::BotSessionRepository::claim_standby_topic(
                &mut connection,
                &bot_id,
                &standby_by_selection.id,
                "Claimed Topic",
                true,
                now + 100,
            )
            .unwrap()
        );
        expected.push(standby_by_selection.id.clone());
        expected.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        assert_eq!(
            AgentAuthContextRepository::referencing_session_ids(&connection, &context.id).unwrap(),
            expected
        );
    }

    #[test]
    fn apply_local_discovery_clears_stale_expiry_only_when_requested() {
        let connection = migrated_connection();
        let codex = AgentId::parse("codex").unwrap();
        let initial = AgentAuthContextRepository::ensure_default(&connection, &codex).unwrap();

        let promoted = AgentAuthContextRepository::apply_local_discovery(
            &connection,
            &initial.id,
            initial.revision,
            true,
            &AgentAuthContextMetadataUpdate {
                account_kind: Some(AgentAccountKind::Subscription),
                plan_label: Some("ChatGPT Pro".to_string()),
                sign_in_expires_at_ms: Some(1_700_010_000_000),
                authenticated_via_method: Some("local_chatgpt_oauth".to_string()),
                ..Default::default()
            },
        )
        .unwrap()
        .expect("initial promotion should succeed");
        assert_eq!(promoted.status, AgentAuthContextStatus::Authenticated);
        assert_eq!(promoted.sign_in_expires_at_ms, Some(1_700_010_000_000));

        // Without clear_sign_in_expires_at, passing None preserves the persisted timestamp.
        let preserved = AgentAuthContextRepository::apply_local_discovery(
            &connection,
            &promoted.id,
            promoted.revision,
            false,
            &AgentAuthContextMetadataUpdate {
                plan_label: Some("ChatGPT Pro".to_string()),
                sign_in_expires_at_ms: None,
                clear_sign_in_expires_at: false,
                ..Default::default()
            },
        )
        .unwrap()
        .expect("metadata enrichment should succeed");
        assert_eq!(preserved.sign_in_expires_at_ms, Some(1_700_010_000_000));

        // With clear_sign_in_expires_at = true, stale persisted expiry is cleared to None
        // while keeping status Authenticated and revision unchanged.
        let cleared = AgentAuthContextRepository::apply_local_discovery(
            &connection,
            &preserved.id,
            preserved.revision,
            true,
            &AgentAuthContextMetadataUpdate {
                account_kind: Some(AgentAccountKind::Subscription),
                plan_label: Some("ChatGPT Pro".to_string()),
                sign_in_expires_at_ms: None,
                clear_sign_in_expires_at: true,
                authenticated_via_method: Some("local_chatgpt_oauth".to_string()),
                ..Default::default()
            },
        )
        .unwrap()
        .expect("refreshable discovery should clear stale expiry");
        assert_eq!(cleared.status, AgentAuthContextStatus::Authenticated);
        assert_eq!(cleared.revision, promoted.revision);
        assert_eq!(cleared.sign_in_expires_at_ms, None);
    }
}
