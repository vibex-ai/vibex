//! Cross-instance session clone export/import and native state artifact
//! migration.
//!
//! Exporting captures a single-project snapshot of one or more ACP sessions:
//! durable timeline entries (normalized so interrupted turns settle cleanly),
//! the session's `SessionRuntimeSelection` + non-secret Provider Profile hint,
//! and a bounded native session artifact (`Claude`, `Codex`, `OpenCode`,
//! `Antigravity`) when available.
//!
//! Importing materializes new sessions on the target runtime with **zero ACP
//! subprocesses spawned at import time**. When a native artifact is present, it
//! is written to the target runtime's native state home under a freshly minted
//! `native_session_id` with `cwd` / `sessionId` rewritten to the target
//! workspace root, and an `Inactive` `RuntimeBinding` marked with
//! [`CLONED_SESSION_RESUME_IDENTITY`] (`last_context_sequence = max_sequence`)
//! is seeded so the first turn resumes natively to preserve upstream LLM Prompt
//! Cache prefixes (falling back to `ContextBridgeService` automatically if the
//! adapter reports `NotFound` or `Unsupported`).

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;
use vibex_config_switch::workspace_projection_key;
use vibex_core::{
    AgentId, AgentSession, AgentSessionState, BindingState, CLONED_SESSION_RESUME_IDENTITY,
    CloneProviderProfileHint, ClonedTimelineEntry, ExportedCloneSession,
    ImportedCloneSessionMapping, MAX_CLONE_TIMELINE_ITEMS_PER_SESSION,
    MAX_NATIVE_ARTIFACT_BYTES_PER_SESSION, MAX_SESSION_CLONE_ARTIFACT_CHUNKS,
    NativeSessionCloneArtifact, NativeStateHomeId, OpenCodeClonedMessage, OpenCodeClonedPart,
    PathRewriteMap, PathRewriter, ProviderProfile, ProviderProfileId, RuntimeAuthSource,
    RuntimeBinding, RuntimeBindingId, SESSION_CLONE_ARTIFACT_CHUNK_BYTES, SessionCloneBundle,
    SessionCloneDownloadArtifactChunkRequest, SessionCloneDownloadArtifactChunkResponse,
    SessionCloneExportRequest, SessionCloneImportRequest, SessionCloneImportResult,
    SessionCloneUploadArtifactChunkRequest, SessionCloneUploadArtifactChunkResponse,
    SessionRuntimeConfigState, SessionRuntimeSelection, SessionTransport, TimelinePayload,
    ToolCallStatus, TransportKind, VibexError, VibexResult, VibexSessionId, default_acp_adapter_id,
    new_session_clone_transfer_id, normalize_agent_session_title, unix_timestamp_ms,
};
use vibex_db::{
    AgentAuthContextRepository, AgentSessionRuntimeRepository, ModelProviderProfileRepository,
    ProviderProfileRepository, RuntimeBindingRepository, SessionCloneRepository, SessionRepository,
    WorkspaceRepository,
};

use crate::AgentManager;

mod path_rewrite;

use path_rewrite::{rewrite_claude_record, rewrite_cloned_timeline, rewrite_codex_payload};

const CLAUDE_AGENT_ID: &str = "claude";
const CODEX_AGENT_ID: &str = "codex";
const OPENCODE_AGENT_ID: &str = "opencode";
const ANTIGRAVITY_AGENT_ID: &str = "antigravity";

const GEMINI_HOME_ENV_VAR: &str = "GEMINI_HOME";
const DEFAULT_GEMINI_HOME_DIR_NAME: &str = ".gemini";
const ANTIGRAVITY_CLI_DIR_NAME: &str = "antigravity-cli";
const ANTIGRAVITY_ACP_DIR_NAME: &str = "antigravity-acp";
const ANTIGRAVITY_CONVERSATIONS_DIR_NAME: &str = "conversations";
/// Antigravity `steps` rows can retain full before/after file snapshots on large
/// files (for example multi-megabyte edits), so uncompressed SQLite databases
/// regularly exceed 32 MiB while compressing to ~2–3 MiB with long-distance
/// zstd matching.
const MAX_ANTIGRAVITY_DECOMPRESSED_DB_BYTES: usize = 256 * 1024 * 1024;
const MAX_ANTIGRAVITY_SIDECAR_META_BYTES: usize = 64 * 1024;
const MAX_CODEX_SESSION_INDEX_BYTES: usize = 16 * 1024 * 1024;
const ANTIGRAVITY_ZSTD_COMPRESSION_LEVEL: i32 = 6;
/// 128 MiB zstd window log (`1 << 27`) so repeated file snapshots spaced > 4 MiB
/// apart across `steps` rows deduplicate cleanly.
const ANTIGRAVITY_ZSTD_WINDOW_LOG: u32 = 27;
pub(crate) const SQLITE_HEADER_MAGIC: &[u8; 16] = b"SQLite format 3\0";

const SESSION_CLONE_STAGING_DIR_NAME: &str = "session-clone-staging";
const SESSION_CLONE_STAGING_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_STAGED_ARTIFACT_JSON_BYTES: usize = MAX_NATIVE_ARTIFACT_BYTES_PER_SESSION + 512 * 1024;

impl AgentManager {
    /// Exports a bounded, single-project session clone bundle.
    pub async fn export_session_clone_bundle(
        &self,
        request: SessionCloneExportRequest,
    ) -> VibexResult<SessionCloneBundle> {
        request.validate()?;
        let db_path = self.database_path().to_path_buf();
        tokio::task::spawn_blocking(move || export_bundle_blocking(&db_path, request))
            .await
            .map_err(|error| {
                VibexError::process(
                    "session_clone_export_join_failed",
                    "session clone export worker task failed",
                )
                .with_diagnostic("error", error.to_string())
            })?
    }

    /// Uploads a single chunk of a large native session clone artifact into the
    /// runtime's private staging directory ahead of `import_session_clone_bundle`.
    pub async fn upload_session_clone_artifact_chunk(
        &self,
        request: SessionCloneUploadArtifactChunkRequest,
    ) -> VibexResult<SessionCloneUploadArtifactChunkResponse> {
        request.validate()?;
        let db_path = self.database_path().to_path_buf();
        tokio::task::spawn_blocking(move || upload_artifact_chunk_blocking(&db_path, request))
            .await
            .map_err(|error| {
                VibexError::process(
                    "session_clone_upload_chunk_join_failed",
                    "session clone artifact chunk upload worker task failed",
                )
                .with_diagnostic("error", error.to_string())
            })?
    }

    /// Downloads a single chunk of a large native session clone artifact staged
    /// by `export_session_clone_bundle` (`NativeSessionCloneArtifact::StagedRef`).
    pub async fn download_session_clone_artifact_chunk(
        &self,
        request: SessionCloneDownloadArtifactChunkRequest,
    ) -> VibexResult<SessionCloneDownloadArtifactChunkResponse> {
        request.validate()?;
        let db_path = self.database_path().to_path_buf();
        tokio::task::spawn_blocking(move || download_artifact_chunk_blocking(&db_path, request))
            .await
            .map_err(|error| {
                VibexError::process(
                    "session_clone_download_chunk_join_failed",
                    "session clone artifact chunk download worker task failed",
                )
                .with_diagnostic("error", error.to_string())
            })?
    }

    /// Imports a session clone bundle into `target_workspace_root` without
    /// spawning any ACP subprocesses, announcing each newly created session and
    /// its timeline items to live subscribers.
    pub async fn import_session_clone_bundle(
        &self,
        request: SessionCloneImportRequest,
    ) -> VibexResult<SessionCloneImportResult> {
        request.validate()?;
        let db_path = self.database_path().to_path_buf();
        let imported =
            tokio::task::spawn_blocking(move || import_bundle_blocking(&db_path, request))
                .await
                .map_err(|error| {
                    VibexError::process(
                        "session_clone_import_join_failed",
                        "session clone import worker task failed",
                    )
                    .with_diagnostic("error", error.to_string())
                })??;

        let conn = self.open_migrated()?;
        for (mapping, items) in &imported.sessions_with_items {
            self.publish_root_session_update(&conn, mapping.target_session.clone());
            for item in items {
                let _ = self.publish_timeline_item(item.clone());
            }
        }

        Ok(imported.result)
    }
}

struct BlockingImportOutcome {
    result: SessionCloneImportResult,
    sessions_with_items: Vec<(ImportedCloneSessionMapping, Vec<vibex_core::TimelineItem>)>,
}

fn export_bundle_blocking(
    db_path: &Path,
    request: SessionCloneExportRequest,
) -> VibexResult<SessionCloneBundle> {
    let mut conn = vibex_db::open_database(db_path)?;
    vibex_db::apply_migrations(&mut conn)?;

    let mut seen_ids = HashSet::new();
    let mut source_project_id = None;
    let mut source_workspace_root = None;
    let mut exported_sessions = Vec::with_capacity(request.session_ids.len());

    for session_id in &request.session_ids {
        if !seen_ids.insert(session_id.clone()) {
            continue;
        }
        let session = SessionRepository::get(&conn, session_id)?.ok_or_else(|| {
            VibexError::validation(
                "session_not_found",
                "Selected session for cloning was not found",
            )
            .with_diagnostic("sessionId", session_id.as_str())
        })?;
        if session.deleted_at_ms.is_some() {
            return Err(VibexError::validation(
                "session_not_found",
                "Deleted sessions cannot be cloned",
            )
            .with_diagnostic("sessionId", session_id.as_str()));
        }
        if session.transport != SessionTransport::Acp {
            return Err(VibexError::validation(
                "session_clone_terminal_transport_unsupported",
                "Terminal-transport sessions cannot be cloned across instances",
            )
            .with_diagnostic("sessionId", session_id.as_str()));
        }
        match &source_project_id {
            None => {
                source_project_id = Some(session.project_id.clone());
                source_workspace_root = Some(session.workspace_root.clone());
            }
            Some(expected_project_id) if expected_project_id != &session.project_id => {
                return Err(VibexError::validation(
                    "session_clone_cross_project_forbidden",
                    "Cross-instance cloning must stay within a single source project",
                )
                .with_diagnostic("expectedProjectId", expected_project_id.as_str())
                .with_diagnostic("actualProjectId", session.project_id.as_str()));
            }
            Some(_) => {}
        }

        let runtime_selection = resolve_session_runtime_selection_for_export(&conn, &session)?;
        let (provider_profile, provider_hint) =
            resolve_provider_hint_for_export(&conn, runtime_selection.as_ref())?;

        let raw_timeline = SessionCloneRepository::export_timeline_entries(
            &conn,
            &session.id,
            MAX_CLONE_TIMELINE_ITEMS_PER_SESSION,
        )?;
        let timeline_items = normalize_exported_timeline(raw_timeline);

        let (mut native_artifact, native_artifact_omitted) = if request.include_native_artifacts {
            export_session_native_artifact(&conn, db_path, &session, provider_profile.as_ref())
        } else {
            (None, false)
        };
        if let (Some(inline_limit), Some(artifact)) =
            (request.max_inline_artifact_bytes, native_artifact.as_ref())
            && artifact.approx_byte_len() > inline_limit
        {
            native_artifact = Some(stage_exported_native_artifact(db_path, artifact)?);
        }

        let session_workspace_root = session.workspace_root.clone();
        exported_sessions.push(ExportedCloneSession {
            source_session_id: session.id,
            title: session.title,
            agent_id: session.agent_id,
            safety: session.safety,
            tools: session.tools,
            created_at_ms: session.created_at_ms,
            updated_at_ms: session.updated_at_ms,
            last_message_at_ms: session.last_message_at_ms,
            archived_at_ms: session.archived_at_ms,
            runtime_selection,
            provider_hint,
            timeline_items,
            native_artifact,
            native_artifact_omitted,
            source_workspace_root: Some(session_workspace_root),
        });
    }

    let source_project_id = source_project_id.ok_or_else(|| {
        VibexError::validation(
            "session_clone_empty_selection",
            "At least one session must be selected for cloning",
        )
    })?;
    let source_workspace_root = source_workspace_root.unwrap_or_default();

    Ok(SessionCloneBundle {
        source_project_id,
        source_workspace_root,
        sessions: exported_sessions,
    })
}

fn resolve_target_workspace_dir(raw: &str, home_dir: Option<&Path>) -> VibexResult<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(VibexError::validation(
            "workspace_root_missing",
            "target workspace directory must not be empty",
        ));
    }
    if let Some(home) = home_dir {
        if trimmed == "~" {
            return Ok(home.to_path_buf());
        }
        if let Some(rest) = trimmed
            .strip_prefix("~/")
            .or_else(|| trimmed.strip_prefix("~\\"))
        {
            let mut resolved = home.to_path_buf();
            for segment in rest
                .split(['/', '\\'])
                .filter(|seg| !seg.is_empty() && *seg != ".")
            {
                resolved.push(segment);
            }
            return Ok(resolved);
        }
    }
    Ok(PathBuf::from(trimmed))
}

fn import_bundle_blocking(
    db_path: &Path,
    request: SessionCloneImportRequest,
) -> VibexResult<BlockingImportOutcome> {
    let mut conn = vibex_db::open_database(db_path)?;
    vibex_db::apply_migrations(&mut conn)?;

    let target_dir =
        resolve_target_workspace_dir(&request.target_workspace_root, dirs::home_dir().as_deref())?;
    if !target_dir.exists() {
        fs::create_dir_all(&target_dir).map_err(|error| {
            VibexError::storage(
                "session_clone_target_workspace_create_failed",
                format!(
                    "Failed to create target workspace directory on target instance ({}): {error}",
                    target_dir.display()
                ),
            )
            .with_diagnostic("path", target_dir.display().to_string())
            .with_diagnostic("error", error.to_string())
        })?;
    } else if !target_dir.is_dir() {
        return Err(VibexError::validation(
            "workspace_root_not_directory",
            "workspace root must be a directory",
        )
        .with_diagnostic("path", target_dir.display().to_string()));
    }
    let target_dir = target_dir.canonicalize().unwrap_or(target_dir);
    let (project, workspace) =
        WorkspaceRepository::ensure(&conn, &target_dir, request.workspace_mode)?;
    let target_workspace_root = workspace.root_path.clone();
    let bundle_source_root = request.source_workspace_root.trim().to_string();
    let rewrite_prose = request.rewrite_prose;
    let base_root_map = request.root_map.clone().unwrap_or_default();

    let mut imported_sessions = Vec::with_capacity(request.sessions.len());
    let mut sessions_with_items = Vec::with_capacity(request.sessions.len());

    for entry in request.sessions {
        let exported = entry.session;
        let new_session_id = VibexSessionId::new();
        let now = unix_timestamp_ms();
        let title = normalize_agent_session_title(&exported.title)
            .unwrap_or_else(|| format!("{} session", exported.agent_id.as_str()));

        let normalized_selection = normalize_mapped_selection_for_target(
            &conn,
            &exported.agent_id,
            entry.mapped_runtime_selection,
        )?;

        let target_profile = normalized_selection
            .as_ref()
            .and_then(|sel| sel.auth_source.provider_profile_id())
            .and_then(|profile_id| {
                ProviderProfileRepository::get(&conn, profile_id)
                    .ok()
                    .flatten()
            });

        // Each session is rewritten against its own source root (worktree
        // sessions differ from the bundle root) plus every root of the map.
        let session_source_root = exported
            .source_workspace_root
            .as_deref()
            .map(str::trim)
            .filter(|root| !root.is_empty())
            .unwrap_or(bundle_source_root.as_str())
            .to_string();
        let rewriter = session_root_rewriter(
            &base_root_map,
            &session_source_root,
            &bundle_source_root,
            &target_workspace_root,
        );
        let mut timeline_items = normalize_exported_timeline(exported.timeline_items);
        rewrite_cloned_timeline(&mut timeline_items, &rewriter, rewrite_prose);
        let max_sequence = timeline_items.len() as i64;

        let resolved_artifact = match exported.native_artifact.as_ref() {
            Some(NativeSessionCloneArtifact::StagedRef {
                transfer_id,
                total_chunks,
                ..
            }) => match resolve_staged_native_artifact(db_path, transfer_id, *total_chunks) {
                Ok(artifact) => Some(artifact),
                Err(error) => {
                    tracing::warn!(
                        session_id = new_session_id.as_str(),
                        agent_id = exported.agent_id.as_str(),
                        error_code = error.code.as_str(),
                        "staged native session artifact resolution failed; session will fall back to ContextBridgeService"
                    );
                    None
                }
            },
            other => other.cloned(),
        };

        let seeded_binding = if let Some(artifact) = resolved_artifact.as_ref() {
            match import_native_session_artifact(
                db_path,
                &exported.agent_id,
                artifact,
                &NativeImportPaths {
                    source_workspace_root: &session_source_root,
                    target_workspace_root: &target_workspace_root,
                    rewriter: &rewriter,
                    rewrite_prose,
                },
                target_profile.as_ref(),
            ) {
                Ok(Some(new_native_session_id)) => build_seeded_clone_binding(
                    &conn,
                    &new_session_id,
                    &exported.agent_id,
                    normalized_selection.as_ref(),
                    new_native_session_id,
                    max_sequence,
                    now,
                )?,
                Ok(None) => None,
                Err(error) => {
                    tracing::warn!(
                        session_id = new_session_id.as_str(),
                        agent_id = exported.agent_id.as_str(),
                        error_code = error.code.as_str(),
                        "native session artifact import failed; session will fall back to ContextBridgeService"
                    );
                    None
                }
            }
        } else {
            None
        };

        let native_state_restorable = seeded_binding.is_some();
        let created_at_ms = if exported.created_at_ms > 0 {
            exported.created_at_ms
        } else {
            now
        };
        let updated_at_ms = if exported.updated_at_ms > 0 {
            exported.updated_at_ms
        } else {
            now
        };
        let last_message_at_ms = if exported.last_message_at_ms > 0 {
            exported.last_message_at_ms
        } else {
            updated_at_ms
        };

        let target_session = AgentSession {
            id: new_session_id,
            title,
            project_id: project.id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: target_workspace_root.clone(),
            workspace_mode: workspace.mode,
            agent_id: exported.agent_id,
            transport: SessionTransport::Acp,
            terminal: None,
            tools: exported.tools,
            state: AgentSessionState::Idle,
            safety: exported.safety,
            created_at_ms,
            updated_at_ms,
            last_message_at_ms,
            archived_at_ms: exported.archived_at_ms,
            deleted_at_ms: None,
        };

        let inserted_items = SessionCloneRepository::insert_cloned_session(
            &mut conn,
            &target_session,
            &timeline_items,
            normalized_selection.as_ref(),
            seeded_binding.as_ref(),
        )?;

        let mapping = ImportedCloneSessionMapping {
            source_session_id: exported.source_session_id,
            target_session,
            mapped_runtime_selection: normalized_selection,
            native_state_restorable,
        };
        imported_sessions.push(mapping.clone());
        sessions_with_items.push((mapping, inserted_items));
    }

    Ok(BlockingImportOutcome {
        result: SessionCloneImportResult {
            target_project_id: project.id,
            target_workspace_id: workspace.id,
            target_workspace_root,
            imported_sessions,
        },
        sessions_with_items,
    })
}

