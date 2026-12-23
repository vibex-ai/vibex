//! Cross-instance session clone contracts.
//!
//! These DTOs carry a bounded, single-project snapshot of one or more ACP
//! sessions between runtime authorities. Content-bearing fields (timeline
//! payloads, native transcripts, and provider endpoint metadata) are redacted
//! in [`std::fmt::Debug`] so structured logs and error traces never leak user
//! prompts or provider secrets.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::agent::{AgentSession, AgentSessionSafety, SessionToolSettings};
use crate::agent_config::AgentId;
use crate::error::{VibexError, VibexResult};
use crate::ids::{CorrelationId, ProjectId, ProviderProfileId, VibexSessionId, WorkspaceId};
use crate::path_rewrite::{MAX_PATH_REWRITE_PAIRS, PathRewriteMap};
use crate::runtime::SessionRuntimeSelection;
use crate::timeline::{
    TimelinePayload, TimelineRedactionState, TimelineSource, TurnExecutionAttribution,
};
use crate::workspace::WorkspaceMode;

/// Maximum number of sessions carried in one export/import RPC call.
///
/// Larger selections (for example an entire project) are chunked by the client
/// orchestrator into batches within this limit so individual WebSocket / Relay
/// frames stay bounded.
pub const MAX_CLONE_SESSIONS_PER_BUNDLE: usize = 32;

/// Maximum UTF-8 byte size for a single session's native state artifact.
///
/// When an Agent's native transcript exceeds this threshold, the exporter omits
/// the native artifact and sets [`ExportedCloneSession::native_artifact_omitted`]
/// so the target instance falls back to `ContextBridgeService` on first prompt
/// instead of exhausting transport memory.
pub const MAX_NATIVE_ARTIFACT_BYTES_PER_SESSION: usize = 16 * 1024 * 1024;

/// Maximum serialized native artifact size carried inline inside a single
/// remote RPC envelope. Artifacts above this threshold are transferred in
/// bounded chunks via `UploadSessionCloneArtifactChunk` /
/// `DownloadSessionCloneArtifactChunk` so Relay WebSocket frames stay below the
/// 2 MiB default frame ceiling.
pub const SESSION_CLONE_INLINE_ARTIFACT_MAX_BYTES: usize = 768 * 1024;

/// Maximum raw byte length of a single chunk when transferring a staged native
/// session clone artifact across a remote RPC connection.
pub const SESSION_CLONE_ARTIFACT_CHUNK_BYTES: usize = 512 * 1024;

/// Maximum number of chunks permitted for a single staged native artifact.
pub const MAX_SESSION_CLONE_ARTIFACT_CHUNKS: u32 = 64;

/// Maximum timeline entries exported for a single cloned session.
pub const MAX_CLONE_TIMELINE_ITEMS_PER_SESSION: usize = 5_000;

/// Marker recorded on `RuntimeBinding::provider_resume_identity` for an
/// inactive binding seeded from a migrated native session artifact.
pub const CLONED_SESSION_RESUME_IDENTITY: &str = "acp-session-clone-v1";

/// Diagnostic key attached to `session_runtime_selection_uninitialized` when a
/// cloned session carries a pre-mapped [`SessionRuntimeSelection`] hint.
pub const CLONED_PREFERRED_RUNTIME_SELECTION_DIAGNOSTIC: &str = "preferredRuntimeSelectionJson";

/// Generates a fresh UUIDv4 transfer identifier for staged session-clone
/// artifact chunk transfers.
pub fn new_session_clone_transfer_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCloneExportRequest {
    pub session_ids: Vec<VibexSessionId>,
    #[serde(default = "default_true")]
    pub include_native_artifacts: bool,
    /// Optional inline size ceiling in bytes for native artifacts. When set
    /// (for example by remote clients over Relay), artifacts larger than this
    /// threshold are staged on the exporter runtime and returned as
    /// [`NativeSessionCloneArtifact::StagedRef`] for chunked download.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_inline_artifact_bytes: Option<usize>,
}