/// Builds the rewrite map for one imported session: every pair of the
/// request's root map, then the session's own source root and the bundle
/// root mapped to the target workspace when no root pair of the map covers
/// them. The home fallback does not count as covering a root: it must never
/// shadow the explicit target workspace mapping.
fn session_root_rewriter(
    base: &PathRewriteMap,
    session_source_root: &str,
    bundle_source_root: &str,
    target_workspace_root: &str,
) -> PathRewriter {
    let mut map = base.clone();
    for source in [session_source_root, bundle_source_root] {
        let covered_by_root = PathRewriteMap {
            source_home: None,
            target_home: None,
            ..map.clone()
        }
        .rewrite_path(source)
        .is_some();
        if !source.is_empty() && !covered_by_root {
            map.push_pair(source, target_workspace_root);
        }
    }
    map.compile()
}

fn resolve_session_runtime_selection_for_export(
    conn: &Connection,
    session: &AgentSession,
) -> VibexResult<Option<SessionRuntimeSelection>> {
    if let Some(state) = AgentSessionRuntimeRepository::get_runtime_state(conn, &session.id)? {
        if let Some(effective) = state.effective_runtime_selection {
            return Ok(Some(effective));
        }
        if let Some(desired) = state.desired_runtime_selection {
            return Ok(Some(desired));
        }
    }
    SessionCloneRepository::get_runtime_hint(conn, &session.id)
}

fn resolve_provider_hint_for_export(
    conn: &Connection,
    selection: Option<&SessionRuntimeSelection>,
) -> VibexResult<(Option<ProviderProfile>, Option<CloneProviderProfileHint>)> {
    let Some(profile_id) = selection.and_then(|sel| sel.auth_source.provider_profile_id()) else {
        return Ok((None, None));
    };
    let Some(profile) = ProviderProfileRepository::get(conn, profile_id)? else {
        return Ok((None, None));
    };
    let model_provider = ModelProviderProfileRepository::get_by_legacy_profile(conn, profile_id)?;

    let (display_name, base_url, protocol, configured_models) = if let Some(shared) = model_provider
    {
        let first_endpoint = shared.endpoints.first();
        let base_url = first_endpoint
            .map(|ep| ep.url.clone())
            .or_else(|| profile.base_url.clone());
        let protocol = first_endpoint.and_then(|ep| ep.wire_protocol_id.clone());
        let mut models: Vec<String> = shared
            .configured_models
            .iter()
            .filter(|m| m.enabled)
            .map(|m| m.id.clone())
            .collect();
        for legacy_model in &profile.configured_models {
            if legacy_model.enabled && !models.contains(&legacy_model.id) {
                models.push(legacy_model.id.clone());
            }
        }
        (shared.display_name, base_url, protocol, models)
    } else {
        let models = profile
            .configured_models
            .iter()
            .filter(|m| m.enabled)
            .map(|m| m.id.clone())
            .collect();
        (
            profile.display_name.clone(),
            profile.base_url.clone(),
            None,
            models,
        )
    };

    let hint = CloneProviderProfileHint {
        provider_profile_id: profile.id.clone(),
        display_name,
        base_url,
        protocol,
        configured_models,
    };
    Ok((Some(profile), Some(hint)))
}

fn normalize_mapped_selection_for_target(
    conn: &Connection,
    session_agent_id: &AgentId,
    selection: Option<SessionRuntimeSelection>,
) -> VibexResult<Option<SessionRuntimeSelection>> {
    let Some(mut selection) = selection else {
        return Ok(None);
    };
    match &selection.auth_source {
        RuntimeAuthSource::AgentAccount { .. } => {
            let context = AgentAuthContextRepository::ensure_default(conn, &selection.agent_id)?;
            selection.auth_source = RuntimeAuthSource::agent_account(context.id);
            Ok(Some(selection))
        }
        RuntimeAuthSource::ProviderProfile {
            provider_profile_id,
        } => {
            if ProviderProfileRepository::get(conn, provider_profile_id)?.is_some() {
                Ok(Some(selection))
            } else {
                // If the caller supplied a ModelProviderProfile ID by mistake or
                // the profile was not cloned, try resolving a matching legacy
                // binding for this Agent before dropping the hint.
                if let Some(resolved_id) = find_legacy_profile_for_model_provider_id(
                    conn,
                    session_agent_id,
                    provider_profile_id.as_str(),
                )? {
                    selection.auth_source = RuntimeAuthSource::provider_profile(resolved_id);
                    Ok(Some(selection))
                } else {
                    Ok(None)
                }
            }
        }
        RuntimeAuthSource::ModelRoute { model_route_id } => {
            if vibex_db::ModelRouteRepository::get(conn, model_route_id)?.is_some() {
                Ok(Some(selection))
            } else {
                Ok(None)
            }
        }
    }
}

fn find_legacy_profile_for_model_provider_id(
    conn: &Connection,
    agent_id: &AgentId,
    candidate_id: &str,
) -> VibexResult<Option<ProviderProfileId>> {
    let raw: Option<String> = conn
        .query_row(
            "
            SELECT legacy_provider_profile_id
            FROM agent_model_provider_bindings
            WHERE agent_id = ?1
              AND model_provider_profile_id = ?2
              AND deleted_at_ms IS NULL
              AND legacy_provider_profile_id IS NOT NULL
            LIMIT 1
            ",
            params![agent_id.as_str(), candidate_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| {
            VibexError::storage(
                "session_clone_binding_lookup_failed",
                "failed to resolve agent model provider binding for cloned session",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    raw.map(ProviderProfileId::parse).transpose()
}

fn build_seeded_clone_binding(
    conn: &Connection,
    session_id: &VibexSessionId,
    agent_id: &AgentId,
    mapped_selection: Option<&SessionRuntimeSelection>,
    native_session_id: String,
    max_sequence: i64,
    now_ms: i64,
) -> VibexResult<Option<RuntimeBinding>> {
    let (auth_source, auth_source_revision) = match mapped_selection {
        Some(selection) if selection.agent_id == *agent_id => {
            match resolve_auth_source_revision(conn, &selection.auth_source)? {
                Some(rev) => (selection.auth_source.clone(), rev),
                None => return Ok(None),
            }
        }
        _ => {
            let context = AgentAuthContextRepository::ensure_default(conn, agent_id)?;
            let rev = context.revision.max(0);
            (RuntimeAuthSource::agent_account(context.id), rev)
        }
    };

    Ok(Some(RuntimeBinding {
        binding_id: RuntimeBindingId::new(),
        session_id: session_id.clone(),
        agent_id: agent_id.clone(),
        transport_kind: TransportKind::Acp,
        auth_source,
        auth_source_revision,
        adapter_id: default_acp_adapter_id(agent_id),
        adapter_version: "cloned".to_string(),
        adapter_compatibility_identity: format!("{}:cloned", agent_id.as_str()),
        native_session_id: Some(native_session_id),
        native_state_home_id: NativeStateHomeId::new(),
        provider_resume_identity: Some(CLONED_SESSION_RESUME_IDENTITY.to_string()),
        process_spawn_fingerprint: "cloned".to_string(),
        session_runtime_config_state: SessionRuntimeConfigState::default(),
        capability_snapshot: None,
        restore_compatibility_key: None,
        last_context_sequence: max_sequence.max(0),
        last_summary_sequence: 0,
        context_bridge_version: crate::CONTEXT_BRIDGE_VERSION,
        activation_generation: 0,
        binding_state: BindingState::Inactive,
        created_by_switch_id: None,
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    }))
}

fn resolve_auth_source_revision(
    conn: &Connection,
    auth_source: &RuntimeAuthSource,
) -> VibexResult<Option<i64>> {
    match auth_source {
        RuntimeAuthSource::ProviderProfile {
            provider_profile_id,
        } => Ok(ProviderProfileRepository::get(conn, provider_profile_id)?
            .map(|profile| profile.updated_at_ms.max(0))),
        RuntimeAuthSource::AgentAccount { auth_context_id } => Ok(
            AgentAuthContextRepository::get_by_id(conn, auth_context_id)?
                .map(|ctx| ctx.revision.max(0)),
        ),
        RuntimeAuthSource::ModelRoute { model_route_id } => {
            Ok(vibex_db::ModelRouteRepository::get(conn, model_route_id)?
                .map(|route| route.revision.max(0)))
        }
    }
}

fn normalize_exported_timeline(entries: Vec<ClonedTimelineEntry>) -> Vec<ClonedTimelineEntry> {
    entries
        .into_iter()
        .filter_map(|mut entry| {
            match &mut entry.payload {
                // Ephemeral streaming deltas are superseded by settled messages;
                // drop any stray trailing delta so the cloned timeline is clean.
                TimelinePayload::AgentMessageDelta(_) => return None,
                TimelinePayload::AgentMessage(msg) => {
                    msg.is_final = true;
                }
                TimelinePayload::Reasoning(reasoning) => {
                    reasoning.is_final = true;
                }
                TimelinePayload::ToolCall(call) => {
                    if matches!(
                        call.status,
                        ToolCallStatus::Started | ToolCallStatus::Progress
                    ) {
                        call.status = ToolCallStatus::Failed;
                    }
                }
                _ => {}
            }
            Some(entry)
        })
        .collect()
}

pub(crate) enum NativeArtifactExport {
    Exported(NativeSessionCloneArtifact),
    OmittedTooLarge,
    Missing,
}

impl NativeArtifactExport {
    fn from_option(value: Option<NativeSessionCloneArtifact>) -> Self {
        match value {
            Some(artifact) => Self::Exported(artifact),
            None => Self::Missing,
        }
    }
}

fn export_session_native_artifact(
    conn: &Connection,
    db_path: &Path,
    session: &AgentSession,
    provider_profile: Option<&ProviderProfile>,
) -> (Option<NativeSessionCloneArtifact>, bool) {
    let Ok(bindings) = RuntimeBindingRepository::list_by_session(conn, &session.id) else {
        return (None, false);
    };
    let latest_native_id = select_latest_native_session_id(&bindings, &session.agent_id);
    let Some(native_session_id) = latest_native_id else {
        return (None, false);
    };

    let workspace_root = Path::new(&session.workspace_root);
    let exported = match session.agent_id.as_str() {
        CLAUDE_AGENT_ID => export_claude_transcript(&native_session_id, provider_profile),
        CODEX_AGENT_ID => export_codex_rollout(
            db_path,
            &session.id,
            &native_session_id,
            workspace_root,
            provider_profile,
        ),
        OPENCODE_AGENT_ID => {
            NativeArtifactExport::from_option(export_opencode_session(&native_session_id))
        }
        ANTIGRAVITY_AGENT_ID => export_antigravity_conversation(
            db_path,
            &native_session_id,
            workspace_root,
            provider_profile,
        ),
        other => crate::session_clone_agents::export_extended_agent_artifact(
            db_path,
            other,
            &native_session_id,
            workspace_root,
            provider_profile,
        ),
    };

    match exported {
        NativeArtifactExport::Exported(artifact)
            if artifact.approx_byte_len() <= MAX_NATIVE_ARTIFACT_BYTES_PER_SESSION =>
        {
            (Some(artifact), false)
        }
        NativeArtifactExport::Exported(_) | NativeArtifactExport::OmittedTooLarge => (None, true),
        NativeArtifactExport::Missing => (None, false),
    }
}

fn select_latest_native_session_id(
    bindings: &[RuntimeBinding],
    agent_id: &AgentId,
) -> Option<String> {
    bindings
        .iter()
        .filter(|binding| {
            binding.agent_id == *agent_id
                && binding.transport_kind == TransportKind::Acp
                && binding
                    .native_session_id
                    .as_deref()
                    .is_some_and(|id| !id.trim().is_empty())
        })
        .max_by(|left, right| {
            let left_active = matches!(
                left.binding_state,
                BindingState::Current | BindingState::Preparing
            );
            let right_active = matches!(
                right.binding_state,
                BindingState::Current | BindingState::Preparing
            );
            left_active
                .cmp(&right_active)
                .then(left.last_context_sequence.cmp(&right.last_context_sequence))
                .then(left.updated_at_ms.cmp(&right.updated_at_ms))
        })
        .and_then(|binding| binding.native_session_id.clone())
}

pub(crate) fn is_safe_native_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && !value.contains("..")
        && !value.contains(['/', '\\', ':', '\0'])
}

pub(crate) fn profile_literal_env(profile: Option<&ProviderProfile>, key: &str) -> Option<PathBuf> {
    let profile = profile?;
    let raw = profile
        .provider_options
        .entries
        .iter()
        .find(|entry| entry.key == "acp_config_json")
        .and_then(|entry| serde_json::from_str::<Value>(&entry.value).ok())?;
    raw.get("env")?
        .as_array()?
        .iter()
        .find(|item| item.get("key").and_then(Value::as_str) == Some(key))
        .and_then(|item| item.get("value").and_then(Value::as_str))
        .map(str::trim)
        .filter(|val| !val.is_empty())
        .map(PathBuf::from)
}

fn claude_home_candidates(profile: Option<&ProviderProfile>) -> Vec<PathBuf> {
    let mut homes = Vec::new();
    if let Some(from_profile) = profile_literal_env(profile, "CLAUDE_CONFIG_DIR") {
        homes.push(from_profile);
    }
    if let Some(env_dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(env_dir);
        if !homes.contains(&path) {
            homes.push(path);
        }
    }
    if let Some(home) = dirs::home_dir() {
        let default_dir = home.join(".claude");
        if !homes.contains(&default_dir) {
            homes.push(default_dir);
        }
    }
    homes
}

fn claude_project_slug(workspace_root: &str) -> String {
    let trimmed = workspace_root.trim();
    let mut slug = String::with_capacity(trimmed.len().max(1));
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' {
            slug.push(ch);
        } else {
            slug.push('-');
        }
    }
    if slug.is_empty() {
        "-workspace".to_string()
    } else {
        slug
    }
}

fn export_claude_transcript(
    native_session_id: &str,
    profile: Option<&ProviderProfile>,
) -> NativeArtifactExport {
    if !is_safe_native_id(native_session_id) {
        return NativeArtifactExport::Missing;
    }
    let file_name = format!("{native_session_id}.jsonl");
    for home in claude_home_candidates(profile) {
        let Ok(projects) = fs::read_dir(home.join("projects")) else {
            continue;
        };
        for entry in projects.flatten() {
            let candidate = entry.path().join(&file_name);
            match read_non_symlink_regular_file_utf8_bounded(
                &candidate,
                MAX_NATIVE_ARTIFACT_BYTES_PER_SESSION,
            ) {
                Ok(jsonl_utf8) => {
                    if !jsonl_utf8.trim().is_empty() {
                        return NativeArtifactExport::Exported(
                            NativeSessionCloneArtifact::ClaudeTranscript { jsonl_utf8 },
                        );
                    }
                }
                Err(BoundedFileReadError::TooLarge) => {
                    return NativeArtifactExport::OmittedTooLarge;
                }
                Err(BoundedFileReadError::Io) => {}
            }
        }
    }
    NativeArtifactExport::Missing
}

fn codex_home_candidates_for_export(
    db_path: &Path,
    session_id: &VibexSessionId,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> Vec<PathBuf> {
    let mut homes = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !homes.contains(&path) {
            homes.push(path);
        }
    };

    if let Some(runtime_parent) = db_path.parent() {
        let runtime_dir = runtime_parent.join("runtime");
        if let Some(profile) = profile {
            push_unique(
                runtime_dir
                    .join("codex-profiles")
                    .join(profile.id.as_str())
                    .join(workspace_projection_key(workspace_root)),
            );
            if let Ok(entries) =
                fs::read_dir(runtime_dir.join("codex-profiles").join(profile.id.as_str()))
            {
                for entry in entries.flatten() {
                    if entry.path().is_dir() {
                        push_unique(entry.path());
                    }
                }
            }
            push_unique(
                runtime_dir
                    .join("codex-runtime-homes")
                    .join(session_id.as_str())
                    .join(profile.id.as_str()),
            );
        }
    }
    if let Some(from_profile) = profile_literal_env(profile, "CODEX_HOME") {
        push_unique(from_profile);
    }
    if let Some(env_dir) = std::env::var_os("CODEX_HOME").filter(|v| !v.is_empty()) {
        push_unique(PathBuf::from(env_dir));
    }
    if let Some(home) = dirs::home_dir() {
        push_unique(home.join(".codex"));
    }
    homes
}

fn find_codex_rollout_in_home(
    codex_home: &Path,
    native_session_id: &str,
) -> Option<(PathBuf, String)> {
    let sessions_root = codex_home.join("sessions");
    let mut stack = vec![(sessions_root.clone(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > 6 {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push((path, depth + 1));
            } else if path.is_file()
                && path.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
            {
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if name.starts_with("rollout-") && name.contains(native_session_id) {
                    let rel_dir = path
                        .parent()
                        .and_then(|parent| parent.strip_prefix(&sessions_root).ok())
                        .map(|rel| {
                            rel.components()
                                .filter_map(|c| c.as_os_str().to_str())
                                .collect::<Vec<_>>()
                                .join("/")
                        })
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "cloned".to_string());
                    return Some((path, rel_dir));
                }
            }
        }
    }
    None
}

fn lookup_codex_thread_title(codex_home: &Path, native_session_id: &str) -> Option<String> {
    let index_path = codex_home.join("session_index.jsonl");
    let content =
        read_non_symlink_regular_file_utf8_bounded(&index_path, MAX_CODEX_SESSION_INDEX_BYTES)
            .ok()?;
    let mut found = None;
    for line in content.lines() {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if val.get("id").and_then(Value::as_str) == Some(native_session_id)
            && let Some(title) = val.get("thread_name").and_then(Value::as_str)
            && !title.trim().is_empty()
        {
            found = Some(title.to_string());
        }
    }
    found
}

fn export_codex_rollout(
    db_path: &Path,
    session_id: &VibexSessionId,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> NativeArtifactExport {
    if !is_safe_native_id(native_session_id) {
        return NativeArtifactExport::Missing;
    }
    for home in codex_home_candidates_for_export(db_path, session_id, workspace_root, profile) {
        let Some((rollout_path, relative_date_dir)) =
            find_codex_rollout_in_home(&home, native_session_id)
        else {
            continue;
        };
        let rollout_jsonl_utf8 = match read_non_symlink_regular_file_utf8_bounded(
            &rollout_path,
            MAX_NATIVE_ARTIFACT_BYTES_PER_SESSION,
        ) {
            Ok(content) => content,
            Err(BoundedFileReadError::TooLarge) => return NativeArtifactExport::OmittedTooLarge,
            Err(BoundedFileReadError::Io) => continue,
        };
        if rollout_jsonl_utf8.trim().is_empty() {
            continue;
        }
        let thread_title = lookup_codex_thread_title(&home, native_session_id);
        return NativeArtifactExport::Exported(NativeSessionCloneArtifact::CodexRollout {
            relative_date_dir,
            rollout_jsonl_utf8,
            thread_title,
        });
    }
    NativeArtifactExport::Missing
}

fn opencode_database_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("OPENCODE_DATA_DIR").filter(|v| !v.is_empty()) {
        let root = PathBuf::from(dir);
        return Some(if root.is_file() {
            root
        } else {
            root.join("opencode.db")
        });
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("opencode").join("opencode.db"));
    }
    dirs::home_dir().map(|home| {
        home.join(".local")
            .join("share")
            .join("opencode")
            .join("opencode.db")
    })
}

fn export_opencode_session(native_session_id: &str) -> Option<NativeSessionCloneArtifact> {
    if !is_safe_native_id(native_session_id) {
        return None;
    }
    let db_path = opencode_database_path()?;
    if !db_path.is_file() {
        return None;
    }
    let conn = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(2));

    let session_row: Option<(String, String, String, i64, i64)> = conn
        .query_row(
            "SELECT COALESCE(slug, ''), COALESCE(title, ''), COALESCE(version, '1'), time_created, time_updated
             FROM session WHERE id = ?1 LIMIT 1",
            params![native_session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .optional()
        .ok()
        .flatten()
        .or_else(|| {
            conn.query_row(
                "SELECT '', COALESCE(title, ''), '1', time_created, time_updated
                 FROM session WHERE id = ?1 LIMIT 1",
                params![native_session_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            )
            .optional()
            .ok()
            .flatten()
        });
    let (slug, title, version, time_created, time_updated) = session_row?;

    let has_message_updated = table_has_column(&conn, "message", "time_updated");
    let msg_sql = if has_message_updated {
        "SELECT id, time_created, time_updated, data FROM message WHERE session_id = ?1 ORDER BY time_created ASC, id ASC"
    } else {
        "SELECT id, time_created, time_created, data FROM message WHERE session_id = ?1 ORDER BY time_created ASC, id ASC"
    };
    let mut msg_stmt = conn.prepare(msg_sql).ok()?;
    let raw_msgs: Vec<(String, i64, i64, String)> = msg_stmt
        .query_map(params![native_session_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()?;

    let has_part_updated = table_has_column(&conn, "part", "time_updated");
    let part_sql = if has_part_updated {
        "SELECT id, time_created, time_updated, data FROM part WHERE session_id = ?1 AND message_id = ?2 ORDER BY time_created ASC, id ASC"
    } else {
        "SELECT id, time_created, time_created, data FROM part WHERE session_id = ?1 AND message_id = ?2 ORDER BY time_created ASC, id ASC"
    };
    let mut part_stmt = conn.prepare(part_sql).ok()?;

    let mut messages = Vec::with_capacity(raw_msgs.len());
    for (msg_id, m_created, m_updated, m_data) in raw_msgs {
        let parts: Vec<OpenCodeClonedPart> = part_stmt
            .query_map(params![native_session_id, msg_id], |row| {
                Ok(OpenCodeClonedPart {
                    id: row.get(0)?,
                    time_created: row.get(1)?,
                    time_updated: row.get(2)?,
                    data_json: row.get(3)?,
                })
            })
            .ok()?
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        messages.push(OpenCodeClonedMessage {
            id: msg_id,
            time_created: m_created,
            time_updated: m_updated,
            data_json: m_data,
            parts,
        });
    }

    Some(NativeSessionCloneArtifact::OpenCodeSession {
        slug,
        title,
        version,
        time_created,
        time_updated,
        messages,
    })
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> bool {
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({table})")) else {
        return false;
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
        return false;
    };
    rows.flatten().any(|col| col == column)
}

pub(crate) fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
        params![table],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

pub(crate) struct TempFileCleanup(pub(crate) PathBuf);

impl Drop for TempFileCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let mut wal = self.0.as_os_str().to_os_string();
        wal.push("-wal");
        let _ = fs::remove_file(PathBuf::from(wal));
        let mut shm = self.0.as_os_str().to_os_string();
        shm.push("-shm");
        let _ = fs::remove_file(PathBuf::from(shm));
    }
}

pub(crate) fn expand_leading_tilde(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "~" {
        return dirs::home_dir();
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        return dirs::home_dir().map(|home| home.join(rest));
    }
    Some(PathBuf::from(trimmed))
}

fn antigravity_home_candidates(
    db_path: &Path,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
    include_projection_siblings: bool,
) -> Vec<PathBuf> {
    crate::session_clone_agents::private_home_candidates(
        db_path,
        workspace_root,
        profile,
        GEMINI_HOME_ENV_VAR,
        &[DEFAULT_GEMINI_HOME_DIR_NAME],
        include_projection_siblings,
    )
}

fn antigravity_conversations_dir(gemini_home: &Path) -> PathBuf {
    let cli_dir = gemini_home.join(ANTIGRAVITY_CLI_DIR_NAME);
    if cli_dir.is_dir() {
        return cli_dir.join(ANTIGRAVITY_CONVERSATIONS_DIR_NAME);
    }
    gemini_home
        .join(ANTIGRAVITY_ACP_DIR_NAME)
        .join(ANTIGRAVITY_CONVERSATIONS_DIR_NAME)
}

fn antigravity_source_conversations_dirs(gemini_home: &Path) -> [PathBuf; 2] {
    [
        gemini_home
            .join(ANTIGRAVITY_CLI_DIR_NAME)
            .join(ANTIGRAVITY_CONVERSATIONS_DIR_NAME),
        gemini_home
            .join(ANTIGRAVITY_ACP_DIR_NAME)
            .join(ANTIGRAVITY_CONVERSATIONS_DIR_NAME),
    ]
}

fn open_antigravity_source_connection(db_path: &Path) -> Option<Connection> {
    let try_open = |flags: OpenFlags| -> Option<Connection> {
        let conn = Connection::open_with_flags(db_path, flags).ok()?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
        conn.query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |_| Ok(()))
            .optional()
            .ok()?;
        Some(conn)
    };
    try_open(OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .or_else(|| try_open(OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX))
}

fn export_antigravity_conversation(
    db_path: &Path,
    native_session_id: &str,
    workspace_root: &Path,
    profile: Option<&ProviderProfile>,
) -> NativeArtifactExport {
    if !is_safe_native_id(native_session_id) {
        return NativeArtifactExport::Missing;
    }
    let scratch_dir = db_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    for gemini_home in antigravity_home_candidates(db_path, workspace_root, profile, true) {
        match export_antigravity_conversation_from_home(
            &scratch_dir,
            &gemini_home,
            native_session_id,
        ) {
            NativeArtifactExport::Missing => continue,
            other => return other,
        }
    }
    NativeArtifactExport::Missing
}

fn export_antigravity_conversation_from_home(
    scratch_dir: &Path,
    gemini_home: &Path,
    native_session_id: &str,
) -> NativeArtifactExport {
    let Some((conversations_dir, source_db_path)) =
        antigravity_source_conversations_dirs(gemini_home)
            .into_iter()
            .find_map(|dir| {
                let db_path = dir.join(format!("{native_session_id}.db"));
                db_path.is_file().then_some((dir, db_path))
            })
    else {
        return NativeArtifactExport::Missing;
    };

    let Some(src_conn) = open_antigravity_source_connection(&source_db_path) else {
        return NativeArtifactExport::Missing;
    };
    if !table_exists(&src_conn, "steps") {
        return NativeArtifactExport::Missing;
    }
    let Ok(step_count) =
        src_conn.query_row("SELECT COUNT(*) FROM steps", [], |row| row.get::<_, i64>(0))
    else {
        return NativeArtifactExport::Missing;
    };
    if step_count <= 0 {
        return NativeArtifactExport::Missing;
    }

    let _ = fs::create_dir_all(scratch_dir);
    let snapshot_path =
        scratch_dir.join(format!(".agy-clone-export-{}.db", Uuid::new_v4().simple()));
    let _cleanup = TempFileCleanup(snapshot_path.clone());
    let Some(snapshot_path_str) = snapshot_path.to_str() else {
        return NativeArtifactExport::Missing;
    };

    // Use SQLite `VACUUM INTO` so live WAL-mode conversation databases produce
    // a consistent, self-contained rollback-journal snapshot without touching
    // the source file.
    if src_conn
        .execute("VACUUM INTO ?1", params![snapshot_path_str])
        .is_err()
    {
        return NativeArtifactExport::Missing;
    }
    drop(src_conn);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&snapshot_path, fs::Permissions::from_mode(0o600));
    }

    // Prune `gen_metadata` (ephemeral rendered-prompt debug dumps that can hold
    // multi-megabyte embedded media) and reclaim pages before compressing.
    {
        let Ok(snap_conn) = Connection::open_with_flags(
            &snapshot_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            return NativeArtifactExport::Missing;
        };
        let _ = snap_conn.busy_timeout(std::time::Duration::from_secs(3));
        if table_exists(&snap_conn, "gen_metadata") {
            let deleted = snap_conn
                .execute("DELETE FROM gen_metadata", [])
                .unwrap_or(0);
            if deleted > 0 && snap_conn.execute_batch("VACUUM;").is_err() {
                return NativeArtifactExport::Missing;
            }
        }
    }

    let raw_bytes = match read_non_symlink_regular_file_bytes_bounded(
        &snapshot_path,
        MAX_ANTIGRAVITY_DECOMPRESSED_DB_BYTES,
    ) {
        Ok(bytes) => bytes,
        Err(BoundedFileReadError::TooLarge) => return NativeArtifactExport::OmittedTooLarge,
        Err(BoundedFileReadError::Io) => return NativeArtifactExport::Missing,
    };
    if raw_bytes.len() < SQLITE_HEADER_MAGIC.len()
        || &raw_bytes[..SQLITE_HEADER_MAGIC.len()] != SQLITE_HEADER_MAGIC
    {
        return NativeArtifactExport::Missing;
    }

    let Some(compressed) = compress_zstd_long(&raw_bytes) else {
        return NativeArtifactExport::Missing;
    };
    let sqlite_zstd_base64 = base64::engine::general_purpose::STANDARD.encode(&compressed);

    let sidecar_meta_path = conversations_dir.join(format!("{native_session_id}.meta"));
    let sidecar_meta_json = read_non_symlink_regular_file_utf8_bounded(
        &sidecar_meta_path,
        MAX_ANTIGRAVITY_SIDECAR_META_BYTES,
    )
    .ok()
    .filter(|raw| {
        serde_json::from_str::<Value>(raw)
            .map(|val| val.is_object())
            .unwrap_or(false)
    });

    NativeArtifactExport::Exported(NativeSessionCloneArtifact::AntigravityConversation {
        sqlite_zstd_base64,
        sidecar_meta_json,
    })
}

/// Single-root whole-path remap, kept for the importers that still take one
/// root pair (OpenCode, Antigravity, extended agents). It is a thin wrapper
/// over [`PathRewriteMap`], so Windows sources match case-insensitively and
/// separators follow the target style.
pub(crate) fn remap_workspace_path_string(
    raw: &str,
    source_workspace_root: &str,
    target_workspace_root: &str,
) -> String {
    PathRewriteMap::single(source_workspace_root, target_workspace_root)
        .rewrite_path(raw)
        .unwrap_or_else(|| raw.to_string())
}

/// Roots and rewrite settings for one native artifact import.
struct NativeImportPaths<'a> {
    /// The session's own source root (per-session, not the bundle's).
    source_workspace_root: &'a str,
    /// The target workspace the session is registered in.
    target_workspace_root: &'a str,
    /// Every project root mapped to its target root.
    rewriter: &'a PathRewriter,
    rewrite_prose: bool,
}

fn import_native_session_artifact(
    db_path: &Path,
    agent_id: &AgentId,
    artifact: &NativeSessionCloneArtifact,
    paths: &NativeImportPaths<'_>,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<Option<String>> {
    let source_workspace_root = paths.source_workspace_root;
    let target_workspace_root = paths.target_workspace_root;
    match (agent_id.as_str(), artifact) {
        (CLAUDE_AGENT_ID, NativeSessionCloneArtifact::ClaudeTranscript { jsonl_utf8 }) => {
            import_claude_transcript(jsonl_utf8, paths, target_profile).map(Some)
        }
        (
            CODEX_AGENT_ID,
            NativeSessionCloneArtifact::CodexRollout {
                relative_date_dir,
                rollout_jsonl_utf8,
                thread_title,
            },
        ) => import_codex_rollout(
            db_path,
            relative_date_dir,
            rollout_jsonl_utf8,
            thread_title.as_deref(),
            paths,
            target_profile,
        )
        .map(Some),
        (
            OPENCODE_AGENT_ID,
            NativeSessionCloneArtifact::OpenCodeSession {
                slug,
                title,
                version,
                time_created,
                time_updated,
                messages,
            },
        ) => import_opencode_session(
            slug,
            title,
            version,
            *time_created,
            *time_updated,
            messages,
            source_workspace_root,
            target_workspace_root,
        ),
        (
            ANTIGRAVITY_AGENT_ID,
            NativeSessionCloneArtifact::AntigravityConversation {
                sqlite_zstd_base64,
                sidecar_meta_json,
            },
        ) => import_antigravity_conversation(
            db_path,
            sqlite_zstd_base64,
            sidecar_meta_json.as_deref(),
            target_workspace_root,
            target_profile,
        )
        .map(Some),
        (
            expected_agent_id,
            NativeSessionCloneArtifact::AgentNativePayload {
                agent_id: artifact_agent_id,
                format_version,
                payload_zstd_base64,
            },
        ) => crate::session_clone_agents::import_extended_agent_artifact(
            db_path,
            expected_agent_id,
            artifact_agent_id,
            *format_version,
            payload_zstd_base64,
            source_workspace_root,
            target_workspace_root,
            target_profile,
        ),
        _ => Ok(None),
    }
}

fn import_claude_transcript(
    jsonl_utf8: &str,
    paths: &NativeImportPaths<'_>,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let target_workspace_root = paths.target_workspace_root;
    let claude_home = claude_home_candidates(target_profile)
        .into_iter()
        .next()
        .ok_or_else(|| {
            VibexError::storage(
                "session_clone_claude_home_unavailable",
                "Claude configuration directory could not be resolved on target instance",
            )
        })?;
    let new_session_id = Uuid::new_v4().to_string();
    let mut rewritten = String::with_capacity(jsonl_utf8.len() + 256);

    for line in jsonl_utf8.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(mut value) = serde_json::from_str::<Value>(trimmed) {
            if let Some(obj) = value.as_object_mut() {
                if obj.contains_key("sessionId") {
                    obj.insert(
                        "sessionId".to_string(),
                        Value::String(new_session_id.clone()),
                    );
                }
                rewrite_claude_record(obj, paths.rewriter, paths.rewrite_prose);
                if !obj.get("cwd").is_some_and(Value::is_string)
                    && matches!(
                        obj.get("type").and_then(Value::as_str),
                        Some("user" | "assistant" | "system")
                    )
                {
                    obj.insert(
                        "cwd".to_string(),
                        Value::String(target_workspace_root.to_string()),
                    );
                }
            }
            if let Ok(serialized) = serde_json::to_string(&value) {
                rewritten.push_str(&serialized);
                rewritten.push('\n');
                continue;
            }
        }
        rewritten.push_str(trimmed);
        rewritten.push('\n');
    }

    let project_dir = claude_home
        .join("projects")
        .join(claude_project_slug(target_workspace_root));
    ensure_private_dir(&project_dir)?;
    let target_file = project_dir.join(format!("{new_session_id}.jsonl"));
    write_private_file_atomic(&target_file, rewritten.as_bytes())?;
    Ok(new_session_id)
}

fn sanitize_relative_date_dir(relative_date_dir: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for segment in relative_date_dir.split(['/', '\\']) {
        let seg = segment.trim();
        if !seg.is_empty()
            && seg != "."
            && seg != ".."
            && seg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            out.push(seg);
        }
    }
    if out.as_os_str().is_empty() {
        out.push("cloned");
    }
    out
}

/// Rewrites every record of a Codex rollout for import: paths through the
/// root map, `session_meta.id` to the new id. `session_meta.cwd` is rewritten
/// like `turn_context.cwd` when the root map covers it (a worktree or a
/// subdirectory) and only falls back to the target workspace root when it is
/// unmapped or missing.
fn rewrite_codex_rollout_lines(
    rollout_jsonl_utf8: &str,
    new_session_id: &str,
    paths: &NativeImportPaths<'_>,
) -> String {
    let mut rewritten = String::with_capacity(rollout_jsonl_utf8.len() + 256);
    for line in rollout_jsonl_utf8.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(mut value) = serde_json::from_str::<Value>(trimmed) {
            let record_type = value
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if let Some(payload) = value.get_mut("payload").and_then(Value::as_object_mut) {
                let cwd_mapped = payload
                    .get("cwd")
                    .and_then(Value::as_str)
                    .is_some_and(|cwd| paths.rewriter.rewrite_path(cwd).is_some());
                rewrite_codex_payload(&record_type, payload, paths.rewriter, paths.rewrite_prose);
                if record_type == "session_meta" {
                    payload.insert("id".to_string(), Value::String(new_session_id.to_string()));
                    if !cwd_mapped {
                        payload.insert(
                            "cwd".to_string(),
                            Value::String(paths.target_workspace_root.to_string()),
                        );
                    }
                }
            }
            if let Ok(serialized) = serde_json::to_string(&value) {
                rewritten.push_str(&serialized);
                rewritten.push('\n');
                continue;
            }
        }
        rewritten.push_str(trimmed);
        rewritten.push('\n');
    }
    rewritten
}