const fn default_true() -> bool {
    true
}

const fn default_workspace_mode() -> WorkspaceMode {
    WorkspaceMode::CurrentCheckout
}

impl SessionCloneExportRequest {
    pub fn validate(&self) -> VibexResult<()> {
        if self.session_ids.is_empty() {
            return Err(VibexError::validation(
                "session_clone_empty_selection",
                "At least one session must be selected for cloning",
            ));
        }
        if self.session_ids.len() > MAX_CLONE_SESSIONS_PER_BUNDLE {
            return Err(VibexError::validation(
                "session_clone_bundle_too_large",
                format!(
                    "A clone bundle may contain at most {MAX_CLONE_SESSIONS_PER_BUNDLE} sessions"
                ),
            ));
        }
        Ok(())
    }
}

/// Non-secret metadata describing the source session's Provider Profile so the
/// client orchestrator can match or recreate an equivalent profile on the
/// target runtime.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneProviderProfileHint {
    pub provider_profile_id: ProviderProfileId,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub configured_models: Vec<String>,
}

impl fmt::Debug for CloneProviderProfileHint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CloneProviderProfileHint")
            .field("provider_profile_id", &self.provider_profile_id)
            .field("display_name", &self.display_name)
            .field("has_base_url", &self.base_url.is_some())
            .field("protocol", &self.protocol)
            .field("configured_model_count", &self.configured_models.len())
            .finish()
    }
}

const fn default_redaction_state() -> TimelineRedactionState {
    TimelineRedactionState::None
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClonedTimelineEntry {
    pub source: TimelineSource,
    pub payload: TimelinePayload,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<CorrelationId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_correlation_id: Option<String>,
    #[serde(default = "default_redaction_state")]
    pub redaction_state: TimelineRedactionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_attribution: Option<TurnExecutionAttribution>,
}

impl fmt::Debug for ClonedTimelineEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClonedTimelineEntry")
            .field("source", &self.source)
            .field("created_at_ms", &self.created_at_ms)
            .field("redaction_state", &self.redaction_state)
            .field("payload", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeClonedPart {
    pub id: String,
    pub time_created: i64,
    pub time_updated: i64,
    pub data_json: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeClonedMessage {
    pub id: String,
    pub time_created: i64,
    pub time_updated: i64,
    pub data_json: String,
    pub parts: Vec<OpenCodeClonedPart>,
}

/// Bounded native Agent state artifact carried alongside the Vibex timeline so
/// `session/resume` or `session/load` on the target instance can preserve the
/// upstream LLM prompt cache prefix.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NativeSessionCloneArtifact {
    ClaudeTranscript {
        jsonl_utf8: String,
    },
    CodexRollout {
        /// Relative path below `sessions/` (for example `2026/11/25`).
        relative_date_dir: String,
        rollout_jsonl_utf8: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_title: Option<String>,
    },
    OpenCodeSession {
        slug: String,
        title: String,
        version: String,
        time_created: i64,
        time_updated: i64,
        messages: Vec<OpenCodeClonedMessage>,
    },
    /// Zstd-compressed, base64-encoded snapshot of an Antigravity conversation
    /// SQLite database (with ephemeral `gen_metadata` prompt dumps pruned) plus
    /// its optional `.meta` sidecar JSON.
    AntigravityConversation {
        sqlite_zstd_base64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sidecar_meta_json: Option<String>,
    },
    /// Zstd-compressed, base64-encoded structured JSON payload carrying native
    /// session state for Agents outside the legacy four-variant schema.
    AgentNativePayload {
        agent_id: String,
        format_version: u32,
        payload_zstd_base64: String,
    },
    /// Reference to a large serialized [`NativeSessionCloneArtifact`] staged on
    /// the local/remote runtime for bounded chunked transfer over Relay.
    StagedRef {
        transfer_id: String,
        total_bytes: usize,
        total_chunks: u32,
    },
}

impl NativeSessionCloneArtifact {
    pub fn approx_byte_len(&self) -> usize {
        match self {
            Self::ClaudeTranscript { jsonl_utf8 } => jsonl_utf8.len(),
            Self::CodexRollout {
                relative_date_dir,
                rollout_jsonl_utf8,
                thread_title,
            } => {
                relative_date_dir.len()
                    + rollout_jsonl_utf8.len()
                    + thread_title.as_ref().map_or(0, String::len)
            }
            Self::OpenCodeSession {
                slug,
                title,
                version,
                messages,
                ..
            } => {
                slug.len()
                    + title.len()
                    + version.len()
                    + messages
                        .iter()
                        .map(|msg| {
                            msg.id.len()
                                + msg.data_json.len()
                                + msg
                                    .parts
                                    .iter()
                                    .map(|part| part.id.len() + part.data_json.len())
                                    .sum::<usize>()
                        })
                        .sum::<usize>()
            }
            Self::AntigravityConversation {
                sqlite_zstd_base64,
                sidecar_meta_json,
            } => sqlite_zstd_base64.len() + sidecar_meta_json.as_ref().map_or(0, String::len),
            Self::AgentNativePayload {
                agent_id,
                payload_zstd_base64,
                ..
            } => agent_id.len() + payload_zstd_base64.len() + 16,
            Self::StagedRef { transfer_id, .. } => transfer_id.len() + 32,
        }
    }
}

impl fmt::Debug for NativeSessionCloneArtifact {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self {
            Self::ClaudeTranscript { .. } => "claude_transcript",
            Self::CodexRollout { .. } => "codex_rollout",
            Self::OpenCodeSession { .. } => "opencode_session",
            Self::AntigravityConversation { .. } => "antigravity_conversation",
            Self::AgentNativePayload { .. } => "agent_native_payload",
            Self::StagedRef { .. } => "staged_ref",
        };
        formatter
            .debug_struct("NativeSessionCloneArtifact")
            .field("kind", &kind)
            .field("approx_bytes", &self.approx_byte_len())
            .finish()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedCloneSession {
    pub source_session_id: VibexSessionId,
    pub title: String,
    pub agent_id: AgentId,
    pub safety: AgentSessionSafety,
    #[serde(default)]
    pub tools: SessionToolSettings,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub last_message_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_selection: Option<SessionRuntimeSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_hint: Option<CloneProviderProfileHint>,
    pub timeline_items: Vec<ClonedTimelineEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_artifact: Option<NativeSessionCloneArtifact>,
    #[serde(default)]
    pub native_artifact_omitted: bool,
    /// Workspace root this session ran in on the source runtime. Sessions of
    /// one project can live in different roots (primary checkout, managed or
    /// external worktrees); bundles written before this field existed fall
    /// back to [`SessionCloneBundle::source_workspace_root`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_workspace_root: Option<String>,
    /// The sequence the source timeline ended at when this session was
    /// exported, read before its items. Project Port move mode archives the
    /// source session only while its timeline still ends here
    /// (`archive_session_if_timeline_unchanged`). Bundles from older
    /// runtimes leave it out, and such a session is never archived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline_end_sequence: Option<i64>,
}

impl fmt::Debug for ExportedCloneSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ExportedCloneSession")
            .field("source_session_id", &self.source_session_id)
            .field("agent_id", &self.agent_id)
            .field("has_runtime_selection", &self.runtime_selection.is_some())
            .field("has_provider_hint", &self.provider_hint.is_some())
            .field("timeline_item_count", &self.timeline_items.len())
            .field("native_artifact", &self.native_artifact)
            .field("native_artifact_omitted", &self.native_artifact_omitted)
            .field("timeline_end_sequence", &self.timeline_end_sequence)
            .finish()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCloneBundle {
    pub source_project_id: ProjectId,
    pub source_workspace_root: String,
    pub sessions: Vec<ExportedCloneSession>,
}

impl fmt::Debug for SessionCloneBundle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionCloneBundle")
            .field("source_project_id", &self.source_project_id)
            .field("session_count", &self.sessions.len())
            .finish()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCloneSessionEntry {
    pub session: ExportedCloneSession,
    /// Runtime selection mapped onto the target instance's Provider / AuthContext
    /// IDs. When `None` (for example the user skipped cloning a missing
    /// Provider), the session still imports with its full timeline and prompts
    /// the user to choose a runtime when sending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapped_runtime_selection: Option<SessionRuntimeSelection>,
}

impl fmt::Debug for ImportCloneSessionEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ImportCloneSessionEntry")
            .field("session", &self.session)
            .field(
                "has_mapped_runtime_selection",
                &self.mapped_runtime_selection.is_some(),
            )
            .finish()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCloneImportRequest {
    pub source_workspace_root: String,
    pub target_workspace_root: String,
    #[serde(default = "default_workspace_mode")]
    pub workspace_mode: WorkspaceMode,
    pub sessions: Vec<ImportCloneSessionEntry>,
    /// Every source workspace root of the project mapped to its target root
    /// (primary checkout and each worktree). When absent, each session's own
    /// source root maps to `target_workspace_root`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_map: Option<PathRewriteMap>,
    /// Also rewrite paths inside user/agent prose. Off by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rewrite_prose: bool,
}

impl SessionCloneImportRequest {
    pub fn validate(&self) -> VibexResult<()> {
        if self.target_workspace_root.trim().is_empty() {
            return Err(VibexError::validation(
                "session_clone_target_workspace_empty",
                "Target workspace directory must not be empty",
            ));
        }
        if self.sessions.is_empty() {
            return Err(VibexError::validation(
                "session_clone_empty_import",
                "At least one session must be provided for import",
            ));
        }
        if self.sessions.len() > MAX_CLONE_SESSIONS_PER_BUNDLE {
            return Err(VibexError::validation(
                "session_clone_bundle_too_large",
                format!(
                    "A clone import may contain at most {MAX_CLONE_SESSIONS_PER_BUNDLE} sessions"
                ),
            ));
        }
        if let Some(root_map) = self.root_map.as_ref()
            && root_map.pairs.len() > MAX_PATH_REWRITE_PAIRS
        {
            return Err(VibexError::validation(
                "session_clone_root_map_too_large",
                format!("A clone root map may contain at most {MAX_PATH_REWRITE_PAIRS} pairs"),
            ));
        }
        for entry in &self.sessions {
            if entry.session.timeline_items.len() > MAX_CLONE_TIMELINE_ITEMS_PER_SESSION {
                return Err(VibexError::validation(
                    "session_clone_timeline_too_large",
                    format!(
                        "Cloned session timeline exceeds {MAX_CLONE_TIMELINE_ITEMS_PER_SESSION} entries"
                    ),
                ));
            }
            if let Some(artifact) = entry.session.native_artifact.as_ref()
                && artifact.approx_byte_len() > MAX_NATIVE_ARTIFACT_BYTES_PER_SESSION
            {
                return Err(VibexError::validation(
                    "session_clone_native_artifact_too_large",
                    "Cloned native session artifact exceeds the per-session byte limit",
                ));
            }
        }
        Ok(())
    }
}

impl fmt::Debug for SessionCloneImportRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionCloneImportRequest")
            .field("workspace_mode", &self.workspace_mode)
            .field("session_count", &self.sessions.len())
            .field(
                "root_map_pairs",
                &self.root_map.as_ref().map(|map| map.pairs.len()),
            )
            .field("rewrite_prose", &self.rewrite_prose)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedCloneSessionMapping {
    pub source_session_id: VibexSessionId,
    pub target_session: AgentSession,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapped_runtime_selection: Option<SessionRuntimeSelection>,
    pub native_state_restorable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCloneImportResult {
    pub target_project_id: ProjectId,
    pub target_workspace_id: WorkspaceId,
    pub target_workspace_root: String,
    pub imported_sessions: Vec<ImportedCloneSessionMapping>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCloneUploadArtifactChunkRequest {
    pub transfer_id: String,
    pub chunk_index: u32,
    pub total_chunks: u32,
    pub data_base64: String,
}

impl SessionCloneUploadArtifactChunkRequest {
    pub fn validate(&self) -> VibexResult<()> {
        if uuid::Uuid::parse_str(self.transfer_id.trim()).is_err() {
            return Err(VibexError::validation(
                "session_clone_transfer_id_invalid",
                "Session clone artifact transfer_id must be a valid UUID",
            ));
        }
        if self.total_chunks == 0 || self.total_chunks > MAX_SESSION_CLONE_ARTIFACT_CHUNKS {
            return Err(VibexError::validation(
                "session_clone_chunk_count_invalid",
                format!(
                    "Session clone artifact chunk count must be between 1 and {MAX_SESSION_CLONE_ARTIFACT_CHUNKS}"
                ),
            ));
        }
        if self.chunk_index >= self.total_chunks {
            return Err(VibexError::validation(
                "session_clone_chunk_index_invalid",
                "Session clone artifact chunk_index is out of range",
            ));
        }
        let max_base64_len = SESSION_CLONE_ARTIFACT_CHUNK_BYTES.div_ceil(3) * 4 + 4;
        if self.data_base64.is_empty() || self.data_base64.len() > max_base64_len {
            return Err(VibexError::validation(
                "session_clone_chunk_size_invalid",
                "Session clone artifact chunk payload is empty or exceeds the chunk size limit",
            ));
        }
        Ok(())
    }
}

impl fmt::Debug for SessionCloneUploadArtifactChunkRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionCloneUploadArtifactChunkRequest")
            .field("transfer_id", &self.transfer_id)
            .field("chunk_index", &self.chunk_index)
            .field("total_chunks", &self.total_chunks)
            .field("data_base64_len", &self.data_base64.len())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCloneUploadArtifactChunkResponse {
    pub transfer_id: String,
    pub received_chunks: u32,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCloneDownloadArtifactChunkRequest {
    pub transfer_id: String,
    pub chunk_index: u32,
}

impl SessionCloneDownloadArtifactChunkRequest {
    pub fn validate(&self) -> VibexResult<()> {
        if uuid::Uuid::parse_str(self.transfer_id.trim()).is_err() {
            return Err(VibexError::validation(
                "session_clone_transfer_id_invalid",
                "Session clone artifact transfer_id must be a valid UUID",
            ));
        }
        if self.chunk_index >= MAX_SESSION_CLONE_ARTIFACT_CHUNKS {
            return Err(VibexError::validation(
                "session_clone_chunk_index_invalid",
                "Session clone artifact chunk_index is out of range",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCloneDownloadArtifactChunkResponse {
    pub transfer_id: String,
    pub chunk_index: u32,
    pub total_chunks: u32,
    pub data_base64: String,
}

impl fmt::Debug for SessionCloneDownloadArtifactChunkResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionCloneDownloadArtifactChunkResponse")
            .field("transfer_id", &self.transfer_id)
            .field("chunk_index", &self.chunk_index)
            .field("total_chunks", &self.total_chunks)
            .field("data_base64_len", &self.data_base64.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::{
        TimelinePayload, TimelineRedactionState, TimelineSource, UserMessagePayload,
    };

    #[test]
    fn debug_impls_redact_sensitive_timeline_and_native_content() {
        let entry = ClonedTimelineEntry {
            source: TimelineSource::User,
            payload: TimelinePayload::UserMessage(UserMessagePayload {
                text: "super-secret-prompt-body".to_string(),
                ..Default::default()
            }),
            created_at_ms: 100,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
        };
        let artifact = NativeSessionCloneArtifact::ClaudeTranscript {
            jsonl_utf8: "{\"text\":\"secret-native-transcript\"}".to_string(),
        };
        let hint = CloneProviderProfileHint {
            provider_profile_id: ProviderProfileId::parse("provider_1").unwrap(),
            display_name: "Custom Proxy".to_string(),
            base_url: Some("https://private-gateway.internal/v1".to_string()),
            protocol: Some("anthropic".to_string()),
            configured_models: vec!["claude-sonnet-4-5".to_string()],
        };
        assert!(!format!("{entry:?}").contains("super-secret-prompt-body"));
        assert!(!format!("{artifact:?}").contains("secret-native-transcript"));
        assert!(!format!("{hint:?}").contains("private-gateway.internal"));
    }

    #[test]
    fn export_and_import_requests_enforce_bounds() {
        let empty = SessionCloneExportRequest {
            session_ids: Vec::new(),
            include_native_artifacts: true,
            max_inline_artifact_bytes: None,
        };
        assert_eq!(
            empty.validate().unwrap_err().code,
            "session_clone_empty_selection"
        );

        let too_many = SessionCloneExportRequest {
            session_ids: (0..=MAX_CLONE_SESSIONS_PER_BUNDLE)
                .map(|_| VibexSessionId::new())
                .collect(),
            include_native_artifacts: true,
            max_inline_artifact_bytes: None,
        };
        assert_eq!(
            too_many.validate().unwrap_err().code,
            "session_clone_bundle_too_large"
        );
    }

    #[test]
    fn antigravity_conversation_artifact_roundtrips_and_redacts_debug() {
        let artifact = NativeSessionCloneArtifact::AntigravityConversation {
            sqlite_zstd_base64: "secret-base64-payload".to_string(),
            sidecar_meta_json: Some("{\"cwd\":\"/secret/path\"}".to_string()),
        };
        let debug = format!("{artifact:?}");
        assert!(debug.contains("antigravity_conversation"));
        assert!(!debug.contains("secret-base64-payload"));
        assert!(!debug.contains("/secret/path"));
        assert_eq!(
            artifact.approx_byte_len(),
            "secret-base64-payload".len() + "{\"cwd\":\"/secret/path\"}".len()
        );

        let serialized = serde_json::to_string(&artifact).expect("serialize artifact");
        assert!(serialized.contains("\"kind\":\"antigravity_conversation\""));
        assert!(serialized.contains("\"sqliteZstdBase64\""));
        assert!(serialized.contains("\"sidecarMetaJson\""));
        let decoded: NativeSessionCloneArtifact =
            serde_json::from_str(&serialized).expect("deserialize artifact");
        assert_eq!(decoded, artifact);
    }

    #[test]
    fn staged_ref_and_chunk_requests_validate_and_redact_debug() {
        let transfer_id = new_session_clone_transfer_id();
        let staged = NativeSessionCloneArtifact::StagedRef {
            transfer_id: transfer_id.clone(),
            total_bytes: 2_500_000,
            total_chunks: 5,
        };
        let serialized = serde_json::to_string(&staged).expect("serialize staged ref");
        assert!(serialized.contains("\"kind\":\"staged_ref\""));
        let decoded: NativeSessionCloneArtifact =
            serde_json::from_str(&serialized).expect("deserialize staged ref");
        assert_eq!(decoded, staged);

        let upload = SessionCloneUploadArtifactChunkRequest {
            transfer_id: transfer_id.clone(),
            chunk_index: 0,
            total_chunks: 2,
            data_base64: "c2VjcmV0LWNodW5r".to_string(),
        };
        assert!(upload.validate().is_ok());
        assert!(!format!("{upload:?}").contains("c2VjcmV0LWNodW5r"));

        let bad_id = SessionCloneUploadArtifactChunkRequest {
            transfer_id: "../escape".to_string(),
            ..upload
        };
        assert_eq!(
            bad_id.validate().unwrap_err().code,
            "session_clone_transfer_id_invalid"
        );
    }

    #[test]
    fn bundles_and_import_requests_without_new_fields_still_deserialize() {
        let legacy_bundle = r#"{
            "sourceProjectId": "project_legacy",
            "sourceWorkspaceRoot": "/src/app",
            "sessions": [{
                "sourceSessionId": "session_legacy",
                "title": "Legacy",
                "agentId": "claude",
                "safety": {"permissionMode": "workspace_write", "askOnRisk": true, "bypassAllPermissions": false},
                "createdAtMs": 1,
                "updatedAtMs": 2,
                "lastMessageAtMs": 2,
                "timelineItems": []
            }]
        }"#;
        let bundle: SessionCloneBundle =
            serde_json::from_str(legacy_bundle).expect("legacy bundle decodes");
        assert_eq!(bundle.sessions[0].source_workspace_root, None);
        let reencoded = serde_json::to_value(&bundle).unwrap();
        assert!(
            reencoded["sessions"][0]
                .get("sourceWorkspaceRoot")
                .is_none()
        );

        let mut session = bundle.sessions[0].clone();
        session.source_workspace_root = Some("/src/app-wt".to_string());
        let encoded = serde_json::to_value(&session).unwrap();
        assert_eq!(encoded["sourceWorkspaceRoot"], "/src/app-wt");

        let legacy_request = r#"{
            "sourceWorkspaceRoot": "/src/app",
            "targetWorkspaceRoot": "/dst/app",
            "sessions": []
        }"#;
        let request: SessionCloneImportRequest =
            serde_json::from_str(legacy_request).expect("legacy request decodes");
        assert!(request.root_map.is_none());
        assert!(!request.rewrite_prose);
        let reencoded = serde_json::to_value(&request).unwrap();
        assert!(reencoded.get("rootMap").is_none());
        assert!(reencoded.get("rewriteProse").is_none());
    }

    #[test]
    fn import_request_bounds_root_map_size() {
        let mut root_map = PathRewriteMap::default();
        for index in 0..=MAX_PATH_REWRITE_PAIRS {
            root_map.push_pair(format!("/src/{index}"), format!("/dst/{index}"));
        }
        let request = SessionCloneImportRequest {
            source_workspace_root: "/src".to_string(),
            target_workspace_root: "/dst".to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            sessions: vec![ImportCloneSessionEntry {
                session: ExportedCloneSession {
                    source_session_id: VibexSessionId::new(),
                    title: "t".to_string(),
                    agent_id: AgentId::parse("claude").unwrap(),
                    safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                    tools: SessionToolSettings::default(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    last_message_at_ms: 1,
                    archived_at_ms: None,
                    runtime_selection: None,
                    provider_hint: None,
                    timeline_items: Vec::new(),
                    native_artifact: None,
                    native_artifact_omitted: false,
                    source_workspace_root: None,
                    timeline_end_sequence: None,
                },
                mapped_runtime_selection: None,
            }],
            root_map: Some(root_map),
            rewrite_prose: false,
        };
        assert_eq!(
            request.validate().unwrap_err().code,
            "session_clone_root_map_too_large"
        );
    }

    #[test]
    fn agent_native_payload_roundtrips_and_redacts_debug() {
        let artifact = NativeSessionCloneArtifact::AgentNativePayload {
            agent_id: "deepseek-harness".to_string(),
            format_version: 1,
            payload_zstd_base64: "c2VjcmV0LXBheWxvYWQ=".to_string(),
        };
        let debug_str = format!("{artifact:?}");
        assert!(debug_str.contains("agent_native_payload"));
        assert!(!debug_str.contains("c2VjcmV0LXBheWxvYWQ="));

        let serialized = serde_json::to_string(&artifact).expect("serialize payload");
        assert!(serialized.contains("\"kind\":\"agent_native_payload\""));
        assert!(serialized.contains("\"agentId\":\"deepseek-harness\""));
        let decoded: NativeSessionCloneArtifact =
            serde_json::from_str(&serialized).expect("deserialize payload");
        assert_eq!(decoded, artifact);
    }
}