fn import_codex_rollout(
    db_path: &Path,
    relative_date_dir: &str,
    rollout_jsonl_utf8: &str,
    thread_title: Option<&str>,
    paths: &NativeImportPaths<'_>,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let target_workspace_root = paths.target_workspace_root;
    let new_session_id = Uuid::new_v4().to_string();
    let rewritten = rewrite_codex_rollout_lines(rollout_jsonl_utf8, &new_session_id, paths);

    let mut target_homes = Vec::new();
    if let Some(profile) = target_profile
        && let Some(parent) = db_path.parent()
    {
        target_homes.push(
            parent
                .join("runtime")
                .join("codex-profiles")
                .join(profile.id.as_str())
                .join(workspace_projection_key(Path::new(target_workspace_root))),
        );
    }
    if let Some(from_profile) = profile_literal_env(target_profile, "CODEX_HOME")
        && !target_homes.contains(&from_profile)
    {
        target_homes.push(from_profile);
    }
    let default_codex_home = std::env::var_os("CODEX_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".codex")));
    if let Some(default_home) = default_codex_home
        && !target_homes.contains(&default_home)
    {
        target_homes.push(default_home);
    }

    if target_homes.is_empty() {
        return Err(VibexError::storage(
            "session_clone_codex_home_unavailable",
            "Codex home directory could not be resolved on target instance",
        ));
    }

    let rel_dir = sanitize_relative_date_dir(relative_date_dir);
    let file_name = format!(
        "rollout-cloned-{}-{new_session_id}.jsonl",
        unix_timestamp_ms()
    );
    let updated_iso = chrono::Utc::now().to_rfc3339();

    for home in &target_homes {
        let session_dir = home.join("sessions").join(&rel_dir);
        ensure_private_dir(&session_dir)?;
        write_private_file_atomic(&session_dir.join(&file_name), rewritten.as_bytes())?;
        if let Some(title) = thread_title.filter(|t| !t.trim().is_empty()) {
            let index_entry = json!({
                "id": new_session_id,
                "thread_name": title,
                "updated_at": updated_iso,
            });
            if let Ok(mut line) = serde_json::to_string(&index_entry) {
                line.push('\n');
                let _ = append_private_line(&home.join("session_index.jsonl"), line.as_bytes());
            }
        }
    }

    Ok(new_session_id)
}

#[allow(clippy::too_many_arguments)]
fn import_opencode_session(
    slug: &str,
    title: &str,
    version: &str,
    time_created: i64,
    time_updated: i64,
    messages: &[OpenCodeClonedMessage],
    source_workspace_root: &str,
    target_workspace_root: &str,
) -> VibexResult<Option<String>> {
    let Some(db_path) = opencode_database_path() else {
        return Ok(None);
    };
    // Only write into an existing OpenCode SQLite database so we never create a
    // partial schema that conflicts with OpenCode's own migrations.
    if !db_path.is_file() {
        return Ok(None);
    }
    let mut conn = Connection::open(&db_path).map_err(|error| {
        VibexError::storage(
            "session_clone_opencode_open_failed",
            "Failed to open OpenCode database on target instance",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
    if !table_has_column(&conn, "session", "id") || !table_has_column(&conn, "message", "id") {
        return Ok(None);
    }

    let new_session_id = format!("ses_{}", Uuid::new_v4().simple());
    let has_project_id = table_has_column(&conn, "session", "project_id");
    let has_slug = table_has_column(&conn, "session", "slug");
    let has_version = table_has_column(&conn, "session", "version");
    let has_msg_updated = table_has_column(&conn, "message", "time_updated");
    let has_part_updated = table_has_column(&conn, "part", "time_updated");

    let tx = conn.transaction().map_err(|error| {
        VibexError::storage(
            "session_clone_opencode_tx_failed",
            "Failed to start OpenCode session import transaction",
        )
        .with_diagnostic("error", error.to_string())
    })?;

    let project_id = if has_project_id {
        resolve_or_insert_opencode_project(&tx, target_workspace_root, time_created, time_updated)?
    } else {
        None
    };

    if has_project_id && has_slug && has_version {
        let Some(project_id) = project_id.as_deref() else {
            return Ok(None);
        };
        tx.execute(
            "INSERT INTO session (id, project_id, parent_id, slug, directory, title, version, time_created, time_updated)
             VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                new_session_id,
                project_id,
                slug,
                target_workspace_root,
                title,
                version,
                time_created,
                time_updated
            ],
        )
        .map_err(|error| {
            VibexError::storage(
                "session_clone_opencode_insert_failed",
                "Failed to insert cloned OpenCode session",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    } else {
        tx.execute(
            "INSERT INTO session (id, parent_id, directory, title, time_created, time_updated)
             VALUES (?1, NULL, ?2, ?3, ?4, ?5)",
            params![
                new_session_id,
                target_workspace_root,
                title,
                time_created,
                time_updated
            ],
        )
        .map_err(|error| {
            VibexError::storage(
                "session_clone_opencode_insert_failed",
                "Failed to insert cloned OpenCode session",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    }

    for msg in messages {
        let new_msg_id = format!("msg_{}", Uuid::new_v4().simple());
        let rewritten_msg_data = rewrite_opencode_json_blob(
            &msg.data_json,
            &new_session_id,
            Some(&new_msg_id),
            None,
            source_workspace_root,
            target_workspace_root,
        );
        if has_msg_updated {
            tx.execute(
                "INSERT INTO message (id, session_id, time_created, time_updated, data)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    new_msg_id,
                    new_session_id,
                    msg.time_created,
                    msg.time_updated,
                    rewritten_msg_data
                ],
            )
            .map_err(|error| {
                VibexError::storage(
                    "session_clone_opencode_msg_insert_failed",
                    "Failed to insert cloned OpenCode message",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        } else {
            tx.execute(
                "INSERT INTO message (id, session_id, time_created, data)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    new_msg_id,
                    new_session_id,
                    msg.time_created,
                    rewritten_msg_data
                ],
            )
            .map_err(|error| {
                VibexError::storage(
                    "session_clone_opencode_msg_insert_failed",
                    "Failed to insert cloned OpenCode message",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        }

        for part in &msg.parts {
            let new_part_id = format!("prt_{}", Uuid::new_v4().simple());
            let rewritten_part_data = rewrite_opencode_json_blob(
                &part.data_json,
                &new_session_id,
                Some(&new_msg_id),
                Some(&new_part_id),
                source_workspace_root,
                target_workspace_root,
            );
            if has_part_updated {
                tx.execute(
                    "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        new_part_id,
                        new_msg_id,
                        new_session_id,
                        part.time_created,
                        part.time_updated,
                        rewritten_part_data
                    ],
                )
                .map_err(|error| {
                    VibexError::storage(
                        "session_clone_opencode_part_insert_failed",
                        "Failed to insert cloned OpenCode message part",
                    )
                    .with_diagnostic("error", error.to_string())
                })?;
            } else {
                tx.execute(
                    "INSERT INTO part (id, message_id, session_id, time_created, data)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        new_part_id,
                        new_msg_id,
                        new_session_id,
                        part.time_created,
                        rewritten_part_data
                    ],
                )
                .map_err(|error| {
                    VibexError::storage(
                        "session_clone_opencode_part_insert_failed",
                        "Failed to insert cloned OpenCode message part",
                    )
                    .with_diagnostic("error", error.to_string())
                })?;
            }
        }
    }

    tx.commit().map_err(|error| {
        VibexError::storage(
            "session_clone_opencode_commit_failed",
            "Failed to commit cloned OpenCode session",
        )
        .with_diagnostic("error", error.to_string())
    })?;

    Ok(Some(new_session_id))
}

fn resolve_or_insert_opencode_project(
    conn: &Connection,
    target_workspace_root: &str,
    time_created: i64,
    time_updated: i64,
) -> VibexResult<Option<String>> {
    if !table_has_column(conn, "project", "id") {
        return Ok(None);
    }
    if let Ok(Some(existing)) = conn
        .query_row(
            "SELECT id FROM project WHERE worktree = ?1 LIMIT 1",
            params![target_workspace_root],
            |row| row.get::<_, String>(0),
        )
        .optional()
    {
        return Ok(Some(existing));
    }
    let project_id = format!("prj_{}", Uuid::new_v4().simple());
    let inserted = conn.execute(
        "INSERT INTO project (id, worktree, time_created, time_updated, sandboxes)
         VALUES (?1, ?2, ?3, ?4, '[]')",
        params![
            project_id,
            target_workspace_root,
            time_created,
            time_updated
        ],
    );
    match inserted {
        Ok(_) => Ok(Some(project_id)),
        Err(_) => Ok(None),
    }
}

fn rewrite_opencode_json_blob(
    raw_json: &str,
    new_session_id: &str,
    new_message_id: Option<&str>,
    new_part_id: Option<&str>,
    source_workspace_root: &str,
    target_workspace_root: &str,
) -> String {
    let Ok(mut val) = serde_json::from_str::<Value>(raw_json) else {
        return raw_json.to_string();
    };
    if let Some(obj) = val.as_object_mut() {
        if obj.contains_key("sessionID") {
            obj.insert(
                "sessionID".to_string(),
                Value::String(new_session_id.to_string()),
            );
        }
        if let Some(mid) = new_message_id {
            if new_part_id.is_none() && obj.contains_key("id") {
                obj.insert("id".to_string(), Value::String(mid.to_string()));
            }
            if obj.contains_key("messageID") {
                obj.insert("messageID".to_string(), Value::String(mid.to_string()));
            }
        }
        if let Some(pid) = new_part_id
            && obj.contains_key("id")
        {
            obj.insert("id".to_string(), Value::String(pid.to_string()));
        }
        if let Some(path_obj) = obj.get_mut("path").and_then(Value::as_object_mut) {
            for key in ["cwd", "root"] {
                if let Some(existing) = path_obj.get(key).and_then(Value::as_str) {
                    let mapped = remap_workspace_path_string(
                        existing,
                        source_workspace_root,
                        target_workspace_root,
                    );
                    path_obj.insert(key.to_string(), Value::String(mapped));
                }
            }
        }
    }
    serde_json::to_string(&val).unwrap_or_else(|_| raw_json.to_string())
}

fn import_antigravity_conversation(
    db_path: &Path,
    sqlite_zstd_base64: &str,
    sidecar_meta_json: Option<&str>,
    target_workspace_root: &str,
    target_profile: Option<&ProviderProfile>,
) -> VibexResult<String> {
    let gemini_home = antigravity_home_candidates(
        db_path,
        Path::new(target_workspace_root),
        target_profile,
        false,
    )
    .into_iter()
    .next()
    .ok_or_else(|| {
        VibexError::storage(
            "session_clone_antigravity_home_unavailable",
            "Antigravity home directory could not be resolved on target instance",
        )
    })?;
    import_antigravity_conversation_into_home(
        sqlite_zstd_base64,
        sidecar_meta_json,
        target_workspace_root,
        &gemini_home,
    )
}

fn import_antigravity_conversation_into_home(
    sqlite_zstd_base64: &str,
    sidecar_meta_json: Option<&str>,
    target_workspace_root: &str,
    gemini_home: &Path,
) -> VibexResult<String> {
    if sqlite_zstd_base64.trim().is_empty() {
        return Err(VibexError::validation(
            "session_clone_antigravity_payload_empty",
            "Antigravity conversation artifact payload is empty",
        ));
    }

    let compressed = base64::engine::general_purpose::STANDARD
        .decode(sqlite_zstd_base64.trim())
        .map_err(|error| {
            VibexError::validation(
                "session_clone_antigravity_base64_invalid",
                "Failed to decode Antigravity conversation artifact payload",
            )
            .with_diagnostic("error", error.to_string())
        })?;

    let raw_db = decompress_zstd_bounded(&compressed, MAX_ANTIGRAVITY_DECOMPRESSED_DB_BYTES)?;
    if raw_db.len() < SQLITE_HEADER_MAGIC.len()
        || &raw_db[..SQLITE_HEADER_MAGIC.len()] != SQLITE_HEADER_MAGIC
    {
        return Err(VibexError::validation(
            "session_clone_antigravity_sqlite_invalid",
            "Antigravity conversation artifact is not a valid SQLite database",
        ));
    }

    let conversations_dir = antigravity_conversations_dir(gemini_home);
    ensure_private_dir(&conversations_dir)?;

    let new_session_id = Uuid::new_v4().to_string();
    let staged_path = conversations_dir.join(format!(
        ".{new_session_id}.db.tmp-{}",
        Uuid::new_v4().simple()
    ));
    let _cleanup = TempFileCleanup(staged_path.clone());

    {
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&staged_path).map_err(|error| {
            VibexError::storage(
                "session_clone_antigravity_stage_failed",
                "Failed to stage Antigravity conversation database",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        file.write_all(&raw_db).map_err(|error| {
            VibexError::storage(
                "session_clone_antigravity_stage_failed",
                "Failed to write staged Antigravity conversation database",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let _ = file.sync_all();
    }

    {
        let conn = Connection::open_with_flags(
            &staged_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|error| {
            VibexError::validation(
                "session_clone_antigravity_sqlite_open_failed",
                "Failed to open staged Antigravity conversation database",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(3));

        if !table_exists(&conn, "steps") {
            return Err(VibexError::validation(
                "session_clone_antigravity_steps_missing",
                "Antigravity conversation database is missing the steps table",
            ));
        }
        let step_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM steps", [], |row| row.get(0))
            .map_err(|error| {
                VibexError::validation(
                    "session_clone_antigravity_steps_unreadable",
                    "Failed to inspect steps in Antigravity conversation database",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        if step_count <= 0 {
            return Err(VibexError::validation(
                "session_clone_antigravity_steps_empty",
                "Antigravity conversation database contains no steps",
            ));
        }

        if table_exists(&conn, "trajectory_meta") {
            let has_trajectory_id = table_has_column(&conn, "trajectory_meta", "trajectory_id");
            let has_cascade_id = table_has_column(&conn, "trajectory_meta", "cascade_id");
            let rewrite_sql = match (has_trajectory_id, has_cascade_id) {
                (true, true) => {
                    Some("UPDATE trajectory_meta SET trajectory_id = ?1, cascade_id = ?1")
                }
                (true, false) => Some("UPDATE trajectory_meta SET trajectory_id = ?1"),
                (false, true) => Some("UPDATE trajectory_meta SET cascade_id = ?1"),
                (false, false) => None,
            };
            if let Some(sql) = rewrite_sql {
                conn.execute(sql, params![new_session_id])
                    .map_err(|error| {
                        VibexError::storage(
                        "session_clone_antigravity_meta_rewrite_failed",
                        "Failed to rewrite trajectory metadata for cloned Antigravity conversation",
                    )
                    .with_diagnostic("error", error.to_string())
                    })?;
            }
        }

        if table_exists(&conn, "trajectory_metadata_blob")
            && table_has_column(&conn, "trajectory_metadata_blob", "id")
            && table_has_column(&conn, "trajectory_metadata_blob", "data")
        {
            let target_workspace_uri = antigravity_workspace_file_uri(target_workspace_root);
            let rows: Vec<(String, Vec<u8>)> = {
                let mut stmt = conn
                    .prepare("SELECT id, data FROM trajectory_metadata_blob WHERE data IS NOT NULL")
                    .map_err(|error| {
                        VibexError::storage(
                            "session_clone_antigravity_blob_read_failed",
                            "Failed to read trajectory metadata blob for cloned Antigravity conversation",
                        )
                        .with_diagnostic("error", error.to_string())
                    })?;
                let iter = stmt
                    .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)))
                    .map_err(|error| {
                        VibexError::storage(
                            "session_clone_antigravity_blob_read_failed",
                            "Failed to read trajectory metadata blob for cloned Antigravity conversation",
                        )
                        .with_diagnostic("error", error.to_string())
                    })?;
                let mut collected = Vec::new();
                for row in iter {
                    collected.push(row.map_err(|error| {
                        VibexError::storage(
                            "session_clone_antigravity_blob_read_failed",
                            "Failed to decode trajectory metadata blob row",
                        )
                        .with_diagnostic("error", error.to_string())
                    })?);
                }
                collected
            };
            for (row_id, blob) in rows {
                if let Some(rewritten) = rewrite_antigravity_trajectory_metadata_blob(
                    &blob,
                    &new_session_id,
                    &target_workspace_uri,
                ) {
                    conn.execute(
                        "UPDATE trajectory_metadata_blob SET data = ?1 WHERE id = ?2",
                        params![rewritten, row_id],
                    )
                    .map_err(|error| {
                        VibexError::storage(
                            "session_clone_antigravity_blob_rewrite_failed",
                            "Failed to rewrite trajectory metadata blob for cloned Antigravity conversation",
                        )
                        .with_diagnostic("error", error.to_string())
                    })?;
                }
            }
        }
    }

    let target_db_path = conversations_dir.join(format!("{new_session_id}.db"));
    fs::rename(&staged_path, &target_db_path).map_err(|error| {
        VibexError::storage(
            "session_clone_antigravity_commit_failed",
            "Failed to commit cloned Antigravity conversation database",
        )
        .with_diagnostic("error", error.to_string())
    })?;

    let sanitized_meta =
        sanitize_antigravity_sidecar_meta(sidecar_meta_json, target_workspace_root);
    let target_meta_path = conversations_dir.join(format!("{new_session_id}.meta"));
    write_private_file_atomic(&target_meta_path, sanitized_meta.as_bytes())?;

    Ok(new_session_id)
}

fn antigravity_workspace_file_uri(workspace_root: &str) -> String {
    let trimmed = workspace_root.trim();
    if trimmed.starts_with("file://") {
        return trimmed.to_string();
    }
    let normalized = trimmed.replace('\\', "/");
    let stripped = if normalized.len() > 1 {
        normalized.trim_end_matches('/')
    } else {
        normalized.as_str()
    };
    let with_leading_slash = if stripped.starts_with('/') {
        stripped.to_string()
    } else {
        format!("/{stripped}")
    };
    let mut uri = String::with_capacity("file://".len() + with_leading_slash.len() + 16);
    uri.push_str("file://");
    for &byte in with_leading_slash.as_bytes() {
        let safe = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'/' | b'-'
                    | b'_'
                    | b'.'
                    | b'~'
                    | b':'
                    | b'@'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
            );
        if safe {
            uri.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut uri, "%{byte:02X}");
        }
    }
    uri
}

fn decode_protobuf_varint(bytes: &[u8], offset: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    let mut shift = 0u32;
    while *offset < bytes.len() {
        let byte = bytes[*offset];
        *offset += 1;
        value |= ((byte & 0x7f) as u64) << shift;
        if (byte & 0x80) == 0 {
            return Some(value);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

fn encode_protobuf_varint(mut value: u64, out: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn encode_protobuf_string_field(field_number: u64, value: &str, out: &mut Vec<u8>) {
    encode_protobuf_varint((field_number << 3) | 2, out);
    encode_protobuf_varint(value.len() as u64, out);
    out.extend_from_slice(value.as_bytes());
}

/// Rewrites Antigravity's `trajectory_metadata_blob` protobuf message for a
/// cloned conversation:
/// - Field 6 (length-delimited string): conversation / cascade UUID -> `new_session_id`
/// - Field 7 (repeated length-delimited string): workspace `file://` URIs -> single `target_workspace_uri`
///
/// All other fields are preserved byte-for-byte. Returns `None` if `blob` is
/// not a valid protobuf wire-format stream.
fn rewrite_antigravity_trajectory_metadata_blob(
    blob: &[u8],
    new_session_id: &str,
    target_workspace_uri: &str,
) -> Option<Vec<u8>> {
    const FIELD_CASCADE_ID: u64 = 6;
    const FIELD_WORKSPACE_URIS: u64 = 7;

    let mut out = Vec::with_capacity(blob.len() + target_workspace_uri.len() + 64);
    let mut offset = 0usize;
    let mut wrote_cascade_id = false;
    let mut wrote_workspace_uri = false;

    while offset < blob.len() {
        let field_start = offset;
        let tag = decode_protobuf_varint(blob, &mut offset)?;
        let field_number = tag >> 3;
        let wire_type = tag & 0x7;
        if field_number == 0 {
            return None;
        }
        match wire_type {
            0 => {
                let _ = decode_protobuf_varint(blob, &mut offset)?;
                out.extend_from_slice(&blob[field_start..offset]);
            }
            1 => {
                let end = offset.checked_add(8)?;
                if end > blob.len() {
                    return None;
                }
                offset = end;
                out.extend_from_slice(&blob[field_start..offset]);
            }
            2 => {
                let len = usize::try_from(decode_protobuf_varint(blob, &mut offset)?).ok()?;
                let end = offset.checked_add(len)?;
                if end > blob.len() {
                    return None;
                }
                offset = end;
                if field_number == FIELD_CASCADE_ID {
                    if !wrote_cascade_id {
                        encode_protobuf_string_field(FIELD_CASCADE_ID, new_session_id, &mut out);
                        wrote_cascade_id = true;
                    }
                } else if field_number == FIELD_WORKSPACE_URIS {
                    if !wrote_workspace_uri {
                        encode_protobuf_string_field(
                            FIELD_WORKSPACE_URIS,
                            target_workspace_uri,
                            &mut out,
                        );
                        wrote_workspace_uri = true;
                    }
                } else {
                    out.extend_from_slice(&blob[field_start..offset]);
                }
            }
            5 => {
                let end = offset.checked_add(4)?;
                if end > blob.len() {
                    return None;
                }
                offset = end;
                out.extend_from_slice(&blob[field_start..offset]);
            }
            _ => return None,
        }
    }

    if !wrote_cascade_id {
        encode_protobuf_string_field(FIELD_CASCADE_ID, new_session_id, &mut out);
    }
    if !wrote_workspace_uri {
        encode_protobuf_string_field(FIELD_WORKSPACE_URIS, target_workspace_uri, &mut out);
    }
    Some(out)
}

fn sanitize_antigravity_sidecar_meta(
    sidecar_meta_json: Option<&str>,
    target_workspace_root: &str,
) -> String {
    let mut obj = sidecar_meta_json
        .filter(|raw| raw.len() <= MAX_ANTIGRAVITY_SIDECAR_META_BYTES)
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();

    // Never carry source-machine tool approval allowlists across instances.
    obj.remove("allowed_tools_workspace");
    obj.remove("allowed_tool_calls");
    obj.remove("allowed_tools");

    obj.insert(
        "cwd".to_string(),
        Value::String(target_workspace_root.to_string()),
    );
    obj.insert(
        "additional_directories".to_string(),
        Value::Array(Vec::new()),
    );

    serde_json::to_string(&Value::Object(obj)).unwrap_or_else(|_| {
        json!({
            "cwd": target_workspace_root,
            "additional_directories": [],
        })
        .to_string()
    })
}

fn ensure_private_dir(path: &Path) -> VibexResult<()> {
    fs::create_dir_all(path).map_err(|error| {
        VibexError::storage(
            "session_clone_native_dir_create_failed",
            "Failed to create native session directory",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn write_private_file_atomic(path: &Path, bytes: &[u8]) -> VibexResult<()> {
    let parent = path.parent().ok_or_else(|| {
        VibexError::storage(
            "session_clone_native_parent_missing",
            "Native session artifact path has no parent directory",
        )
    })?;
    ensure_private_dir(parent)?;
    let tmp_path = parent.join(format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("artifact"),
        Uuid::new_v4().simple()
    ));
    {
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path).map_err(|error| {
            VibexError::storage(
                "session_clone_native_write_failed",
                "Failed to stage native session artifact",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        file.write_all(bytes).map_err(|error| {
            let _ = fs::remove_file(&tmp_path);
            VibexError::storage(
                "session_clone_native_write_failed",
                "Failed to write native session artifact",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let _ = file.sync_all();
    }
    fs::rename(&tmp_path, path).map_err(|error| {
        let _ = fs::remove_file(&tmp_path);
        VibexError::storage(
            "session_clone_native_commit_failed",
            "Failed to commit native session artifact",
        )
        .with_diagnostic("error", error.to_string())
    })
}

fn append_private_line(path: &Path, bytes: &[u8]) -> VibexResult<()> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path).map_err(|error| {
        VibexError::storage(
            "session_clone_native_append_failed",
            "Failed to append to native session index",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    file.write_all(bytes).map_err(|error| {
        VibexError::storage(
            "session_clone_native_append_failed",
            "Failed to write native session index entry",
        )
        .with_diagnostic("error", error.to_string())
    })
}

pub(crate) fn compress_zstd_long(raw: &[u8]) -> Option<Vec<u8>> {
    let mut encoder =
        zstd::stream::write::Encoder::new(Vec::new(), ANTIGRAVITY_ZSTD_COMPRESSION_LEVEL).ok()?;
    let _ = encoder.long_distance_matching(true);
    let _ = encoder.window_log(ANTIGRAVITY_ZSTD_WINDOW_LOG);
    encoder.write_all(raw).ok()?;
    encoder.finish().ok()
}

pub(crate) fn decompress_zstd_bounded(compressed: &[u8], max_bytes: usize) -> VibexResult<Vec<u8>> {
    let mut decoder = zstd::stream::read::Decoder::new(compressed).map_err(|error| {
        VibexError::validation(
            "session_clone_antigravity_zstd_invalid",
            "Failed to initialize zstd decoder for Antigravity conversation artifact",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    decoder
        .window_log_max(ANTIGRAVITY_ZSTD_WINDOW_LOG)
        .map_err(|error| {
            VibexError::validation(
                "session_clone_antigravity_zstd_invalid",
                "Failed to configure zstd decoder window for Antigravity conversation artifact",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    let mut limited = decoder.take((max_bytes + 1) as u64);
    let mut raw_db = Vec::new();
    limited.read_to_end(&mut raw_db).map_err(|error| {
        VibexError::validation(
            "session_clone_antigravity_decompress_failed",
            "Failed to decompress Antigravity conversation artifact",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    if raw_db.len() > max_bytes {
        return Err(VibexError::validation(
            "session_clone_antigravity_db_too_large",
            "Decompressed Antigravity conversation database exceeds the safety limit",
        ));
    }
    Ok(raw_db)
}

fn session_clone_staging_dir(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(SESSION_CLONE_STAGING_DIR_NAME)
}

fn validate_transfer_id(raw: &str) -> VibexResult<String> {
    let parsed = Uuid::parse_str(raw.trim()).map_err(|_| {
        VibexError::validation(
            "session_clone_transfer_id_invalid",
            "Session clone artifact transfer_id must be a valid UUID",
        )
    })?;
    Ok(parsed.to_string())
}

fn sweep_expired_staging_files(staging_dir: &Path) {
    let Ok(entries) = fs::read_dir(staging_dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let expired = entry
            .metadata()
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > SESSION_CLONE_STAGING_TTL);
        if expired {
            let _ = fs::remove_file(&path);
        }
    }
}

fn stage_exported_native_artifact(
    db_path: &Path,
    artifact: &NativeSessionCloneArtifact,
) -> VibexResult<NativeSessionCloneArtifact> {
    let encoded = serde_json::to_vec(artifact).map_err(|error| {
        VibexError::storage(
            "session_clone_stage_serialize_failed",
            "Failed to serialize native session clone artifact for chunked transfer",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    if encoded.len() > MAX_STAGED_ARTIFACT_JSON_BYTES {
        return Err(VibexError::validation(
            "session_clone_native_artifact_too_large",
            "Serialized native session clone artifact exceeds the staged transfer limit",
        ));
    }
    let total_chunks_usize = encoded.len().div_ceil(SESSION_CLONE_ARTIFACT_CHUNK_BYTES);
    let total_chunks = u32::try_from(total_chunks_usize).map_err(|_| {
        VibexError::validation(
            "session_clone_chunk_count_invalid",
            "Serialized native session clone artifact requires too many chunks",
        )
    })?;
    if total_chunks == 0 || total_chunks > MAX_SESSION_CLONE_ARTIFACT_CHUNKS {
        return Err(VibexError::validation(
            "session_clone_chunk_count_invalid",
            format!(
                "Staged native artifact chunk count must be between 1 and {MAX_SESSION_CLONE_ARTIFACT_CHUNKS}"
            ),
        ));
    }

    let staging_dir = session_clone_staging_dir(db_path);
    ensure_private_dir(&staging_dir)?;
    sweep_expired_staging_files(&staging_dir);

    let transfer_id = new_session_clone_transfer_id();
    let export_path = staging_dir.join(format!("{transfer_id}.export.json"));
    write_private_file_atomic(&export_path, &encoded)?;

    Ok(NativeSessionCloneArtifact::StagedRef {
        transfer_id,
        total_bytes: encoded.len(),
        total_chunks,
    })
}

#[cfg(unix)]
const fn unix_o_nofollow_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(target_os = "android", target_arch = "riscv64"))]
    {
        0x0040_0000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )),
        not(all(target_os = "android", target_arch = "riscv64"))
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0
    }
}

fn open_non_symlink_regular_file(path: &Path) -> std::io::Result<(File, fs::Metadata)> {
    let lstat = fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing symlink or non-regular file: {}", path.display()),
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow_flag());
    }
    let file = options.open(path)?;
    let fstat = file.metadata()?;
    if !fstat.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing non-regular file: {}", path.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if lstat.dev() != fstat.dev() || lstat.ino() != fstat.ino() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("file changed while opening: {}", path.display()),
            ));
        }
    }
    Ok((file, fstat))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundedFileReadError {
    TooLarge,
    Io,
}

fn read_non_symlink_regular_file_bytes_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedFileReadError> {
    let (file, fstat) =
        open_non_symlink_regular_file(path).map_err(|_| BoundedFileReadError::Io)?;
    if fstat.len() > max_bytes as u64 {
        return Err(BoundedFileReadError::TooLarge);
    }
    let capacity = usize::try_from(fstat.len().min(max_bytes as u64).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| BoundedFileReadError::Io)?;
    if bytes.len() > max_bytes {
        return Err(BoundedFileReadError::TooLarge);
    }
    Ok(bytes)
}

fn read_non_symlink_regular_file_utf8_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<String, BoundedFileReadError> {
    let bytes = read_non_symlink_regular_file_bytes_bounded(path, max_bytes)?;
    String::from_utf8(bytes).map_err(|_| BoundedFileReadError::Io)
}

fn download_artifact_chunk_blocking(
    db_path: &Path,
    request: SessionCloneDownloadArtifactChunkRequest,
) -> VibexResult<SessionCloneDownloadArtifactChunkResponse> {
    let transfer_id = validate_transfer_id(&request.transfer_id)?;
    let staging_dir = session_clone_staging_dir(db_path);
    sweep_expired_staging_files(&staging_dir);

    let export_path = staging_dir.join(format!("{transfer_id}.export.json"));
    let (mut file, fstat) = open_non_symlink_regular_file(&export_path).map_err(|error| {
        VibexError::validation(
            "session_clone_staged_artifact_not_found",
            "Staged session clone artifact was not found or has expired",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let file_len = usize::try_from(fstat.len()).ok();
    let total_chunks = file_len
        .and_then(|len| u32::try_from(len.div_ceil(SESSION_CLONE_ARTIFACT_CHUNK_BYTES)).ok())
        .unwrap_or(MAX_SESSION_CLONE_ARTIFACT_CHUNKS + 1);
    if total_chunks == 0
        || total_chunks > MAX_SESSION_CLONE_ARTIFACT_CHUNKS
        || request.chunk_index >= total_chunks
    {
        return Err(VibexError::validation(
            "session_clone_chunk_index_invalid",
            "Requested session clone artifact chunk index is out of range",
        ));
    }
    let file_len = file_len.expect("file_len is valid when total_chunks is within range");

    let start = (request.chunk_index as usize) * SESSION_CLONE_ARTIFACT_CHUNK_BYTES;
    let end = start
        .saturating_add(SESSION_CLONE_ARTIFACT_CHUNK_BYTES)
        .min(file_len);
    let expected_len = end.saturating_sub(start);
    file.seek(SeekFrom::Start(start as u64)).map_err(|error| {
        VibexError::validation(
            "session_clone_staged_artifact_not_found",
            "Staged session clone artifact was not found or has expired",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let mut chunk_buf = Vec::with_capacity(expected_len);
    (&mut file)
        .take(expected_len as u64)
        .read_to_end(&mut chunk_buf)
        .map_err(|error| {
            VibexError::validation(
                "session_clone_staged_artifact_not_found",
                "Staged session clone artifact was not found or has expired",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    if chunk_buf.len() != expected_len {
        return Err(VibexError::validation(
            "session_clone_staged_artifact_not_found",
            "Staged session clone artifact was not found or has expired",
        ));
    }
    let data_base64 = base64::engine::general_purpose::STANDARD.encode(&chunk_buf);
    Ok(SessionCloneDownloadArtifactChunkResponse {
        transfer_id,
        chunk_index: request.chunk_index,
        total_chunks,
        data_base64,
    })
}

fn upload_artifact_chunk_blocking(
    db_path: &Path,
    request: SessionCloneUploadArtifactChunkRequest,
) -> VibexResult<SessionCloneUploadArtifactChunkResponse> {
    let transfer_id = validate_transfer_id(&request.transfer_id)?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(request.data_base64.trim())
        .map_err(|error| {
            VibexError::validation(
                "session_clone_chunk_base64_invalid",
                "Session clone artifact chunk payload is not valid base64",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    if decoded.is_empty() || decoded.len() > SESSION_CLONE_ARTIFACT_CHUNK_BYTES {
        return Err(VibexError::validation(
            "session_clone_chunk_size_invalid",
            "Decoded session clone artifact chunk exceeds the chunk byte limit",
        ));
    }

    let staging_dir = session_clone_staging_dir(db_path);
    ensure_private_dir(&staging_dir)?;
    sweep_expired_staging_files(&staging_dir);

    let chunk_path = staging_dir.join(format!("{transfer_id}.upload.{}.part", request.chunk_index));
    write_private_file_atomic(&chunk_path, &decoded)?;

    let mut received_chunks = 0_u32;
    for idx in 0..request.total_chunks {
        if staging_dir
            .join(format!("{transfer_id}.upload.{idx}.part"))
            .is_file()
        {
            received_chunks += 1;
        }
    }

    Ok(SessionCloneUploadArtifactChunkResponse {
        transfer_id,
        received_chunks,
        complete: received_chunks == request.total_chunks,
    })
}

fn resolve_staged_native_artifact(
    db_path: &Path,
    transfer_id: &str,
    total_chunks: u32,
) -> VibexResult<NativeSessionCloneArtifact> {
    let transfer_id = validate_transfer_id(transfer_id)?;
    if total_chunks == 0 || total_chunks > MAX_SESSION_CLONE_ARTIFACT_CHUNKS {
        return Err(VibexError::validation(
            "session_clone_chunk_count_invalid",
            "Staged native artifact chunk count is out of range",
        ));
    }
    let staging_dir = session_clone_staging_dir(db_path);
    let chunk_paths: Vec<PathBuf> = (0..total_chunks)
        .map(|idx| staging_dir.join(format!("{transfer_id}.upload.{idx}.part")))
        .collect();

    let result = (|| {
        let mut assembled = Vec::new();
        for path in &chunk_paths {
            let (file, fstat) = open_non_symlink_regular_file(path).map_err(|error| {
                VibexError::validation(
                    "session_clone_staged_chunk_missing",
                    "Uploaded session clone artifact chunk is missing",
                )
                .with_diagnostic("error", error.to_string())
            })?;
            if fstat.len() > SESSION_CLONE_ARTIFACT_CHUNK_BYTES as u64 {
                return Err(VibexError::validation(
                    "session_clone_native_artifact_too_large",
                    "Reassembled staged native artifact exceeds the safety byte limit",
                ));
            }
            let cap = usize::try_from(fstat.len())
                .unwrap_or(0)
                .min(SESSION_CLONE_ARTIFACT_CHUNK_BYTES);
            let mut chunk = Vec::with_capacity(cap);
            file.take((SESSION_CLONE_ARTIFACT_CHUNK_BYTES as u64).saturating_add(1))
                .read_to_end(&mut chunk)
                .map_err(|error| {
                    VibexError::validation(
                        "session_clone_staged_chunk_missing",
                        "Uploaded session clone artifact chunk is missing",
                    )
                    .with_diagnostic("error", error.to_string())
                })?;
            if chunk.len() > SESSION_CLONE_ARTIFACT_CHUNK_BYTES
                || assembled.len().saturating_add(chunk.len()) > MAX_STAGED_ARTIFACT_JSON_BYTES
            {
                return Err(VibexError::validation(
                    "session_clone_native_artifact_too_large",
                    "Reassembled staged native artifact exceeds the safety byte limit",
                ));
            }
            assembled.extend_from_slice(&chunk);
        }

        let artifact: NativeSessionCloneArtifact =
            serde_json::from_slice(&assembled).map_err(|error| {
                VibexError::validation(
                    "session_clone_staged_artifact_invalid",
                    "Failed to decode reassembled native session clone artifact",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        if matches!(artifact, NativeSessionCloneArtifact::StagedRef { .. }) {
            return Err(VibexError::validation(
                "session_clone_staged_artifact_nested",
                "Nested staged native session clone references are not allowed",
            ));
        }
        if artifact.approx_byte_len() > MAX_NATIVE_ARTIFACT_BYTES_PER_SESSION {
            return Err(VibexError::validation(
                "session_clone_native_artifact_too_large",
                "Cloned native session artifact exceeds the per-session byte limit",
            ));
        }
        Ok(artifact)
    })();

    for path in &chunk_paths {
        let _ = fs::remove_file(path);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use vibex_core::{
        AcpAdapterId, AgentMessagePayload, AgentSessionSafety, ImportCloneSessionEntry,
        PathRewriteMap, PermissionMode, ProviderConfiguredModel, ProviderKind,
        ProviderProfileCreateRequest, RuntimeModelSelection, SessionToolSettings,
        TimelineRedactionState, TimelineSource, UserMessagePayload, WorkspaceMode,
    };
    use vibex_db::TimelineRepository;

    #[test]
    fn session_root_rewriter_is_not_shadowed_by_the_home_fallback() {
        let base = PathRewriteMap::default().with_home("/home/u", "/home/t");
        let rewriter = session_root_rewriter(&base, "/home/u/app-wt", "/home/u/app", "/dst/app");
        assert_eq!(
            rewriter.rewrite_path("/home/u/app/src/lib.rs").as_deref(),
            Some("/dst/app/src/lib.rs")
        );
        assert_eq!(
            rewriter.rewrite_path("/home/u/app-wt/a.rs").as_deref(),
            Some("/dst/app/a.rs")
        );
        assert_eq!(
            rewriter.rewrite_path("/home/u/.gitconfig").as_deref(),
            Some("/home/t/.gitconfig")
        );

        // An explicit root pair still wins over the target workspace.
        let base = PathRewriteMap::default()
            .with_pair("/home/u/app-wt", "/dst/worktrees/app-wt")
            .with_home("/home/u", "/home/t");
        let rewriter = session_root_rewriter(&base, "/home/u/app-wt", "/home/u/app", "/dst/app");
        assert_eq!(
            rewriter.rewrite_path("/home/u/app-wt/a.rs").as_deref(),
            Some("/dst/worktrees/app-wt/a.rs")
        );
        assert_eq!(
            rewriter.rewrite_path("/home/u/app/a.rs").as_deref(),
            Some("/dst/app/a.rs")
        );
    }

    #[test]
    fn codex_session_meta_cwd_keeps_the_mapped_worktree_root() {
        let map = PathRewriteMap::default()
            .with_pair("/src/app", "/dst/app")
            .with_pair("/src/app-feat", "/dst/worktrees/app-feat");
        let rewriter = session_root_rewriter(&map, "/src/app-feat", "/src/app", "/dst/app");
        let paths = NativeImportPaths {
            source_workspace_root: "/src/app-feat",
            target_workspace_root: "/dst/app",
            rewriter: &rewriter,
            rewrite_prose: false,
        };
        let rollout = format!(
            "{}\n{}\n",
            json!({"type": "session_meta", "payload": {"id": "old", "cwd": "/src/app-feat"}}),
            json!({"type": "turn_context", "payload": {"cwd": "/src/app-feat/sub"}}),
        );
        let lines: Vec<Value> = rewrite_codex_rollout_lines(&rollout, "new", &paths)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines[0]["payload"]["id"], "new");
        assert_eq!(lines[0]["payload"]["cwd"], "/dst/worktrees/app-feat");
        assert_eq!(lines[1]["payload"]["cwd"], "/dst/worktrees/app-feat/sub");

        // An unmapped or missing cwd falls back to the target workspace root.
        let rollout = format!(
            "{}\n{}\n",
            json!({"type": "session_meta", "payload": {"id": "old", "cwd": "/elsewhere"}}),
            json!({"type": "session_meta", "payload": {"id": "old"}}),
        );
        let lines: Vec<Value> = rewrite_codex_rollout_lines(&rollout, "new", &paths)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines[0]["payload"]["cwd"], "/dst/app");
        assert_eq!(lines[1]["payload"]["cwd"], "/dst/app");
    }

    #[test]
    fn workspace_path_remapping_rewrites_matching_prefixes_safely() {
        assert_eq!(
            remap_workspace_path_string("/src/repo", "/src/repo", "/dst/work"),
            "/dst/work"
        );
        assert_eq!(
            remap_workspace_path_string("/src/repo/crates/core", "/src/repo", "/dst/work"),
            "/dst/work/crates/core"
        );
        assert_eq!(
            remap_workspace_path_string("/src/repo-other/file.rs", "/src/repo", "/dst/work"),
            "/src/repo-other/file.rs"
        );
        // Windows sources match case-insensitively and convert separators.
        assert_eq!(
            remap_workspace_path_string(
                r"c:/Users/Me/Repo\src\a.rs",
                r"C:\Users\me\repo",
                "/dst/work"
            ),
            "/dst/work/src/a.rs"
        );
        assert_eq!(
            remap_workspace_path_string("/src/repo/a/b.rs", "/src/repo", r"D:\work"),
            r"D:\work\a\b.rs"
        );
    }

    #[tokio::test]
    async fn import_rewrites_worktree_session_with_root_map_in_timeline_and_claude_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("target.db");
        let manager = AgentManager::new(&db_path).unwrap();
        let dst_primary = dir.path().join("dst").join("app");
        let dst_worktree = dir.path().join("dst").join("worktrees").join("app-feat");
        fs::create_dir_all(&dst_primary).unwrap();
        fs::create_dir_all(&dst_worktree).unwrap();
        let claude_home = dir.path().join("claude-home");
        let claude = AgentId::parse("claude").unwrap();

        let profile_id = {
            let conn = vibex_db::open_database(&db_path).unwrap();
            let acp_config = json!({"env": [{
                "key": "CLAUDE_CONFIG_DIR",
                "value": claude_home.to_string_lossy(),
            }]});
            let profile =
                ProviderProfileRepository::from_create_request(ProviderProfileCreateRequest {
                    agent_id: Some(claude.clone()),
                    kind: ProviderKind::Acp,
                    display_name: "Claude Proxy".to_string(),
                    account_alias: None,
                    base_url: None,
                    default_model: Some("claude-sonnet-4-5".to_string()),
                    small_model: None,
                    large_model: None,
                    configured_models: Vec::new(),
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: Some(vibex_core::ProviderOptions {
                        schema_version: 1,
                        entries: vec![vibex_core::ProviderBindingMetadata {
                            key: "acp_config_json".to_string(),
                            value: acp_config.to_string(),
                        }],
                    }),
                    secret_references: Vec::new(),
                });
            ProviderProfileRepository::insert(&conn, &profile).unwrap();
            profile.id
        };

        let transcript = format!(
            "{}\n{}\n",
            json!({"type": "user", "sessionId": "old", "cwd": "/src/app-feat",
                "message": {"role": "user", "content": "look at /src/app-feat/a.rs"}}),
            json!({"type": "assistant", "sessionId": "old", "cwd": "/src/app-feat",
                "message": {"role": "assistant", "content": [
                    {"type": "tool_use", "id": "t1", "name": "Read",
                     "input": {"file_path": "/src/app/src/lib.rs"}}]}}),
        );
        let timeline_entry = |payload| ClonedTimelineEntry {
            source: TimelineSource::Agent,
            payload,
            created_at_ms: 1,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
        };
        let exported = ExportedCloneSession {
            source_session_id: VibexSessionId::new(),
            title: "Worktree session".to_string(),
            agent_id: claude.clone(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            created_at_ms: 1,
            updated_at_ms: 2,
            last_message_at_ms: 2,
            archived_at_ms: None,
            runtime_selection: None,
            provider_hint: None,
            timeline_items: vec![
                timeline_entry(TimelinePayload::Command(vibex_core::CommandPayload {
                    command: "cd /src/app-feat && cargo test".to_string(),
                    cwd: Some("/src/app-feat".to_string()),
                    status: vibex_core::CommandStatus::Completed,
                    exit_code: Some(0),
                    output_summary: None,
                    raw_extension: None,
                })),
                timeline_entry(TimelinePayload::UserMessage(UserMessagePayload {
                    text: "keep /src/app-feat in prose".to_string(),
                    ..Default::default()
                })),
            ],
            native_artifact: Some(NativeSessionCloneArtifact::ClaudeTranscript {
                jsonl_utf8: transcript,
            }),
            native_artifact_omitted: false,
            source_workspace_root: Some("/src/app-feat".to_string()),
        };
        let primary_target = dst_primary.to_string_lossy().into_owned();
        let worktree_target = dst_worktree.to_string_lossy().into_owned();
        let result = manager
            .import_session_clone_bundle(SessionCloneImportRequest {
                source_workspace_root: "/src/app".to_string(),
                target_workspace_root: primary_target.clone(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                sessions: vec![ImportCloneSessionEntry {
                    session: exported,
                    mapped_runtime_selection: Some(SessionRuntimeSelection::provider(
                        claude.clone(),
                        profile_id,
                        "claude-sonnet-4-5",
                    )),
                }],
                root_map: Some(
                    PathRewriteMap::default()
                        .with_pair("/src/app", primary_target.clone())
                        .with_pair("/src/app-feat", worktree_target.clone()),
                ),
                rewrite_prose: false,
            })
            .await
            .expect("import");
        let mapping = &result.imported_sessions[0];
        assert!(mapping.native_state_restorable);

        let sep = std::path::MAIN_SEPARATOR;
        let conn = vibex_db::open_database(&db_path).unwrap();
        let page =
            TimelineRepository::fetch_after(&conn, &mapping.target_session.id, None, 50).unwrap();
        let TimelinePayload::Command(command) = &page.items[0].payload else {
            panic!("expected command item");
        };
        assert_eq!(
            command.command,
            format!("cd {worktree_target} && cargo test")
        );
        assert_eq!(command.cwd.as_deref(), Some(worktree_target.as_str()));
        let TimelinePayload::UserMessage(message) = &page.items[1].payload else {
            panic!("expected user message");
        };
        assert_eq!(message.text, "keep /src/app-feat in prose");

        let bindings =
            RuntimeBindingRepository::list_by_session(&conn, &mapping.target_session.id).unwrap();
        let native_id = bindings[0].native_session_id.clone().unwrap();
        let transcript_path = claude_home
            .join("projects")
            .join(claude_project_slug(&result.target_workspace_root))
            .join(format!("{native_id}.jsonl"));
        let lines: Vec<Value> = fs::read_to_string(transcript_path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines[0]["cwd"], worktree_target.as_str());
        assert_eq!(lines[0]["sessionId"], native_id.as_str());
        assert_eq!(lines[0]["message"]["content"], "look at /src/app-feat/a.rs");
        assert_eq!(
            lines[1]["message"]["content"][0]["input"]["file_path"],
            format!("{primary_target}{sep}src{sep}lib.rs").as_str()
        );
    }

    #[tokio::test]
    async fn export_and_import_bundle_migrates_timeline_selection_hint_and_codex_artifact() {
        let base_dir = tempfile::tempdir().expect("tempdir");
        let src_db = base_dir.path().join("instance-a").join("vibex.db");
        let dst_db = base_dir.path().join("instance-b").join("vibex.db");
        fs::create_dir_all(src_db.parent().unwrap()).unwrap();
        fs::create_dir_all(dst_db.parent().unwrap()).unwrap();

        let src_ws = base_dir.path().join("ws-a");
        let dst_ws = base_dir.path().join("ws-b");
        fs::create_dir_all(&src_ws).unwrap();
        fs::create_dir_all(&dst_ws).unwrap();

        let manager_a = AgentManager::new(&src_db).expect("manager a");
        let manager_b = AgentManager::new(&dst_db).expect("manager b");

        let codex = AgentId::parse("codex").unwrap();
        let seed_profile = |db: &Path, name: &str| -> ProviderProfileId {
            let conn = vibex_db::open_database(db).unwrap();
            let profile =
                ProviderProfileRepository::from_create_request(ProviderProfileCreateRequest {
                    agent_id: Some(codex.clone()),
                    kind: ProviderKind::Acp,
                    display_name: name.to_string(),
                    account_alias: None,
                    base_url: Some("https://api.example.test/v1".to_string()),
                    default_model: Some("gpt-5.4".to_string()),
                    small_model: None,
                    large_model: None,
                    configured_models: vec![ProviderConfiguredModel {
                        id: "gpt-5.4".to_string(),
                        display_name: Some("GPT-5.4".to_string()),
                        enabled: true,
                        wire_api: None,
                        capabilities: Default::default(),
                    }],
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: None,
                    secret_references: Vec::new(),
                });
            ProviderProfileRepository::insert(&conn, &profile).unwrap();
            profile.id
        };
        let profile_id_a = seed_profile(&src_db, "Codex Proxy");
        let profile_id_b = seed_profile(&dst_db, "Codex Proxy");

        let created = {
            let conn = manager_a.open_migrated().unwrap();
            let (project, workspace) =
                WorkspaceRepository::ensure(&conn, &src_ws, WorkspaceMode::CurrentCheckout)
                    .unwrap();
            let session = AgentSession {
                id: VibexSessionId::new(),
                title: "Codex Cache Warm Session".to_string(),
                project_id: project.id,
                workspace_id: workspace.id,
                workspace_root: workspace.root_path,
                workspace_mode: WorkspaceMode::CurrentCheckout,
                agent_id: codex.clone(),
                transport: SessionTransport::Acp,
                terminal: None,
                tools: SessionToolSettings::default(),
                state: AgentSessionState::Idle,
                safety: AgentSessionSafety {
                    permission_mode: PermissionMode::WorkspaceWrite,
                    ask_on_risk: true,
                    bypass_all_permissions: false,
                },
                created_at_ms: 1_700_000_000_000,
                updated_at_ms: 1_700_000_050_000,
                last_message_at_ms: 1_700_000_020_000,
                archived_at_ms: None,
                deleted_at_ms: None,
            };
            SessionRepository::insert(&conn, &session).unwrap();
            session
        };

        let source_native_id = "01999999-aaaa-bbbb-cccc-ddddeeeeffff";
        let src_profile_codex_home = src_db
            .parent()
            .unwrap()
            .join("runtime")
            .join("codex-profiles")
            .join(profile_id_a.as_str())
            .join(workspace_projection_key(&src_ws));
        let rollout_dir = src_profile_codex_home
            .join("sessions")
            .join("2026")
            .join("11")
            .join("26");
        fs::create_dir_all(&rollout_dir).unwrap();
        let rollout_content = format!(
            "{}\n{}\n",
            json!({
                "timestamp": "2026-11-26T00:00:00Z",
                "type": "session_meta",
                "payload": {
                    "id": source_native_id,
                    "cwd": src_ws.to_string_lossy(),
                }
            }),
            json!({
                "timestamp": "2026-11-26T00:00:01Z",
                "type": "turn_context",
                "payload": {
                    "cwd": format!("{}/sub", src_ws.to_string_lossy()),
                    "model": "gpt-5.4",
                }
            }),
        );
        fs::write(
            rollout_dir.join(format!("rollout-2026-{source_native_id}.jsonl")),
            rollout_content,
        )
        .unwrap();

        {
            let mut conn_a = vibex_db::open_database(&src_db).unwrap();
            TimelineRepository::append(
                &mut conn_a,
                &created.id,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Analyze workspace cache layout".to_string(),
                    ..Default::default()
                }),
                None,
                None,
                TimelineRedactionState::None,
            )
            .unwrap();
            TimelineRepository::append(
                &mut conn_a,
                &created.id,
                TimelineSource::Agent,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "Prompt cache warm response".to_string(),
                    is_final: false,
                }),
                None,
                None,
                TimelineRedactionState::None,
            )
            .unwrap();

            let selection_a = SessionRuntimeSelection {
                agent_id: codex.clone(),
                auth_source: RuntimeAuthSource::provider_profile(profile_id_a.clone()),
                model: RuntimeModelSelection::explicit("gpt-5.4"),
                reasoning_effort: Some("high".to_string()),
                mode_id: None,
                config_values: BTreeMap::new(),
            };
            SessionCloneRepository::upsert_runtime_hint(&conn_a, &created.id, &selection_a)
                .unwrap();

            let binding_a = RuntimeBinding {
                binding_id: RuntimeBindingId::new(),
                session_id: created.id.clone(),
                agent_id: codex.clone(),
                transport_kind: TransportKind::Acp,
                auth_source: selection_a.auth_source.clone(),
                auth_source_revision: 1,
                adapter_id: AcpAdapterId::parse("codex").unwrap(),
                adapter_version: "0.10.0".to_string(),
                adapter_compatibility_identity: "codex:0.10.0".to_string(),
                native_session_id: Some(source_native_id.to_string()),
                native_state_home_id: NativeStateHomeId::new(),
                provider_resume_identity: Some("acp-session-resume-v1".to_string()),
                process_spawn_fingerprint: "fp".to_string(),
                session_runtime_config_state: SessionRuntimeConfigState::default(),
                capability_snapshot: None,
                restore_compatibility_key: None,
                last_context_sequence: 2,
                last_summary_sequence: 0,
                context_bridge_version: 1,
                activation_generation: 1,
                binding_state: BindingState::Current,
                created_by_switch_id: None,
                created_at_ms: 100,
                updated_at_ms: 200,
            };
            RuntimeBindingRepository::insert(&conn_a, &binding_a).unwrap();
        }

        let bundle = manager_a
            .export_session_clone_bundle(SessionCloneExportRequest {
                session_ids: vec![created.id.clone()],
                include_native_artifacts: true,
                max_inline_artifact_bytes: None,
            })
            .await
            .expect("export bundle");
        assert_eq!(bundle.sessions.len(), 1);
        let exported = &bundle.sessions[0];
        assert!(exported.provider_hint.is_some());
        assert!(matches!(
            exported.native_artifact,
            Some(NativeSessionCloneArtifact::CodexRollout { .. })
        ));
        assert!(matches!(
            &exported.timeline_items[1].payload,
            TimelinePayload::AgentMessage(msg) if msg.is_final
        ));

        let mapped_selection_b = SessionRuntimeSelection {
            agent_id: codex.clone(),
            auth_source: RuntimeAuthSource::provider_profile(profile_id_b.clone()),
            model: RuntimeModelSelection::explicit("gpt-5.4"),
            reasoning_effort: Some("high".to_string()),
            mode_id: None,
            config_values: BTreeMap::new(),
        };

        let import_result = manager_b
            .import_session_clone_bundle(SessionCloneImportRequest {
                source_workspace_root: bundle.source_workspace_root.clone(),
                target_workspace_root: dst_ws.to_string_lossy().into_owned(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                sessions: vec![ImportCloneSessionEntry {
                    session: exported.clone(),
                    mapped_runtime_selection: Some(mapped_selection_b.clone()),
                }],
                root_map: None,
                rewrite_prose: false,
            })
            .await
            .expect("import bundle");

        assert_eq!(import_result.imported_sessions.len(), 1);
        let mapping = &import_result.imported_sessions[0];
        assert_ne!(mapping.target_session.id, created.id);
        assert!(mapping.native_state_restorable);

        let conn_b = vibex_db::open_database(&dst_db).unwrap();
        let bindings_b =
            RuntimeBindingRepository::list_by_session(&conn_b, &mapping.target_session.id).unwrap();
        assert_eq!(bindings_b.len(), 1);
        assert_eq!(bindings_b[0].binding_state, BindingState::Inactive);
        assert_eq!(
            bindings_b[0].provider_resume_identity.as_deref(),
            Some(CLONED_SESSION_RESUME_IDENTITY)
        );
        assert_eq!(bindings_b[0].last_context_sequence, 2);
        let new_native_id = bindings_b[0].native_session_id.as_deref().unwrap();
        assert_ne!(new_native_id, source_native_id);

        let canonical_dst_ws = dst_ws.canonicalize().unwrap();
        let dst_profile_codex_home = dst_db
            .parent()
            .unwrap()
            .join("runtime")
            .join("codex-profiles")
            .join(profile_id_b.as_str())
            .join(workspace_projection_key(&canonical_dst_ws));
        let (written_rollout, _) =
            find_codex_rollout_in_home(&dst_profile_codex_home, new_native_id)
                .expect("rewritten rollout exists in target codex profile home");
        let rewritten_text = fs::read_to_string(written_rollout).unwrap();
        assert!(rewritten_text.contains(new_native_id));
        assert!(!rewritten_text.contains(source_native_id));
        let rewritten_lines: Vec<Value> = rewritten_text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            rewritten_lines[1]["payload"]["cwd"].as_str(),
            Some(format!("{}/sub", canonical_dst_ws.to_string_lossy()).as_str())
        );
    }

    #[tokio::test]
    async fn import_session_clone_bundle_creates_missing_target_directory_and_rejects_files() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("target.db");
        let manager = AgentManager::new(&db_path).unwrap();
        let missing_nested_ws = dir.path().join("nested").join("new-workspace");
        assert!(!missing_nested_ws.exists());

        let exported_session = ExportedCloneSession {
            source_session_id: VibexSessionId::parse("session_src_missing_ws").unwrap(),
            title: "Auto Create Target Workspace".to_string(),
            agent_id: AgentId::parse("codex").unwrap(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            created_at_ms: 100,
            updated_at_ms: 200,
            last_message_at_ms: 200,
            archived_at_ms: None,
            runtime_selection: None,
            provider_hint: None,
            timeline_items: Vec::new(),
            native_artifact: None,
            native_artifact_omitted: false,
            source_workspace_root: None,
        };

        let result = manager
            .import_session_clone_bundle(SessionCloneImportRequest {
                source_workspace_root: "/source/missing-on-target".to_string(),
                target_workspace_root: missing_nested_ws.to_string_lossy().into_owned(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                sessions: vec![ImportCloneSessionEntry {
                    session: exported_session.clone(),
                    mapped_runtime_selection: None,
                }],
                root_map: None,
                rewrite_prose: false,
            })
            .await
            .expect("import should auto-create missing target workspace directory");

        assert!(
            missing_nested_ws.is_dir(),
            "missing target workspace directory should be created automatically"
        );
        assert_eq!(
            PathBuf::from(&result.target_workspace_root),
            missing_nested_ws.canonicalize().unwrap()
        );
        assert_eq!(result.imported_sessions.len(), 1);

        let file_target = dir.path().join("not-a-directory");
        fs::write(&file_target, b"plain file").unwrap();
        let err = manager
            .import_session_clone_bundle(SessionCloneImportRequest {
                source_workspace_root: "/source/missing-on-target".to_string(),
                target_workspace_root: file_target.to_string_lossy().into_owned(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                sessions: vec![ImportCloneSessionEntry {
                    session: exported_session,
                    mapped_runtime_selection: None,
                }],
                root_map: None,
                rewrite_prose: false,
            })
            .await
            .expect_err("existing regular file must be rejected as workspace root");
        assert_eq!(err.code, "workspace_root_not_directory");
    }

    #[tokio::test]
    async fn export_and_import_bundle_migrates_antigravity_conversation_wal_safely_and_prunes_gen_metadata()
     {
        let base_dir = tempfile::tempdir().expect("tempdir");
        let src_db = base_dir.path().join("instance-a").join("vibex.db");
        let dst_db = base_dir.path().join("instance-b").join("vibex.db");
        fs::create_dir_all(src_db.parent().unwrap()).unwrap();
        fs::create_dir_all(dst_db.parent().unwrap()).unwrap();

        let src_ws = base_dir.path().join("ws-a");
        let dst_ws = base_dir.path().join("ws-b");
        fs::create_dir_all(&src_ws).unwrap();
        fs::create_dir_all(&dst_ws).unwrap();

        let src_gemini_home = base_dir.path().join("gemini-home-a");
        let dst_gemini_home = base_dir.path().join("gemini-home-b");
        let src_conv_dir = antigravity_conversations_dir(&src_gemini_home);
        fs::create_dir_all(&src_conv_dir).unwrap();

        let manager_a = AgentManager::new(&src_db).expect("manager a");
        let manager_b = AgentManager::new(&dst_db).expect("manager b");

        let antigravity = AgentId::parse("antigravity").unwrap();
        let seed_profile = |db: &Path, gemini_home: &Path, name: &str| -> ProviderProfileId {
            let conn = vibex_db::open_database(db).unwrap();
            let acp_config_json = json!({
                "env": [{ "key": "GEMINI_HOME", "value": gemini_home.to_string_lossy() }]
            })
            .to_string();
            let profile =
                ProviderProfileRepository::from_create_request(ProviderProfileCreateRequest {
                    agent_id: Some(antigravity.clone()),
                    kind: ProviderKind::Acp,
                    display_name: name.to_string(),
                    account_alias: None,
                    base_url: None,
                    default_model: Some("gemini-4-neon-xhigh".to_string()),
                    small_model: None,
                    large_model: None,
                    configured_models: vec![ProviderConfiguredModel {
                        id: "gemini-4-neon-xhigh".to_string(),
                        display_name: Some("Gemini".to_string()),
                        enabled: true,
                        wire_api: None,
                        capabilities: Default::default(),
                    }],
                    reasoning_effort: None,
                    sandbox_defaults: None,
                    network_defaults: None,
                    permission_defaults: None,
                    provider_options: Some(vibex_core::ProviderOptions {
                        schema_version: 1,
                        entries: vec![vibex_core::ProviderBindingMetadata {
                            key: "acp_config_json".to_string(),
                            value: acp_config_json,
                        }],
                    }),
                    secret_references: Vec::new(),
                });
            ProviderProfileRepository::insert(&conn, &profile).unwrap();
            profile.id
        };
        let profile_id_a = seed_profile(&src_db, &src_gemini_home, "Antigravity A");
        let profile_id_b = seed_profile(&dst_db, &dst_gemini_home, "Antigravity B");

        let source_native_id = "bf0597b0-4537-48bf-9216-b73b0ffecc9a";
        let src_conv_db_path = src_conv_dir.join(format!("{source_native_id}.db"));
        // Keep an open WAL-mode writer connection with an active WAL frame so
        // export must capture WAL state cleanly via `VACUUM INTO`.
        let live_writer = Connection::open(&src_conv_db_path).unwrap();
        live_writer
            .execute_batch(
                "
                PRAGMA journal_mode = WAL;
                PRAGMA wal_autocheckpoint = 0;
                CREATE TABLE steps (
                    step_idx INTEGER PRIMARY KEY,
                    step_json TEXT NOT NULL
                );
                CREATE TABLE trajectory_meta (
                    id INTEGER PRIMARY KEY,
                    trajectory_id TEXT NOT NULL,
                    cascade_id TEXT NOT NULL
                );
                CREATE TABLE gen_metadata (
                    gen_idx INTEGER PRIMARY KEY,
                    payload TEXT NOT NULL
                );
                CREATE TABLE trajectory_metadata_blob (
                    id TEXT PRIMARY KEY,
                    data BLOB
                );
                INSERT INTO trajectory_meta (id, trajectory_id, cascade_id)
                VALUES (1, 'bf0597b0-4537-48bf-9216-b73b0ffecc9a', 'bf0597b0-4537-48bf-9216-b73b0ffecc9a');
                INSERT INTO steps (step_idx, step_json) VALUES (0, '{\"type\":\"USER_INPUT\",\"text\":\"readme\"}');
                INSERT INTO steps (step_idx, step_json) VALUES (1, '{\"type\":\"PLANNER_RESPONSE\",\"text\":\"wal-step-body\"}');
                ",
            )
            .unwrap();
        let mut src_meta_blob = Vec::new();
        encode_protobuf_string_field(6, source_native_id, &mut src_meta_blob);
        encode_protobuf_string_field(
            7,
            &antigravity_workspace_file_uri(&src_ws.to_string_lossy()),
            &mut src_meta_blob,
        );
        encode_protobuf_string_field(7, "file:///source/extra", &mut src_meta_blob);
        live_writer
            .execute(
                "INSERT INTO trajectory_metadata_blob (id, data) VALUES ('main', ?1)",
                params![src_meta_blob],
            )
            .unwrap();
        let bloated_prompt_dump = "A".repeat(256 * 1024);
        live_writer
            .execute(
                "INSERT INTO gen_metadata (gen_idx, payload) VALUES (0, ?1)",
                params![bloated_prompt_dump],
            )
            .unwrap();
        fs::write(
            src_conv_dir.join(format!("{source_native_id}.meta")),
            json!({
                "cwd": src_ws.to_string_lossy(),
                "additional_directories": ["/source/extra"],
                "model_id": "gemini-4-neon-xhigh",
                "mode_id": "yolo",
                "tool_filter": "default",
                "allowed_tools_workspace": ["run_command"],
                "allowed_tool_calls": ["bash"],
                "allowed_tools": ["edit_file"],
            })
            .to_string(),
        )
        .unwrap();

        let created = {
            let conn = manager_a.open_migrated().unwrap();
            let (project, workspace) =
                WorkspaceRepository::ensure(&conn, &src_ws, WorkspaceMode::CurrentCheckout)
                    .unwrap();
            let session = AgentSession {
                id: VibexSessionId::new(),
                title: "readme".to_string(),
                project_id: project.id,
                workspace_id: workspace.id,
                workspace_root: workspace.root_path,
                workspace_mode: WorkspaceMode::CurrentCheckout,
                agent_id: antigravity.clone(),
                transport: SessionTransport::Acp,
                terminal: None,
                tools: SessionToolSettings::default(),
                state: AgentSessionState::Idle,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms: 1_700_000_000_000,
                updated_at_ms: 1_700_000_050_000,
                last_message_at_ms: 1_700_000_020_000,
                archived_at_ms: None,
                deleted_at_ms: None,
            };
            SessionRepository::insert(&conn, &session).unwrap();
            session
        };

        {
            let mut conn_a = vibex_db::open_database(&src_db).unwrap();
            TimelineRepository::append(
                &mut conn_a,
                &created.id,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "readme".to_string(),
                    ..Default::default()
                }),
                None,
                None,
                TimelineRedactionState::None,
            )
            .unwrap();
            TimelineRepository::append(
                &mut conn_a,
                &created.id,
                TimelineSource::Agent,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "readme summary".to_string(),
                    is_final: true,
                }),
                None,
                None,
                TimelineRedactionState::None,
            )
            .unwrap();

            let selection_a = SessionRuntimeSelection {
                agent_id: antigravity.clone(),
                auth_source: RuntimeAuthSource::provider_profile(profile_id_a.clone()),
                model: RuntimeModelSelection::explicit("gemini-4-neon-xhigh"),
                reasoning_effort: None,
                mode_id: Some("yolo".to_string()),
                config_values: BTreeMap::new(),
            };
            SessionCloneRepository::upsert_runtime_hint(&conn_a, &created.id, &selection_a)
                .unwrap();

            let binding_a = RuntimeBinding {
                binding_id: RuntimeBindingId::new(),
                session_id: created.id.clone(),
                agent_id: antigravity.clone(),
                transport_kind: TransportKind::Acp,
                auth_source: selection_a.auth_source.clone(),
                auth_source_revision: 1,
                adapter_id: AcpAdapterId::parse("antigravity").unwrap(),
                adapter_version: "1.5.2".to_string(),
                adapter_compatibility_identity: "antigravity:1.5.2".to_string(),
                native_session_id: Some(source_native_id.to_string()),
                native_state_home_id: NativeStateHomeId::new(),
                provider_resume_identity: Some("acp-session-resume-v1".to_string()),
                process_spawn_fingerprint: "fp".to_string(),
                session_runtime_config_state: SessionRuntimeConfigState::default(),
                capability_snapshot: None,
                restore_compatibility_key: None,
                last_context_sequence: 2,
                last_summary_sequence: 0,
                context_bridge_version: 1,
                activation_generation: 1,
                binding_state: BindingState::Current,
                created_by_switch_id: None,
                created_at_ms: 100,
                updated_at_ms: 200,
            };
            RuntimeBindingRepository::insert(&conn_a, &binding_a).unwrap();
        }

        let bundle = manager_a
            .export_session_clone_bundle(SessionCloneExportRequest {
                session_ids: vec![created.id.clone()],
                include_native_artifacts: true,
                max_inline_artifact_bytes: None,
            })
            .await
            .expect("export antigravity bundle");
        drop(live_writer);

        assert_eq!(bundle.sessions.len(), 1);
        let exported = &bundle.sessions[0];
        assert!(!exported.native_artifact_omitted);
        assert!(matches!(
            exported.native_artifact,
            Some(NativeSessionCloneArtifact::AntigravityConversation { .. })
        ));

        let mapped_selection_b = SessionRuntimeSelection {
            agent_id: antigravity.clone(),
            auth_source: RuntimeAuthSource::provider_profile(profile_id_b.clone()),
            model: RuntimeModelSelection::explicit("gemini-4-neon-xhigh"),
            reasoning_effort: None,
            mode_id: Some("yolo".to_string()),
            config_values: BTreeMap::new(),
        };
        let import_result = manager_b
            .import_session_clone_bundle(SessionCloneImportRequest {
                source_workspace_root: bundle.source_workspace_root.clone(),
                target_workspace_root: dst_ws.to_string_lossy().into_owned(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                sessions: vec![ImportCloneSessionEntry {
                    session: exported.clone(),
                    mapped_runtime_selection: Some(mapped_selection_b),
                }],
                root_map: None,
                rewrite_prose: false,
            })
            .await
            .expect("import antigravity bundle");

        assert_eq!(import_result.imported_sessions.len(), 1);
        let mapping = &import_result.imported_sessions[0];
        assert!(mapping.native_state_restorable);

        let conn_b = vibex_db::open_database(&dst_db).unwrap();
        let bindings_b =
            RuntimeBindingRepository::list_by_session(&conn_b, &mapping.target_session.id).unwrap();
        assert_eq!(bindings_b.len(), 1);
        assert_eq!(bindings_b[0].binding_state, BindingState::Inactive);
        assert_eq!(
            bindings_b[0].provider_resume_identity.as_deref(),
            Some(CLONED_SESSION_RESUME_IDENTITY)
        );
        assert_eq!(bindings_b[0].last_context_sequence, 2);
        let new_native_id = bindings_b[0].native_session_id.as_deref().unwrap();
        assert_ne!(new_native_id, source_native_id);

        let dst_conv_dir = antigravity_conversations_dir(&dst_gemini_home);
        let imported_db = dst_conv_dir.join(format!("{new_native_id}.db"));
        let imported_meta = dst_conv_dir.join(format!("{new_native_id}.meta"));
        assert!(imported_db.is_file());
        assert!(imported_meta.is_file());

        let dst_conv_conn = Connection::open(&imported_db).unwrap();
        let steps_count: i64 = dst_conv_conn
            .query_row("SELECT COUNT(*) FROM steps", [], |row| row.get(0))
            .unwrap();
        assert_eq!(steps_count, 2);
        let wal_step: String = dst_conv_conn
            .query_row(
                "SELECT step_json FROM steps WHERE step_idx = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(wal_step.contains("wal-step-body"));
        let gen_meta_count: i64 = dst_conv_conn
            .query_row("SELECT COUNT(*) FROM gen_metadata", [], |row| row.get(0))
            .unwrap();
        assert_eq!(gen_meta_count, 0, "ephemeral gen_metadata should be pruned");
        let (traj_id, cascade_id): (String, String) = dst_conv_conn
            .query_row(
                "SELECT trajectory_id, cascade_id FROM trajectory_meta WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(traj_id, new_native_id);
        assert_eq!(cascade_id, new_native_id);

        let rewritten_blob: Vec<u8> = dst_conv_conn
            .query_row(
                "SELECT data FROM trajectory_metadata_blob WHERE id = 'main'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let expected_dst_uri =
            antigravity_workspace_file_uri(&dst_ws.canonicalize().unwrap().to_string_lossy());
        let mut expected_blob = Vec::new();
        encode_protobuf_string_field(6, new_native_id, &mut expected_blob);
        encode_protobuf_string_field(7, &expected_dst_uri, &mut expected_blob);
        assert_eq!(
            rewritten_blob, expected_blob,
            "trajectory_metadata_blob must rewrite cascade_id and replace all workspace_uris with target workspace URI"
        );

        let meta_val: Value =
            serde_json::from_str(&fs::read_to_string(&imported_meta).unwrap()).unwrap();
        assert_eq!(
            meta_val.get("cwd").and_then(Value::as_str),
            Some(dst_ws.canonicalize().unwrap().to_string_lossy().as_ref())
        );
        assert_eq!(
            meta_val
                .get("additional_directories")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(0)
        );
        assert_eq!(
            meta_val.get("model_id").and_then(Value::as_str),
            Some("gemini-4-neon-xhigh")
        );
        assert_eq!(
            meta_val.get("mode_id").and_then(Value::as_str),
            Some("yolo")
        );
        assert_eq!(
            meta_val.get("tool_filter").and_then(Value::as_str),
            Some("default")
        );
        assert!(meta_val.get("allowed_tools_workspace").is_none());
        assert!(meta_val.get("allowed_tool_calls").is_none());
        assert!(meta_val.get("allowed_tools").is_none());
    }

    #[test]
    fn antigravity_trajectory_metadata_blob_rewrites_ids_and_workspace_uris_preserving_other_fields()
     {
        assert_eq!(
            antigravity_workspace_file_uri("/home/ubuntu/tmp/"),
            "file:///home/ubuntu/tmp"
        );
        assert_eq!(
            antigravity_workspace_file_uri("/home/ubuntu/my project/中文"),
            "file:///home/ubuntu/my%20project/%E4%B8%AD%E6%96%87"
        );
        assert_eq!(
            antigravity_workspace_file_uri(r"C:\Users\dev\repo"),
            "file:///C:/Users/dev/repo"
        );

        // Build a blob with extra fields (field 4 string, field 5 string, field 6 old UUID,
        // repeated field 7 source URIs, field 17 varint = 1) to mirror real Antigravity DBs.
        let mut original = Vec::new();
        encode_protobuf_string_field(4, "subagent-spec", &mut original);
        encode_protobuf_string_field(5, "parent-uuid", &mut original);
        encode_protobuf_string_field(6, "96b7449b-4c6c-426d-9771-04b3f163888a", &mut original);
        encode_protobuf_string_field(7, "file:///home/dev/workspace/vibex", &mut original);
        encode_protobuf_string_field(7, "file:///home/dev/other", &mut original);
        encode_protobuf_varint(17 << 3, &mut original);
        encode_protobuf_varint(1, &mut original);

        let rewritten = rewrite_antigravity_trajectory_metadata_blob(
            &original,
            "e0d807ac-69f3-47a0-92ce-c1d1688a0c7c",
            "file:///home/ubuntu/tmp",
        )
        .expect("valid protobuf blob should rewrite cleanly");

        let mut expected = Vec::new();
        encode_protobuf_string_field(4, "subagent-spec", &mut expected);
        encode_protobuf_string_field(5, "parent-uuid", &mut expected);
        encode_protobuf_string_field(6, "e0d807ac-69f3-47a0-92ce-c1d1688a0c7c", &mut expected);
        encode_protobuf_string_field(7, "file:///home/ubuntu/tmp", &mut expected);
        encode_protobuf_varint(17 << 3, &mut expected);
        encode_protobuf_varint(1, &mut expected);
        assert_eq!(rewritten, expected);

        // Malformed wire bytes return None rather than corrupting data.
        assert!(
            rewrite_antigravity_trajectory_metadata_blob(
                &[0x3a, 0xff, 0x01],
                "new-id",
                "file:///dst"
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn import_antigravity_conversation_rejects_corrupt_or_oversized_payloads_and_falls_back()
    {
        let dir = tempfile::tempdir().unwrap();
        let gemini_home = dir.path().join("gemini-home");

        let bad_b64 = import_antigravity_conversation_into_home(
            "!!!not-base64!!!",
            None,
            "/dst/ws",
            &gemini_home,
        )
        .expect_err("invalid base64 must be rejected");
        assert_eq!(bad_b64.code, "session_clone_antigravity_base64_invalid");

        let non_sqlite_compressed = zstd::bulk::compress(b"not a sqlite file at all", 3).unwrap();
        let non_sqlite_b64 =
            base64::engine::general_purpose::STANDARD.encode(&non_sqlite_compressed);
        let bad_magic = import_antigravity_conversation_into_home(
            &non_sqlite_b64,
            None,
            "/dst/ws",
            &gemini_home,
        )
        .expect_err("non-SQLite payload must be rejected");
        assert_eq!(bad_magic.code, "session_clone_antigravity_sqlite_invalid");

        // A highly compressible payload that expands past MAX_ANTIGRAVITY_DECOMPRESSED_DB_BYTES
        // must be stopped by the bounded zstd reader without allocating the full bomb in memory.
        let mut bomb_encoder = zstd::stream::write::Encoder::new(Vec::new(), 1).unwrap();
        let zero_block = vec![0u8; 64 * 1024];
        let mut written = 0usize;
        while written <= MAX_ANTIGRAVITY_DECOMPRESSED_DB_BYTES {
            bomb_encoder.write_all(&zero_block).unwrap();
            written += zero_block.len();
        }
        let bomb_compressed = bomb_encoder.finish().unwrap();
        let bomb_b64 = base64::engine::general_purpose::STANDARD.encode(&bomb_compressed);
        let too_large =
            import_antigravity_conversation_into_home(&bomb_b64, None, "/dst/ws", &gemini_home)
                .expect_err("over-limit decompressed payload must be rejected");
        assert_eq!(too_large.code, "session_clone_antigravity_db_too_large");

        // Bundle-level import must still succeed and fall back to ContextBridgeService
        // (`native_state_restorable == false`) when the native artifact is corrupt.
        let db_path = dir.path().join("target.db");
        let manager = AgentManager::new(&db_path).unwrap();
        let dst_ws = dir.path().join("ws");
        fs::create_dir_all(&dst_ws).unwrap();
        let exported_session = ExportedCloneSession {
            source_session_id: VibexSessionId::parse("session_src_corrupt_agy").unwrap(),
            title: "Corrupt Artifact Fallback".to_string(),
            agent_id: AgentId::parse("antigravity").unwrap(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            created_at_ms: 100,
            updated_at_ms: 200,
            last_message_at_ms: 200,
            archived_at_ms: None,
            runtime_selection: None,
            provider_hint: None,
            timeline_items: Vec::new(),
            native_artifact: Some(NativeSessionCloneArtifact::AntigravityConversation {
                sqlite_zstd_base64: non_sqlite_b64,
                sidecar_meta_json: None,
            }),
            native_artifact_omitted: false,
            source_workspace_root: None,
        };
        let result = manager
            .import_session_clone_bundle(SessionCloneImportRequest {
                source_workspace_root: "/source/ws".to_string(),
                target_workspace_root: dst_ws.to_string_lossy().into_owned(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                sessions: vec![ImportCloneSessionEntry {
                    session: exported_session,
                    mapped_runtime_selection: None,
                }],
                root_map: None,
                rewrite_prose: false,
            })
            .await
            .expect("corrupt native artifact should degrade cleanly without failing import");
        assert_eq!(result.imported_sessions.len(), 1);
        assert!(!result.imported_sessions[0].native_state_restorable);
    }

    #[test]
    fn zstd_long_distance_deduplicates_widely_spaced_snapshots() {
        // Simulate two identical 5 MiB pseudo-random blobs separated by a 4 MiB
        // distinct block (> default 2-4 MiB zstd window, well within window_log=27).
        let mut repeated = vec![0u8; 5 * 1024 * 1024];
        let mut state: u64 = 0x1234_5678_9abc_def0;
        for byte in &mut repeated {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            *byte = (state >> 56) as u8;
        }
        let mut raw = Vec::with_capacity(14 * 1024 * 1024);
        raw.extend_from_slice(&repeated);
        raw.extend(std::iter::repeat_n(0x42u8, 4 * 1024 * 1024));
        raw.extend_from_slice(&repeated);

        let compressed = compress_zstd_long(&raw).expect("long-distance compress");
        // Both copies of the incompressible 5 MiB block should deduplicate down
        // to just over one copy (~5 MiB) instead of ~10 MiB.
        assert!(
            compressed.len() < 6 * 1024 * 1024,
            "expected long-distance match deduplication, got {} bytes",
            compressed.len()
        );
        let decoded =
            decompress_zstd_bounded(&compressed, 20 * 1024 * 1024).expect("bounded decompress");
        assert_eq!(decoded, raw);
    }

    #[tokio::test]
    async fn staged_chunk_transfer_roundtrips_export_download_upload_and_import() {
        let dir = tempfile::tempdir().unwrap();
        let src_db = dir.path().join("src.db");
        let dst_db = dir.path().join("dst.db");
        let manager_src = AgentManager::new(&src_db).unwrap();
        let manager_dst = AgentManager::new(&dst_db).unwrap();

        // Build an artifact larger than SESSION_CLONE_ARTIFACT_CHUNK_BYTES so
        // staging spans multiple chunks.
        let big_line = format!(
            "{{\"type\":\"user\",\"sessionId\":\"src-1\",\"cwd\":\"/src/ws\",\"text\":\"{}\"}}\n",
            "a".repeat(SESSION_CLONE_ARTIFACT_CHUNK_BYTES + 12_345)
        );
        let original = NativeSessionCloneArtifact::ClaudeTranscript {
            jsonl_utf8: big_line,
        };

        let staged_ref =
            stage_exported_native_artifact(&src_db, &original).expect("stage export artifact");
        let (export_transfer_id, total_bytes, total_chunks) = match staged_ref {
            NativeSessionCloneArtifact::StagedRef {
                transfer_id,
                total_bytes,
                total_chunks,
            } => (transfer_id, total_bytes, total_chunks),
            other => panic!("expected StagedRef, got {other:?}"),
        };
        assert!(total_chunks >= 2);
        assert!(total_bytes > SESSION_CLONE_ARTIFACT_CHUNK_BYTES);

        // Download every chunk from source and upload it to destination under a
        // fresh upload transfer_id.
        let upload_transfer_id = new_session_clone_transfer_id();
        let mut reassembled_download = Vec::with_capacity(total_bytes);
        for chunk_index in 0..total_chunks {
            let chunk = manager_src
                .download_session_clone_artifact_chunk(SessionCloneDownloadArtifactChunkRequest {
                    transfer_id: export_transfer_id.clone(),
                    chunk_index,
                })
                .await
                .expect("download chunk");
            assert_eq!(chunk.total_chunks, total_chunks);
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(&chunk.data_base64)
                .unwrap();
            reassembled_download.extend_from_slice(&decoded);

            let upload_res = manager_dst
                .upload_session_clone_artifact_chunk(SessionCloneUploadArtifactChunkRequest {
                    transfer_id: upload_transfer_id.clone(),
                    chunk_index,
                    total_chunks,
                    data_base64: chunk.data_base64,
                })
                .await
                .expect("upload chunk");
            assert_eq!(upload_res.received_chunks, chunk_index + 1);
            assert_eq!(upload_res.complete, chunk_index + 1 == total_chunks);
        }

        let downloaded_artifact: NativeSessionCloneArtifact =
            serde_json::from_slice(&reassembled_download).expect("decode downloaded artifact");
        assert_eq!(downloaded_artifact, original);

        let resolved = resolve_staged_native_artifact(&dst_db, &upload_transfer_id, total_chunks)
            .expect("resolve uploaded chunks");
        assert_eq!(resolved, original);

        // Consumed upload chunks must be cleaned up immediately.
        let staging_dir = session_clone_staging_dir(&dst_db);
        for chunk_index in 0..total_chunks {
            assert!(
                !staging_dir
                    .join(format!("{upload_transfer_id}.upload.{chunk_index}.part"))
                    .exists()
            );
        }
    }

    #[test]
    fn download_artifact_chunk_seeks_per_chunk_and_rejects_symlinks_and_oversized_upload_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("clone.db");

        // Stage a 3-chunk artifact and download chunks out of order to verify
        // seek-based slicing matches exact byte ranges.
        let payload = format!(
            "{{\"type\":\"user\",\"text\":\"{}\"}}\n",
            "z".repeat(SESSION_CLONE_ARTIFACT_CHUNK_BYTES * 2 + 123)
        );
        let original = NativeSessionCloneArtifact::ClaudeTranscript {
            jsonl_utf8: payload,
        };
        let expected_bytes = serde_json::to_vec(&original).unwrap();
        let staged = stage_exported_native_artifact(&db_path, &original).unwrap();
        let NativeSessionCloneArtifact::StagedRef {
            transfer_id,
            total_bytes,
            total_chunks,
        } = staged
        else {
            panic!("expected StagedRef");
        };
        assert_eq!(total_bytes, expected_bytes.len());
        assert_eq!(total_chunks, 3);

        for chunk_index in [2_u32, 0, 1] {
            let res = download_artifact_chunk_blocking(
                &db_path,
                SessionCloneDownloadArtifactChunkRequest {
                    transfer_id: transfer_id.clone(),
                    chunk_index,
                },
            )
            .expect("chunk download must succeed");
            assert_eq!(res.total_chunks, total_chunks);
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(&res.data_base64)
                .unwrap();
            let start = (chunk_index as usize) * SESSION_CLONE_ARTIFACT_CHUNK_BYTES;
            let end = (start + SESSION_CLONE_ARTIFACT_CHUNK_BYTES).min(expected_bytes.len());
            assert_eq!(decoded, expected_bytes[start..end]);
        }

        let oob = download_artifact_chunk_blocking(
            &db_path,
            SessionCloneDownloadArtifactChunkRequest {
                transfer_id: transfer_id.clone(),
                chunk_index: total_chunks,
            },
        )
        .unwrap_err();
        assert_eq!(oob.code, "session_clone_chunk_index_invalid");

        // Oversized upload chunk (> SESSION_CLONE_ARTIFACT_CHUNK_BYTES) is rejected.
        let staging_dir = session_clone_staging_dir(&db_path);
        let huge_transfer = new_session_clone_transfer_id();
        let huge_part = staging_dir.join(format!("{huge_transfer}.upload.0.part"));
        let file = File::create(&huge_part).unwrap();
        file.set_len((SESSION_CLONE_ARTIFACT_CHUNK_BYTES as u64) + 1)
            .unwrap();
        drop(file);
        let huge_err = resolve_staged_native_artifact(&db_path, &huge_transfer, 1).unwrap_err();
        assert_eq!(huge_err.code, "session_clone_native_artifact_too_large");

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            // Symlinked export file is rejected by download_artifact_chunk_blocking.
            let target = dir.path().join("outside.json");
            fs::write(&target, &expected_bytes).unwrap();
            let link_transfer = new_session_clone_transfer_id();
            let export_link = staging_dir.join(format!("{link_transfer}.export.json"));
            symlink(&target, &export_link).unwrap();
            let link_err = download_artifact_chunk_blocking(
                &db_path,
                SessionCloneDownloadArtifactChunkRequest {
                    transfer_id: link_transfer,
                    chunk_index: 0,
                },
            )
            .unwrap_err();
            assert_eq!(link_err.code, "session_clone_staged_artifact_not_found");

            // Symlinked upload part is rejected by resolve_staged_native_artifact.
            let upload_link_transfer = new_session_clone_transfer_id();
            let part_link = staging_dir.join(format!("{upload_link_transfer}.upload.0.part"));
            symlink(&target, &part_link).unwrap();
            let part_err =
                resolve_staged_native_artifact(&db_path, &upload_link_transfer, 1).unwrap_err();
            assert_eq!(part_err.code, "session_clone_staged_chunk_missing");
        }
    }

    #[test]
    fn bounded_non_symlink_export_readers_enforce_caps_and_reject_symlinks() {
        let dir = tempfile::tempdir().unwrap();

        // Direct bounded reader tests: exact limit succeeds, limit+1 fails TooLarge,
        // directory fails Io, and symlink fails Io.
        let exact_path = dir.path().join("exact.txt");
        fs::write(&exact_path, "12345").unwrap();
        assert_eq!(
            read_non_symlink_regular_file_utf8_bounded(&exact_path, 5),
            Ok("12345".to_string())
        );
        assert_eq!(
            read_non_symlink_regular_file_utf8_bounded(&exact_path, 4),
            Err(BoundedFileReadError::TooLarge)
        );
        let sub_dir = dir.path().join("subdir");
        fs::create_dir(&sub_dir).unwrap();
        assert_eq!(
            read_non_symlink_regular_file_bytes_bounded(&sub_dir, 1024),
            Err(BoundedFileReadError::Io)
        );

        let profile_with_env = |agent_id: &str, key: &str, value: &Path| {
            let acp_config = json!({"env": [{
                "key": key,
                "value": value.to_string_lossy(),
            }]});
            ProviderProfileRepository::from_create_request(ProviderProfileCreateRequest {
                agent_id: Some(AgentId::parse(agent_id).unwrap()),
                kind: ProviderKind::Acp,
                display_name: "Test Profile".to_string(),
                account_alias: None,
                base_url: None,
                default_model: None,
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(vibex_core::ProviderOptions {
                    schema_version: 1,
                    entries: vec![vibex_core::ProviderBindingMetadata {
                        key: "acp_config_json".to_string(),
                        value: acp_config.to_string(),
                    }],
                }),
                secret_references: Vec::new(),
            })
        };

        // 1. export_claude_transcript: oversized file maps to OmittedTooLarge.
        let claude_home = dir.path().join("claude-home");
        let claude_proj = claude_home.join("projects").join("proj-a");
        fs::create_dir_all(&claude_proj).unwrap();
        let claude_profile = profile_with_env("claude", "CLAUDE_CONFIG_DIR", &claude_home);
        let huge_claude_id = "claude-huge-session";
        let huge_claude_file =
            File::create(claude_proj.join(format!("{huge_claude_id}.jsonl"))).unwrap();
        huge_claude_file
            .set_len((MAX_NATIVE_ARTIFACT_BYTES_PER_SESSION as u64) + 1)
            .unwrap();
        drop(huge_claude_file);
        assert!(matches!(
            export_claude_transcript(huge_claude_id, Some(&claude_profile)),
            NativeArtifactExport::OmittedTooLarge
        ));

        // 2. lookup_codex_thread_title: valid file returns title; oversized (>16 MiB) returns None.
        let codex_home = dir.path().join("codex-home");
        fs::create_dir_all(&codex_home).unwrap();
        let codex_id = "codex-thread-1";
        fs::write(
            codex_home.join("session_index.jsonl"),
            format!("{{\"id\":\"{codex_id}\",\"thread_name\":\"Bounded Title\"}}\n"),
        )
        .unwrap();
        assert_eq!(
            lookup_codex_thread_title(&codex_home, codex_id).as_deref(),
            Some("Bounded Title")
        );
        let huge_index = File::create(codex_home.join("session_index.jsonl")).unwrap();
        huge_index
            .set_len((MAX_CODEX_SESSION_INDEX_BYTES as u64) + 1)
            .unwrap();
        drop(huge_index);
        assert_eq!(lookup_codex_thread_title(&codex_home, codex_id), None);

        // 3. export_codex_rollout: oversized rollout maps to OmittedTooLarge.
        let codex_sessions_dir = codex_home.join("sessions").join("2026").join("01");
        fs::create_dir_all(&codex_sessions_dir).unwrap();
        let codex_profile = profile_with_env("codex", "CODEX_HOME", &codex_home);
        let huge_codex_id = "codex-huge-rollout";
        let huge_rollout =
            File::create(codex_sessions_dir.join(format!("rollout-2026-{huge_codex_id}.jsonl")))
                .unwrap();
        huge_rollout
            .set_len((MAX_NATIVE_ARTIFACT_BYTES_PER_SESSION as u64) + 1)
            .unwrap();
        drop(huge_rollout);
        let fake_db = dir.path().join("db").join("vibex.db");
        assert!(matches!(
            export_codex_rollout(
                &fake_db,
                &VibexSessionId::new(),
                huge_codex_id,
                dir.path(),
                Some(&codex_profile),
            ),
            NativeArtifactExport::OmittedTooLarge
        ));

        // 4. export_antigravity_conversation_from_home: oversized sidecar meta is omitted.
        let agy_home = dir.path().join("agy-home");
        let agy_conv_dir = agy_home
            .join(ANTIGRAVITY_CLI_DIR_NAME)
            .join(ANTIGRAVITY_CONVERSATIONS_DIR_NAME);
        fs::create_dir_all(&agy_conv_dir).unwrap();
        let agy_id = "agy-bounded-meta";
        let agy_db = agy_conv_dir.join(format!("{agy_id}.db"));
        {
            let conn = Connection::open(&agy_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE steps (step_idx INTEGER PRIMARY KEY, step_json TEXT);
                 INSERT INTO steps (step_idx, step_json) VALUES (0, '{\"kind\":\"user\"}');",
            )
            .unwrap();
        }
        let oversized_meta = File::create(agy_conv_dir.join(format!("{agy_id}.meta"))).unwrap();
        oversized_meta
            .set_len((MAX_ANTIGRAVITY_SIDECAR_META_BYTES as u64) + 1)
            .unwrap();
        drop(oversized_meta);
        match export_antigravity_conversation_from_home(dir.path(), &agy_home, agy_id) {
            NativeArtifactExport::Exported(
                NativeSessionCloneArtifact::AntigravityConversation {
                    sidecar_meta_json, ..
                },
            ) => {
                assert_eq!(
                    sidecar_meta_json, None,
                    "oversized sidecar .meta must be omitted"
                );
            }
            _ => panic!("expected Exported AntigravityConversation"),
        }

        // 5. Unix symlink rejection across Claude transcript, Codex rollout, Codex index,
        //    and Antigravity sidecar meta.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside = dir.path().join("outside-secret.jsonl");
            fs::write(
                &outside,
                "{\"id\":\"sym-codex\",\"thread_name\":\"Leaked\",\"type\":\"user\",\"text\":\"secret\"}\n",
            )
            .unwrap();

            assert!(read_non_symlink_regular_file_bytes_bounded(&outside, 1024).is_ok());
            let direct_link = dir.path().join("direct-link.txt");
            symlink(&outside, &direct_link).unwrap();
            assert_eq!(
                read_non_symlink_regular_file_bytes_bounded(&direct_link, 1024),
                Err(BoundedFileReadError::Io)
            );

            // Symlinked Claude transcript is refused.
            let sym_claude_id = "claude-symlink-session";
            symlink(&outside, claude_proj.join(format!("{sym_claude_id}.jsonl"))).unwrap();
            assert!(matches!(
                export_claude_transcript(sym_claude_id, Some(&claude_profile)),
                NativeArtifactExport::Missing
            ));

            // Symlinked Codex session_index.jsonl is refused.
            let sym_codex_home = dir.path().join("codex-sym-home");
            let sym_codex_sessions = sym_codex_home.join("sessions").join("2026");
            fs::create_dir_all(&sym_codex_sessions).unwrap();
            symlink(&outside, sym_codex_home.join("session_index.jsonl")).unwrap();
            assert_eq!(
                lookup_codex_thread_title(&sym_codex_home, "sym-codex"),
                None
            );

            // Symlinked Codex rollout is refused.
            let sym_codex_profile = profile_with_env("codex", "CODEX_HOME", &sym_codex_home);
            let sym_codex_id = "codex-symlink-rollout";
            symlink(
                &outside,
                sym_codex_sessions.join(format!("rollout-2026-{sym_codex_id}.jsonl")),
            )
            .unwrap();
            assert!(matches!(
                export_codex_rollout(
                    &fake_db,
                    &VibexSessionId::new(),
                    sym_codex_id,
                    dir.path(),
                    Some(&sym_codex_profile),
                ),
                NativeArtifactExport::Missing
            ));

            // Symlinked Antigravity sidecar .meta is ignored.
            let secret_meta = dir.path().join("secret-meta.json");
            fs::write(&secret_meta, "{\"cwd\":\"/secret\"}").unwrap();
            let agy_meta_path = agy_conv_dir.join(format!("{agy_id}.meta"));
            fs::remove_file(&agy_meta_path).unwrap();
            symlink(&secret_meta, &agy_meta_path).unwrap();
            match export_antigravity_conversation_from_home(dir.path(), &agy_home, agy_id) {
                NativeArtifactExport::Exported(
                    NativeSessionCloneArtifact::AntigravityConversation {
                        sidecar_meta_json, ..
                    },
                ) => {
                    assert_eq!(
                        sidecar_meta_json, None,
                        "symlinked sidecar .meta must be refused"
                    );
                }
                _ => panic!("expected Exported AntigravityConversation"),
            }
        }
    }
}
