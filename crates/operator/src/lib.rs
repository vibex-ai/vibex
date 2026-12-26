//! Vibex Operator Access — headless MCP, HTTP, policy, audit, and webhook runtime.

pub mod http;
pub mod mcp;
pub mod policy;
pub mod port;
pub mod rate_limit;
pub mod service;
pub mod webhook;

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use vibex_core::{VibexError, VibexResult, unix_timestamp_ms};

pub use http::{
    MAX_OPERATOR_BODY_BYTES, OperatorHttpServerHandle, build_operator_router,
    start_operator_http_server,
};
pub use mcp::{
    JsonRpcErrorObject, JsonRpcRequest, JsonRpcResponse, MCP_PROTOCOL_VERSION, McpSessionRegistry,
    format_mcp_event_notification, handle_mcp_message, run_mcp_stdio_http_bridge,
    run_mcp_stdio_in_process,
};
pub use policy::{evaluate_elicitation_policy, evaluate_permission_policy};
pub use port::{OperatorCallContext, OperatorPort};
pub use rate_limit::OperatorRateLimiter;
pub use service::{OperatorCallSurface, OperatorService, OperatorToolInvocationOutcome};
pub use webhook::{
    WEBHOOK_DISABLE_AFTER_FAILURES, compute_webhook_signature, spawn_operator_webhook_worker,
};

pub const OPERATOR_ENDPOINT_FILENAME: &str = "operator-endpoint.json";
const MAX_OPERATOR_ENDPOINT_FILE_BYTES: u64 = 64 * 1024;
static OPERATOR_ENDPOINT_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorEndpointRecord {
    pub endpoint: String,
    pub pid: u32,
    pub started_at_ms: i64,
}

pub fn operator_endpoint_file_path(vibex_home: &Path) -> PathBuf {
    vibex_home.join(OPERATOR_ENDPOINT_FILENAME)
}

pub fn write_operator_endpoint_file(vibex_home: &Path, endpoint: &str) -> VibexResult<PathBuf> {
    std::fs::create_dir_all(vibex_home).map_err(|err| {
        VibexError::storage(
            "operator_endpoint_dir_failed",
            format!("failed to create vibex home directory: {err}"),
        )
    })?;
    let path = operator_endpoint_file_path(vibex_home);
    let record = OperatorEndpointRecord {
        endpoint: endpoint.to_string(),
        pid: std::process::id(),
        started_at_ms: unix_timestamp_ms(),
    };
    let bytes = serde_json::to_vec_pretty(&record).map_err(|err| {
        VibexError::storage(
            "operator_endpoint_encode_failed",
            format!("failed to encode operator endpoint file: {err}"),
        )
    })?;
    let pid = std::process::id();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let (tmp, mut file) = {
        let mut last_err = None;
        let mut opened = None;
        for _ in 0..16 {
            let seq = OPERATOR_ENDPOINT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate =
                vibex_home.join(format!(".{OPERATOR_ENDPOINT_FILENAME}.tmp.{pid}.{seq}"));
            match options.open(&candidate) {
                Ok(file) => {
                    opened = Some((candidate, file));
                    break;
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    last_err = Some(err);
                }
                Err(err) => {
                    last_err = Some(err);
                    break;
                }
            }
        }
        match opened {
            Some(pair) => pair,
            None => {
                let err = last_err.expect("at least one temp file open attempt");
                return Err(VibexError::storage(
                    "operator_endpoint_write_failed",
                    format!("failed to create operator endpoint temp file: {err}"),
                ));
            }
        }
    };

    if let Err(err) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(VibexError::storage(
            "operator_endpoint_write_failed",
            format!("failed to write operator endpoint file: {err}"),
        ));
    }
    drop(file);

    if let Err(err) = replace_operator_endpoint_file(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(VibexError::storage(
            "operator_endpoint_write_failed",
            format!("failed to rename operator endpoint file: {err}"),
        ));
    }
    Ok(path)
}

#[cfg(not(windows))]
fn replace_operator_endpoint_file(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(windows)]
fn replace_operator_endpoint_file(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut attempt = 0u64;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) => {
                if std::fs::symlink_metadata(to).is_ok_and(|meta| meta.is_dir()) {
                    return Err(err);
                }
                let retryable = matches!(
                    err.kind(),
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                ) || err.raw_os_error() == Some(32);
                if !retryable || attempt >= 32 {
                    return Err(err);
                }
                if err.kind() == std::io::ErrorKind::AlreadyExists {
                    let _ = std::fs::remove_file(to);
                }
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(attempt.min(10)));
            }
        }
    }
}

pub fn read_operator_endpoint_file(vibex_home: &Path) -> Option<OperatorEndpointRecord> {
    let path = operator_endpoint_file_path(vibex_home);

    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt as _;

        let nofollow = unix_o_nofollow_flag();
        let pre_lstat = if nofollow == 0 {
            let lstat = std::fs::symlink_metadata(&path).ok()?;
            if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
                return None;
            }
            Some(lstat)
        } else {
            None
        };

        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        if nofollow != 0 {
            options.custom_flags(nofollow);
        }
        let file = options.open(&path).ok()?;
        let fstat = file.metadata().ok()?;
        if !fstat.is_file() {
            return None;
        }
        if let Some(lstat) = pre_lstat {
            use std::os::unix::fs::MetadataExt as _;
            if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
                return None;
            }
        }
        file
    };

    #[cfg(not(unix))]
    let file = {
        let mut attempt = 0u64;
        loop {
            let lstat = match std::fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(err)
                    if attempt < 16
                        && (matches!(
                            err.kind(),
                            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound
                        ) || err.raw_os_error() == Some(32)) =>
                {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(attempt.min(5)));
                    continue;
                }
                Err(_) => return None,
            };
            if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
                return None;
            }
            match std::fs::OpenOptions::new().read(true).open(&path) {
                Ok(file) => break file,
                Err(err)
                    if attempt < 16
                        && (matches!(
                            err.kind(),
                            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound
                        ) || err.raw_os_error() == Some(32)) =>
                {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(attempt.min(5)));
                }
                Err(_) => return None,
            }
        }
    };

    let fstat = file.metadata().ok()?;
    if !fstat.is_file() {
        return None;
    }
    if fstat.len() > MAX_OPERATOR_ENDPOINT_FILE_BYTES {
        return None;
    }

    let capacity = usize::try_from(fstat.len()).unwrap_or(0).min(4096);
    let mut bytes = Vec::with_capacity(capacity);
    file.take(MAX_OPERATOR_ENDPOINT_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_OPERATOR_ENDPOINT_FILE_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub fn remove_operator_endpoint_file(vibex_home: &Path) {
    let path = operator_endpoint_file_path(vibex_home);
    if std::fs::symlink_metadata(&path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_file())
    {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use async_trait::async_trait;
    use futures_util::StreamExt;
    use vibex_core::*;
    use vibex_db::OperatorDb;

    use super::*;

    struct FakeOperatorPort {
        sessions: Vec<AgentSession>,
        workspaces: Vec<WorkspaceRecord>,
        permission: PermissionRequest,
        timeline_items: Vec<TimelineItem>,
        sidebar: std::sync::Mutex<RemoteSidebarOrganizationSnapshot>,
        file_mutations: std::sync::Mutex<Vec<(&'static str, FileMutationRequest)>>,
        model_providers: std::sync::Mutex<Vec<ModelProviderProfile>>,
    }

    impl FakeOperatorPort {
        fn sample() -> Self {
            let ws_allowed = WorkspaceId::new();
            let ws_blocked = WorkspaceId::new();
            let proj = ProjectId::new();
            let allowed_session = AgentSession {
                id: VibexSessionId::new(),
                title: "Allowed Session".to_string(),
                project_id: proj.clone(),
                workspace_id: ws_allowed.clone(),
                workspace_root: "/srv/allowed/project".to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                agent_id: AgentId::parse("codex").unwrap(),
                state: AgentSessionState::NeedsInput,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms: 100,
                updated_at_ms: 100,
                last_message_at_ms: 100,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: SessionToolSettings::default(),
                transport: SessionTransport::default(),
                terminal: None,
            };
            let blocked_session = AgentSession {
                id: VibexSessionId::new(),
                title: "Blocked Session".to_string(),
                project_id: proj.clone(),
                workspace_id: ws_blocked.clone(),
                workspace_root: "/srv/secret/project".to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                agent_id: AgentId::parse("claude-code").unwrap(),
                state: AgentSessionState::Idle,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms: 100,
                updated_at_ms: 100,
                last_message_at_ms: 100,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: SessionToolSettings::default(),
                transport: SessionTransport::default(),
                terminal: None,
            };
            let workspaces = vec![
                WorkspaceRecord {
                    id: ws_allowed.clone(),
                    project_id: proj.clone(),
                    root_path: "/srv/allowed/project".to_string(),
                    mode: WorkspaceMode::CurrentCheckout,
                    created_at_ms: 100,
                    updated_at_ms: 100,
                },
                WorkspaceRecord {
                    id: ws_blocked,
                    project_id: proj.clone(),
                    root_path: "/srv/secret/project".to_string(),
                    mode: WorkspaceMode::CurrentCheckout,
                    created_at_ms: 100,
                    updated_at_ms: 100,
                },
            ];
            let permission = PermissionRequest {
                id: RequestId::new(),
                session_id: allowed_session.id.clone(),
                project_id: Some(proj),
                workspace_id: Some(ws_allowed),
                provider_request_id: Some("prov-1".to_string()),
                risk_category: PermissionRiskCategory::FileWrite,
                title: "Write file".to_string(),
                details: vec![],
                allowed_responses: vec![
                    PermissionResponseKind::Approve,
                    PermissionResponseKind::Deny,
                ],
                response_options: vec![],
                status: PermissionRequestStatus::Pending,
                requested_at_ms: 100,
                expires_at_ms: None,
            };
            let sample_provider = ModelProviderProfile {
                id: ModelProviderProfileId::new(),
                display_name: "Sample OpenAI".to_string(),
                vendor_hint: Some("openai".to_string()),
                default_model_id: Some("gpt-5".to_string()),
                status: ModelProviderProfileStatus::Enabled,
                revision: 3,
                created_at_ms: 1_000,
                updated_at_ms: 2_000,
                ..ModelProviderProfile::default()
            };
            Self {
                sessions: vec![allowed_session, blocked_session],
                workspaces,
                permission,
                timeline_items: Vec::new(),
                sidebar: std::sync::Mutex::new(RemoteSidebarOrganizationSnapshot::default()),
                file_mutations: std::sync::Mutex::new(Vec::new()),
                model_providers: std::sync::Mutex::new(vec![sample_provider]),
            }
        }
    }

    fn unimplemented_err() -> VibexError {
        VibexError::capability("not_stubbed", "not stubbed in fake")
    }

    #[async_trait]
    impl OperatorPort for FakeOperatorPort {
        async fn get_session(&self, session_id: VibexSessionId) -> VibexResult<AgentSession> {
            self.sessions
                .iter()
                .find(|s| s.id == session_id)
                .cloned()
                .ok_or_else(|| VibexError::validation("session_not_found", "session not found"))
        }
        async fn get_workspace(&self, id: WorkspaceId) -> VibexResult<WorkspaceRecord> {
            self.workspaces
                .iter()
                .find(|w| w.id == id)
                .cloned()
                .ok_or_else(|| VibexError::validation("workspace_not_found", "workspace not found"))
        }
        async fn get_permission_request(
            &self,
            request_id: RequestId,
        ) -> VibexResult<Option<PermissionRequest>> {
            if self.permission.id == request_id {
                Ok(Some(self.permission.clone()))
            } else {
                Ok(None)
            }
        }
        async fn get_elicitation_request(
            &self,
            _request_id: RequestId,
        ) -> VibexResult<Option<ElicitationRequest>> {
            Ok(None)
        }
        async fn get_automation_graph(
            &self,
            _graph_id: AutomationGraphId,
        ) -> VibexResult<AutomationGraph> {
            Err(unimplemented_err())
        }
        async fn get_automation_run(&self, _run_id: AutomationRunId) -> VibexResult<AutomationRun> {
            Err(unimplemented_err())
        }
        async fn get_scheduled_task(
            &self,
            _task_id: ScheduledTaskId,
        ) -> VibexResult<ScheduledTask> {
            Err(unimplemented_err())
        }
        async fn list_sessions(
            &self,
            _include_archived: bool,
            _timeline_limit: Option<u32>,
        ) -> VibexResult<Vec<AgentSession>> {
            Ok(self.sessions.clone())
        }
        async fn fetch_timeline(&self, req: FetchTimelineRequest) -> VibexResult<TimelinePage> {
            let items: Vec<TimelineItem> = self
                .timeline_items
                .iter()
                .filter(|item| item.session_id == req.session_id)
                .cloned()
                .collect();
            let start_sequence = items.first().map(|item| item.sequence);
            let end_sequence = items.last().map(|item| item.sequence);
            Ok(TimelinePage {
                session_id: req.session_id,
                items,
                start_sequence,
                end_sequence,
                has_older: false,
                has_newer: false,
                starts_at_turn_start: true,
                leading_turn_start: None,
                omitted: None,
            })
        }
        async fn fetch_timeline_item(
            &self,
            req: FetchTimelineItemRequest,
        ) -> VibexResult<TimelineItem> {
            self.timeline_items
                .iter()
                .find(|item| item.session_id == req.session_id && item.sequence == req.sequence)
                .cloned()
                .ok_or_else(|| {
                    VibexError::validation(
                        "timeline_item_not_found",
                        format!("timeline item {} not found", req.sequence),
                    )
                })
        }
        async fn create_session(
            &self,
            _ctx: &OperatorCallContext,
            _req: CreateAgentSessionRequest,
            _initial_prompt: Option<String>,
            _mentions: Vec<VibexUseMention>,
            _wait_ms: Option<u64>,
        ) -> VibexResult<OperatorCreateSessionResponse> {
            Err(unimplemented_err())
        }
        async fn send_message(
            &self,
            ctx: &OperatorCallContext,
            req: OperatorSendMessageToolRequest,
        ) -> VibexResult<OperatorSendMessageResponse> {
            let sid = req.target_session_id().cloned().ok_or_else(|| {
                VibexError::validation(
                    "operator_invalid_arguments",
                    "sessionId (or send.sessionId) is required",
                )
            })?;
            let text = req
                .send
                .as_ref()
                .map(|inner| inner.text.clone())
                .or(req.text.clone())
                .unwrap_or_default();
            if text.trim().is_empty() && req.attachments.is_empty() {
                return Err(VibexError::validation(
                    "empty_agent_message",
                    "text or attachments must not be empty",
                ));
            }
            let session = self.get_session(sid.clone()).await?;
            let desired_runtime = req
                .send
                .as_ref()
                .map(|inner| inner.desired_runtime.clone())
                .or(req.desired_runtime.clone())
                .unwrap_or_else(|| {
                    vibex_core::SessionRuntimeSelection::provider(
                        session.agent_id.clone(),
                        vibex_core::ProviderProfileId::new(),
                        "test-model",
                    )
                });
            if session.state == AgentSessionState::Running {
                match req.delivery_mode {
                    vibex_core::OperatorMessageDeliveryMode::Queue => {
                        let mut snap = self.sidebar.lock().unwrap();
                        let next_id = snap
                            .queued_sends
                            .iter()
                            .map(|entry| entry.message_id)
                            .max()
                            .unwrap_or(0)
                            + 1;
                        snap.queued_sends.push(vibex_core::RemoteQueuedSend {
                            message_id: next_id,
                            session_id: sid.as_str().to_string(),
                            text,
                            attachments: req.attachments,
                            mentions: req.mentions,
                            scheduled_at_ms: None,
                            desired_runtime: Some(desired_runtime),
                        });
                        snap.revision += 1;
                        let queue_position = snap
                            .queued_sends
                            .iter()
                            .filter(|entry| entry.session_id == sid.as_str())
                            .count();
                        return Ok(OperatorSendMessageResponse {
                            disposition: vibex_core::OperatorMessageDeliveryDisposition::Queued,
                            interrupted_previous_turn: false,
                            queued_message_id: Some(next_id),
                            queue_position: Some(queue_position),
                            submission: None,
                            session,
                        });
                    }
                    vibex_core::OperatorMessageDeliveryMode::Steer => {
                        let sub = vibex_core::MessageSubmissionState {
                            submission_id: vibex_core::MessageSubmissionId::new(),
                            session_id: sid,
                            message_idempotency_key: ctx.effective_idempotency_key(),
                            submission_sequence: 1,
                            desired_runtime,
                            required_switch_id: None,
                            status: vibex_core::MessageSubmissionStatus::Dispatched,
                            user_message_timeline_item_id: None,
                            error_code: None,
                            error_detail_redacted: None,
                            created_at_ms: 100,
                            updated_at_ms: 100,
                            dispatched_at_ms: Some(100),
                        };
                        return Ok(OperatorSendMessageResponse {
                            disposition: vibex_core::OperatorMessageDeliveryDisposition::Steered,
                            interrupted_previous_turn: true,
                            queued_message_id: None,
                            queue_position: None,
                            submission: Some(sub),
                            session,
                        });
                    }
                }
            }
            let sub = vibex_core::MessageSubmissionState {
                submission_id: vibex_core::MessageSubmissionId::new(),
                session_id: sid,
                message_idempotency_key: ctx.effective_idempotency_key(),
                submission_sequence: 1,
                desired_runtime,
                required_switch_id: None,
                status: vibex_core::MessageSubmissionStatus::Dispatched,
                user_message_timeline_item_id: None,
                error_code: None,
                error_detail_redacted: None,
                created_at_ms: 100,
                updated_at_ms: 100,
                dispatched_at_ms: Some(100),
            };
            Ok(OperatorSendMessageResponse {
                disposition: vibex_core::OperatorMessageDeliveryDisposition::Dispatched,
                interrupted_previous_turn: false,
                queued_message_id: None,
                queue_position: None,
                submission: Some(sub),
                session,
            })
        }
        async fn continue_turn(
            &self,
            _ctx: &OperatorCallContext,
            _req: ContinueAgentTurnRequest,
        ) -> VibexResult<Vec<TimelineItem>> {
            Err(unimplemented_err())
        }
        async fn interrupt_session(
            &self,
            _ctx: &OperatorCallContext,
            session_id: VibexSessionId,
        ) -> VibexResult<AgentSession> {
            self.get_session(session_id).await
        }
        async fn fork_session(
            &self,
            _ctx: &OperatorCallContext,
            _req: ForkAgentSessionRequest,
        ) -> VibexResult<AgentSession> {
            Err(unimplemented_err())
        }
        async fn rename_session(
            &self,
            _ctx: &OperatorCallContext,
            req: RenameAgentSessionRequest,
        ) -> VibexResult<AgentSession> {
            let mut s = self.get_session(req.session_id).await?;
            s.title = req.title;
            Ok(s)
        }
        async fn set_session_archived(
            &self,
            _ctx: &OperatorCallContext,
            session_id: VibexSessionId,
            _archived: bool,
        ) -> VibexResult<AgentSession> {
            self.get_session(session_id).await
        }
        async fn delete_session(
            &self,
            _ctx: &OperatorCallContext,
            _session_id: VibexSessionId,
        ) -> VibexResult<()> {
            Ok(())
        }
        async fn sidebar_organization(&self) -> VibexResult<RemoteSidebarOrganizationSnapshot> {
            Ok(self.sidebar.lock().unwrap().clone())
        }
        async fn mutate_sidebar_organization(
            &self,
            _ctx: &OperatorCallContext,
            mutation: RemoteSidebarOrganizationMutation,
            expected_revision: Option<u64>,
        ) -> VibexResult<RemoteSidebarOrganizationSnapshot> {
            let mut snap = self.sidebar.lock().unwrap();
            if let Some(expected) = expected_revision
                && snap.revision != expected
            {
                return Err(VibexError::conflict(
                    "sidebar_revision_mismatch",
                    "stale sidebar revision",
                ));
            }
            snap.revision += 1;
            match mutation {
                RemoteSidebarOrganizationMutation::SetSessionPinned { session_id, pinned } => {
                    snap.pinned_session_ids.retain(|id| id != &session_id);
                    if pinned {
                        snap.pinned_session_ids.push(session_id);
                    }
                }
                RemoteSidebarOrganizationMutation::CreateFolder {
                    name,
                    project_id,
                    workspace_id,
                    parent_folder_id,
                } => {
                    let id = format!("folder_{}", snap.revision);
                    snap.folders.push(RemoteSidebarFolder {
                        id: id.clone(),
                        name,
                        project_id,
                        workspace_id,
                        auto_archive_after_days: None,
                    });
                    snap.placements.push(RemoteSidebarPlacement {
                        item: RemoteSidebarItemRef {
                            kind: RemoteSidebarItemKind::Folder,
                            id,
                        },
                        parent_folder_id,
                    });
                }
                RemoteSidebarOrganizationMutation::RenameFolder { folder_id, name } => {
                    if let Some(folder) = snap.folders.iter_mut().find(|f| f.id == folder_id) {
                        folder.name = name;
                    }
                }
                RemoteSidebarOrganizationMutation::DeleteFolder { folder_id } => {
                    snap.folders.retain(|f| f.id != folder_id);
                    snap.placements.retain(|p| {
                        !(p.item.kind == RemoteSidebarItemKind::Folder && p.item.id == folder_id)
                    });
                }
                RemoteSidebarOrganizationMutation::MoveItems {
                    items,
                    anchor,
                    position,
                    ..
                } => {
                    let target_parent = match (anchor, position) {
                        (
                            Some(RemoteSidebarItemRef {
                                kind: RemoteSidebarItemKind::Folder,
                                id,
                            }),
                            RemoteSidebarDropPosition::Into,
                        ) => Some(id),
                        _ => None,
                    };
                    for item in items {
                        snap.placements.retain(|p| p.item != item);
                        snap.placements.push(RemoteSidebarPlacement {
                            item,
                            parent_folder_id: target_parent.clone(),
                        });
                    }
                }
                RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
                    session_id,
                    text,
                    attachments,
                    mentions,
                    desired_runtime,
                } => {
                    let next_id = snap
                        .queued_sends
                        .iter()
                        .map(|entry| entry.message_id)
                        .max()
                        .unwrap_or(0)
                        + 1;
                    snap.queued_sends.push(vibex_core::RemoteQueuedSend {
                        message_id: next_id,
                        session_id,
                        text,
                        attachments,
                        mentions,
                        scheduled_at_ms: None,
                        desired_runtime,
                    });
                }
                RemoteSidebarOrganizationMutation::EnqueueScheduledSend {
                    session_id,
                    text,
                    attachments,
                    mentions,
                    scheduled_at_ms,
                    desired_runtime,
                } => {
                    let next_id = snap
                        .queued_sends
                        .iter()
                        .map(|entry| entry.message_id)
                        .max()
                        .unwrap_or(0)
                        + 1;
                    snap.queued_sends.push(vibex_core::RemoteQueuedSend {
                        message_id: next_id,
                        session_id: session_id.clone(),
                        text: text.clone(),
                        attachments: attachments.clone(),
                        mentions,
                        scheduled_at_ms: Some(scheduled_at_ms),
                        desired_runtime,
                    });
                    snap.scheduled_sends.push(vibex_core::RemoteScheduledSend {
                        session_id,
                        message_id: next_id,
                        text,
                        attachments,
                        scheduled_at_ms,
                    });
                }
                RemoteSidebarOrganizationMutation::SetQueuedSend {
                    session_id,
                    message_id,
                    text,
                    attachments,
                    mentions,
                } => {
                    if let Some(entry) = snap.queued_sends.iter_mut().find(|entry| {
                        entry.session_id == session_id && entry.message_id == message_id
                    }) {
                        entry.text = text.clone();
                        entry.attachments = attachments.clone();
                        entry.mentions = mentions;
                    } else {
                        return Err(VibexError::validation(
                            "queued_message_not_found",
                            "queued message was not found",
                        ));
                    }
                    if let Some(sched) = snap.scheduled_sends.iter_mut().find(|entry| {
                        entry.session_id == session_id && entry.message_id == message_id
                    }) {
                        sched.text = text;
                        sched.attachments = attachments;
                    }
                }
                RemoteSidebarOrganizationMutation::SetScheduledSend {
                    session_id,
                    message_id,
                    scheduled_at_ms,
                } => {
                    let Some(entry) = snap.queued_sends.iter_mut().find(|entry| {
                        entry.session_id == session_id && entry.message_id == message_id
                    }) else {
                        return Err(VibexError::validation(
                            "queued_message_not_found",
                            "queued message was not found",
                        ));
                    };
                    entry.scheduled_at_ms = scheduled_at_ms;
                    let text = entry.text.clone();
                    let attachments = entry.attachments.clone();
                    snap.scheduled_sends.retain(|sched| {
                        !(sched.session_id == session_id && sched.message_id == message_id)
                    });
                    if let Some(at_ms) = scheduled_at_ms {
                        snap.scheduled_sends.push(vibex_core::RemoteScheduledSend {
                            session_id,
                            message_id,
                            text,
                            attachments,
                            scheduled_at_ms: at_ms,
                        });
                    }
                }
                RemoteSidebarOrganizationMutation::RemoveQueuedSend {
                    session_id,
                    message_id,
                } => {
                    snap.queued_sends.retain(|entry| {
                        !(entry.session_id == session_id && entry.message_id == message_id)
                    });
                    snap.scheduled_sends.retain(|entry| {
                        !(entry.session_id == session_id && entry.message_id == message_id)
                    });
                }
                RemoteSidebarOrganizationMutation::MoveQueuedSend {
                    session_id,
                    message_id,
                    before_message_id,
                } => {
                    let positions: Vec<usize> = snap
                        .queued_sends
                        .iter()
                        .enumerate()
                        .filter(|(_, entry)| entry.session_id == session_id)
                        .map(|(idx, _)| idx)
                        .collect();
                    let Some(from_rel) = positions
                        .iter()
                        .position(|idx| snap.queued_sends[*idx].message_id == message_id)
                    else {
                        return Err(VibexError::validation(
                            "queued_message_not_found",
                            "queued message was not found",
                        ));
                    };
                    let moved = snap.queued_sends.remove(positions[from_rel]);
                    if let Some(anchor) = before_message_id {
                        let Some(anchor_idx) = snap.queued_sends.iter().position(|entry| {
                            entry.session_id == session_id && entry.message_id == anchor
                        }) else {
                            snap.queued_sends.insert(positions[from_rel], moved);
                            return Err(VibexError::validation(
                                "queued_anchor_not_found",
                                "anchor message was not found in session queue",
                            ));
                        };
                        snap.queued_sends.insert(anchor_idx, moved);
                    } else {
                        let insert_at = snap
                            .queued_sends
                            .iter()
                            .rposition(|entry| entry.session_id == session_id)
                            .map_or(snap.queued_sends.len(), |last| last + 1);
                        snap.queued_sends.insert(insert_at, moved);
                    }
                }
                RemoteSidebarOrganizationMutation::SendQueuedSendNow {
                    session_id,
                    message_id,
                } => {
                    snap.queued_sends.retain(|entry| {
                        !(entry.session_id == session_id && entry.message_id == message_id)
                    });
                    snap.scheduled_sends.retain(|entry| {
                        !(entry.session_id == session_id && entry.message_id == message_id)
                    });
                }
                RemoteSidebarOrganizationMutation::SetQueuePaused { session_id, paused } => {
                    snap.paused_queue_session_ids.retain(|id| id != &session_id);
                    if paused {
                        snap.paused_queue_session_ids.push(session_id);
                    }
                }
                RemoteSidebarOrganizationMutation::SetQueueManual { session_id, manual } => {
                    snap.manual_queue_session_ids.retain(|id| id != &session_id);
                    if manual {
                        snap.manual_queue_session_ids.push(session_id);
                    }
                }
                _ => {}
            }
            Ok(snap.clone())
        }
        async fn list_runtime_options(
            &self,
            _session_id: Option<VibexSessionId>,
        ) -> VibexResult<OperatorRuntimeOptionsResponse> {
            Err(unimplemented_err())
        }
        async fn set_desired_runtime(
            &self,
            _ctx: &OperatorCallContext,
            _req: SetDesiredAgentSessionRuntimeRequest,
        ) -> VibexResult<AgentSessionRuntimeSelectionState> {
            Err(unimplemented_err())
        }
        async fn usage_statistics(
            &self,
            _req: AgentUsageStatisticsRequest,
        ) -> VibexResult<AgentUsageStatistics> {
            Err(unimplemented_err())
        }
        async fn session_token_usage(
            &self,
            _session_id: VibexSessionId,
        ) -> VibexResult<Option<AgentTokenUsage>> {
            Ok(None)
        }
        async fn delegate_session(
            &self,
            _ctx: &OperatorCallContext,
            _req: HumanDelegationRequest,
        ) -> VibexResult<HumanDelegationResult> {
            Err(unimplemented_err())
        }
        async fn team_snapshot(
            &self,
            _ctx: &OperatorCallContext,
            _req: TeamSnapshotRequest,
        ) -> VibexResult<TeamSnapshot> {
            Err(unimplemented_err())
        }
        async fn session_tree(
            &self,
            _ctx: &OperatorCallContext,
            _req: SessionTreeRequest,
        ) -> VibexResult<SessionTreePage> {
            Err(unimplemented_err())
        }
        async fn control_team_task(
            &self,
            _ctx: &OperatorCallContext,
            _req: TeamTaskControlRequest,
        ) -> VibexResult<DelegationTaskView> {
            Err(unimplemented_err())
        }
        async fn control_goal(
            &self,
            _ctx: &OperatorCallContext,
            _req: AgentGoalControlRequest,
        ) -> VibexResult<AgentGoalControlResult> {
            Err(unimplemented_err())
        }
        async fn acknowledge_team_events(
            &self,
            _ctx: &OperatorCallContext,
            _req: TeamAcknowledgeRequest,
        ) -> VibexResult<usize> {
            Ok(0)
        }
        async fn list_pending_approvals(
            &self,
            _session_id: Option<VibexSessionId>,
        ) -> VibexResult<OperatorPendingApprovalsResponse> {
            Ok(OperatorPendingApprovalsResponse {
                permissions: vec![self.permission.clone()],
                elicitations: vec![],
            })
        }
        async fn resolve_permission(
            &self,
            ctx: &OperatorCallContext,
            req: ResolvePermissionRequest,
        ) -> VibexResult<AgentSession> {
            assert_eq!(
                req.resolution.responder,
                Some(ApprovalResponder::Operator {
                    principal_id: ctx.principal.principal_id.clone(),
                    label: ctx.principal.display_name.clone(),
                })
            );
            self.get_session(req.session_id).await
        }
        async fn resolve_elicitation(
            &self,
            _ctx: &OperatorCallContext,
            req: ResolveElicitationRequest,
        ) -> VibexResult<AgentSession> {
            self.get_session(req.session_id).await
        }
        async fn list_workspaces(&self) -> VibexResult<Vec<WorkspaceRecord>> {
            Ok(self.workspaces.clone())
        }
        async fn list_files(&self, _req: FileTreeRequest) -> VibexResult<Vec<FileTreeEntry>> {
            Ok(vec![])
        }
        async fn read_file(&self, _req: FileReadRequest) -> VibexResult<FileReadResponse> {
            Err(unimplemented_err())
        }
        async fn search_files(
            &self,
            _req: FileSearchRequest,
        ) -> VibexResult<Vec<FileSearchResult>> {
            Ok(vec![])
        }
        async fn write_file(
            &self,
            _ctx: &OperatorCallContext,
            _req: FileWriteRequest,
        ) -> VibexResult<FileReadResponse> {
            Err(unimplemented_err())
        }
        async fn create_directory(
            &self,
            _ctx: &OperatorCallContext,
            req: FileMutationRequest,
        ) -> VibexResult<()> {
            self.file_mutations
                .lock()
                .unwrap()
                .push(("create_directory", req));
            Ok(())
        }
        async fn rename_path(
            &self,
            _ctx: &OperatorCallContext,
            req: FileMutationRequest,
        ) -> VibexResult<()> {
            self.file_mutations
                .lock()
                .unwrap()
                .push(("rename_path", req));
            Ok(())
        }
        async fn delete_path(
            &self,
            _ctx: &OperatorCallContext,
            req: FileMutationRequest,
        ) -> VibexResult<()> {
            self.file_mutations
                .lock()
                .unwrap()
                .push(("delete_path", req));
            Ok(())
        }
        async fn git_status(&self, _ws: WorkspaceId) -> VibexResult<GitStatusSummary> {
            Err(unimplemented_err())
        }
        async fn git_diff(&self, _req: GitDiffRequest) -> VibexResult<GitDiffResponse> {
            Err(unimplemented_err())
        }
        async fn git_log(&self, _req: GitHistoryRequest) -> VibexResult<GitHistoryResponse> {
            Err(unimplemented_err())
        }
        async fn git_commit_detail(
            &self,
            req: GitCommitDetailRequest,
        ) -> VibexResult<GitCommitDetail> {
            Ok(GitCommitDetail {
                workspace_id: req.workspace_id,
                summary: GitCommitSummary {
                    hash: "abcdef123456".to_string(),
                    short_hash: "abcdef1".to_string(),
                    parents: vec![],
                    author_name: "Dev".to_string(),
                    author_email: "dev@example.com".to_string(),
                    authored_at_ms: Some(1_000),
                    subject: "init".to_string(),
                    refs: vec![],
                    ref_decorations: vec![],
                },
                body: None,
                files: vec![],
                patch: None,
                patch_truncated: false,
            })
        }
        async fn git_blame(&self, req: GitBlameRequest) -> VibexResult<GitBlameResponse> {
            Ok(GitBlameResponse {
                workspace_id: req.workspace_id,
                path: req.path,
                lines: vec![],
                truncated: false,
            })
        }
        async fn git_list_branches(
            &self,
            workspace_id: WorkspaceId,
        ) -> VibexResult<GitBranchListResponse> {
            Ok(GitBranchListResponse {
                workspace_id,
                branches: vec![],
                remotes: vec![],
            })
        }
        async fn git_stage(
            &self,
            _ctx: &OperatorCallContext,
            req: GitStageRequest,
        ) -> VibexResult<GitStatusSummary> {
            Ok(GitStatusSummary {
                workspace_id: req.workspace_id,
                repo_path: "/srv/allowed/project".to_string(),
                branch: Some("main".to_string()),
                short_commit: Some("abcdef1".to_string()),
                detached: false,
                dirty: true,
                staged_count: req.paths.len() as u32,
                unstaged_count: 0,
                untracked_count: 0,
                changes: vec![],
                active_operation: None,
                captured_at_ms: 1_000,
            })
        }
        async fn git_unstage(
            &self,
            _ctx: &OperatorCallContext,
            req: GitStageRequest,
        ) -> VibexResult<GitStatusSummary> {
            self.git_stage(_ctx, req).await
        }
        async fn git_discard(
            &self,
            _ctx: &OperatorCallContext,
            req: GitStageRequest,
        ) -> VibexResult<GitStatusSummary> {
            self.git_stage(_ctx, req).await
        }
        async fn git_commit(
            &self,
            _ctx: &OperatorCallContext,
            req: GitCommitRequest,
        ) -> VibexResult<GitCommitResult> {
            Ok(GitCommitResult {
                workspace_id: req.workspace_id,
                short_commit: "abcdef1".to_string(),
                summary: req.message,
                committed_at_ms: 1_000,
                push_result: None,
            })
        }
        async fn git_branch_create(
            &self,
            _ctx: &OperatorCallContext,
            req: GitBranchCreateRequest,
        ) -> VibexResult<GitStatusSummary> {
            Ok(GitStatusSummary {
                workspace_id: req.workspace_id,
                repo_path: "/srv/allowed/project".to_string(),
                branch: Some(req.name),
                short_commit: Some("abcdef1".to_string()),
                detached: false,
                dirty: false,
                staged_count: 0,
                unstaged_count: 0,
                untracked_count: 0,
                changes: vec![],
                active_operation: None,
                captured_at_ms: 1_000,
            })
        }
        async fn git_branch_checkout(
            &self,
            _ctx: &OperatorCallContext,
            req: GitBranchCheckoutRequest,
        ) -> VibexResult<GitStatusSummary> {
            Ok(GitStatusSummary {
                workspace_id: req.workspace_id,
                repo_path: "/srv/allowed/project".to_string(),
                branch: Some(req.name),
                short_commit: Some("abcdef1".to_string()),
                detached: false,
                dirty: false,
                staged_count: 0,
                unstaged_count: 0,
                untracked_count: 0,
                changes: vec![],
                active_operation: None,
                captured_at_ms: 1_000,
            })
        }
        async fn git_remote_action(
            &self,
            _ctx: &OperatorCallContext,
            req: GitRemoteActionRequest,
        ) -> VibexResult<GitRemoteActionResult> {
            Ok(GitRemoteActionResult {
                workspace_id: req.workspace_id,
                kind: req.kind,
                summary: "ok".to_string(),
                status_after: None,
            })
        }
        async fn git_merge(
            &self,
            _ctx: &OperatorCallContext,
            req: GitMergeRequest,
        ) -> VibexResult<GitMergeResult> {
            Ok(GitMergeResult {
                workspace_id: req.workspace_id,
                action: req.action,
                summary: "merged".to_string(),
                conflicted: false,
                conflicts: vec![],
                status_after: None,
            })
        }
        async fn git_rebase(
            &self,
            _ctx: &OperatorCallContext,
            req: GitRebaseRequest,
        ) -> VibexResult<GitRebaseResult> {
            Ok(GitRebaseResult {
                workspace_id: req.workspace_id,
                action: req.action,
                summary: "rebased".to_string(),
                conflicted: false,
                conflicts: vec![],
                status_after: None,
            })
        }
        async fn git_stash(
            &self,
            _ctx: &OperatorCallContext,
            req: GitStashRequest,
        ) -> VibexResult<GitStashResult> {
            Ok(GitStashResult {
                workspace_id: req.workspace_id,
                action: req.action,
                summary: "stashed".to_string(),
                entries: vec![],
                status_after: None,
                conflicted: false,
                conflicts: vec![],
            })
        }
        async fn list_automations(
            &self,
            _req: AutomationGraphListRequest,
        ) -> VibexResult<Vec<AutomationGraph>> {
            Ok(vec![])
        }
        async fn create_automation(
            &self,
            _ctx: &OperatorCallContext,
            _req: AutomationGraphCreateRequest,
        ) -> VibexResult<AutomationGraph> {
            Err(unimplemented_err())
        }
        async fn update_automation(
            &self,
            _ctx: &OperatorCallContext,
            _req: AutomationGraphUpdateRequest,
        ) -> VibexResult<AutomationGraph> {
            Err(unimplemented_err())
        }
        async fn set_automation_status(
            &self,
            _ctx: &OperatorCallContext,
            _graph_id: AutomationGraphId,
            _status: AutomationGraphStatus,
        ) -> VibexResult<AutomationGraph> {
            Err(unimplemented_err())
        }
        async fn archive_automation(
            &self,
            _ctx: &OperatorCallContext,
            _graph_id: AutomationGraphId,
        ) -> VibexResult<AutomationGraph> {
            Err(unimplemented_err())
        }
        async fn run_automation(
            &self,
            _ctx: &OperatorCallContext,
            _req: AutomationRunStartRequest,
        ) -> VibexResult<AutomationRun> {
            Err(unimplemented_err())
        }
        async fn list_automation_runs(
            &self,
            _req: AutomationRunListRequest,
        ) -> VibexResult<Vec<AutomationRun>> {
            Ok(vec![])
        }
        async fn cancel_automation_run(
            &self,
            _ctx: &OperatorCallContext,
            _req: AutomationRunCancelRequest,
        ) -> VibexResult<AutomationRun> {
            Err(unimplemented_err())
        }
        async fn list_scheduled_tasks(
            &self,
            _req: ScheduledTaskListRequest,
        ) -> VibexResult<Vec<ScheduledTask>> {
            Ok(vec![])
        }
        async fn create_scheduled_task(
            &self,
            _ctx: &OperatorCallContext,
            _req: ScheduledTaskCreateRequest,
        ) -> VibexResult<ScheduledTask> {
            Err(unimplemented_err())
        }
        async fn update_scheduled_task(
            &self,
            _ctx: &OperatorCallContext,
            _req: ScheduledTaskUpdateRequest,
        ) -> VibexResult<ScheduledTask> {
            Err(unimplemented_err())
        }
        async fn set_scheduled_task_status(
            &self,
            _ctx: &OperatorCallContext,
            _task_id: ScheduledTaskId,
            _status: ScheduledTaskStatus,
        ) -> VibexResult<ScheduledTask> {
            Err(unimplemented_err())
        }
        async fn delete_scheduled_task(
            &self,
            _ctx: &OperatorCallContext,
            _task_id: ScheduledTaskId,
        ) -> VibexResult<()> {
            Ok(())
        }
        async fn list_scheduled_task_runs(
            &self,
            _req: ScheduledTaskRunListRequest,
        ) -> VibexResult<Vec<ScheduledTaskRun>> {
            Ok(vec![])
        }
        async fn list_providers(
            &self,
            _include_hidden: bool,
            _agent_id: Option<vibex_core::AgentId>,
        ) -> VibexResult<vibex_core::OperatorProvidersSnapshot> {
            Ok(vibex_core::OperatorProvidersSnapshot {
                model_provider_profiles: self.model_providers.lock().unwrap().clone(),
                provider_profiles: vec![],
                agent_model_provider_bindings: vec![],
                model_routes: vec![],
                agent_model_route_bindings: vec![],
                agent_model_source_defaults: vec![],
            })
        }
        async fn create_model_provider(
            &self,
            _ctx: &OperatorCallContext,
            _request: vibex_core::ModelProviderProfileCreateRequest,
        ) -> VibexResult<vibex_core::ModelProviderProfile> {
            Err(unimplemented_err())
        }
        async fn update_model_provider(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::ModelProviderProfileUpdateRequest,
        ) -> VibexResult<vibex_core::ModelProviderProfile> {
            let mut providers = self.model_providers.lock().unwrap();
            let slot = providers
                .iter_mut()
                .find(|p| p.id == request.profile.id)
                .ok_or_else(|| {
                    VibexError::validation(
                        "model_provider_profile_not_found",
                        "model provider profile not found",
                    )
                })?;
            if slot.revision != request.expected_revision {
                return Err(VibexError::validation(
                    "model_provider_revision_conflict",
                    "expectedRevision does not match current revision",
                ));
            }
            let mut updated = request.profile;
            updated.revision += 1;
            *slot = updated.clone();
            Ok(updated)
        }
        async fn delete_model_provider(
            &self,
            _ctx: &OperatorCallContext,
            _model_provider_profile_id: vibex_core::ModelProviderProfileId,
        ) -> VibexResult<()> {
            Ok(())
        }
        async fn mutate_provider_secret(
            &self,
            _ctx: &OperatorCallContext,
            _request: vibex_core::ProviderCredentialSecretMutationRequest,
        ) -> VibexResult<vibex_core::ModelProviderProfile> {
            Err(unimplemented_err())
        }
        async fn test_model_provider(
            &self,
            _model_provider_profile_id: vibex_core::ModelProviderProfileId,
        ) -> VibexResult<vibex_core::ModelProviderTestResult> {
            Err(unimplemented_err())
        }
        async fn fetch_model_provider_models(
            &self,
            _model_provider_profile_id: vibex_core::ModelProviderProfileId,
        ) -> VibexResult<vibex_core::ModelProviderFetchModelsResponse> {
            Err(unimplemented_err())
        }
        async fn create_model_provider_binding(
            &self,
            _ctx: &OperatorCallContext,
            _request: vibex_core::AgentModelProviderBindingCreateRequest,
        ) -> VibexResult<vibex_core::AgentModelProviderBinding> {
            Err(unimplemented_err())
        }
        async fn update_model_provider_binding(
            &self,
            _ctx: &OperatorCallContext,
            _request: vibex_core::AgentModelProviderBindingUpdateRequest,
        ) -> VibexResult<vibex_core::AgentModelProviderBinding> {
            Err(unimplemented_err())
        }
        async fn create_provider_profile(
            &self,
            _ctx: &OperatorCallContext,
            _request: vibex_core::ProviderProfileCreateRequest,
        ) -> VibexResult<vibex_core::ProviderProfile> {
            Err(unimplemented_err())
        }
        async fn update_provider_profile(
            &self,
            _ctx: &OperatorCallContext,
            _request: vibex_core::ProviderProfileUpdateRequest,
        ) -> VibexResult<vibex_core::ProviderProfile> {
            Err(unimplemented_err())
        }
        async fn delete_provider_profile(
            &self,
            _ctx: &OperatorCallContext,
            _provider_profile_id: vibex_core::ProviderProfileId,
        ) -> VibexResult<()> {
            Ok(())
        }
        async fn create_model_route(
            &self,
            _ctx: &OperatorCallContext,
            route: vibex_core::ModelRoute,
        ) -> VibexResult<vibex_core::ModelRoute> {
            Ok(route)
        }
        async fn update_model_route(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::ModelRouteUpdateRequest,
        ) -> VibexResult<vibex_core::ModelRoute> {
            Ok(request.route)
        }
        async fn delete_model_route(
            &self,
            _ctx: &OperatorCallContext,
            _model_route_id: vibex_core::ModelRouteId,
        ) -> VibexResult<bool> {
            Ok(true)
        }
        async fn bind_model_route(
            &self,
            _ctx: &OperatorCallContext,
            agent_id: vibex_core::AgentId,
            model_route_id: vibex_core::ModelRouteId,
            make_default: bool,
        ) -> VibexResult<vibex_core::AgentModelRouteBinding> {
            Ok(vibex_core::AgentModelRouteBinding {
                id: vibex_core::AgentModelRouteBindingId::new(),
                agent_id,
                model_route_id,
                is_default: make_default,
                revision: 1,
                created_at_ms: 1,
                updated_at_ms: 1,
                deleted_at_ms: None,
            })
        }
        async fn unbind_model_route(
            &self,
            _ctx: &OperatorCallContext,
            _agent_id: vibex_core::AgentId,
            _model_route_id: vibex_core::ModelRouteId,
        ) -> VibexResult<bool> {
            Ok(true)
        }
        async fn set_agent_default_model_route(
            &self,
            _ctx: &OperatorCallContext,
            _agent_id: vibex_core::AgentId,
            _model_route_id: vibex_core::ModelRouteId,
        ) -> VibexResult<()> {
            Ok(())
        }
        async fn set_agent_model_source_default(
            &self,
            _ctx: &OperatorCallContext,
            _agent_id: vibex_core::AgentId,
            _scope: vibex_core::ProviderProfileDefaultScope,
            _source: Option<vibex_core::AgentModelSourceRef>,
        ) -> VibexResult<Option<vibex_core::AgentModelSourceDefault>> {
            Ok(None)
        }
        async fn list_agents(
            &self,
            _include_disabled: bool,
            _refresh_discovery: bool,
        ) -> VibexResult<vibex_core::OperatorAgentsSnapshot> {
            Ok(vibex_core::OperatorAgentsSnapshot {
                agents: vec![],
                catalog: vibex_core::AgentCatalogListResponse { agents: vec![] },
                auth_contexts: vec![],
            })
        }
        async fn create_custom_agent(
            &self,
            _ctx: &OperatorCallContext,
            _request: vibex_core::CustomAgentCreateRequest,
        ) -> VibexResult<vibex_core::AgentSnapshotEntry> {
            Err(unimplemented_err())
        }
        async fn delete_custom_agent(
            &self,
            _ctx: &OperatorCallContext,
            _agent_id: vibex_core::AgentId,
        ) -> VibexResult<()> {
            Ok(())
        }
        async fn update_agent_config(
            &self,
            _ctx: &OperatorCallContext,
            _request: vibex_core::AgentUpdateConfigRequest,
        ) -> VibexResult<vibex_core::AgentSnapshotEntry> {
            Err(unimplemented_err())
        }
        async fn manage_agent_install(
            &self,
            _ctx: &OperatorCallContext,
            _agent_id: vibex_core::AgentId,
            _action: vibex_core::OperatorAgentInstallAction,
        ) -> VibexResult<vibex_core::AgentManagedInstallState> {
            Ok(vibex_core::AgentManagedInstallState {
                managed: true,
                status: vibex_core::AgentManagedInstallStatus::Installed,
                distribution_kind: Some(vibex_core::AgentManagedDistributionKind::Npm),
                installed_version: Some("1.0.0".to_string()),
                available_version: Some("1.0.0".to_string()),
                last_error_code: None,
                last_error_message: None,
                updated_at_ms: Some(1),
                progress: None,
            })
        }
        async fn agent_auth_status(
            &self,
            request: vibex_core::OperatorAgentAuthStatusToolRequest,
        ) -> VibexResult<vibex_core::OperatorAgentAuthStatusResponse> {
            Ok(vibex_core::OperatorAgentAuthStatusResponse {
                agent_id: request.agent_id.clone(),
                supports_agent_account: true,
                auth_context: None,
                auth_catalog: vibex_core::AgentAuthCatalog {
                    agent_id: request.agent_id,
                    methods: vec![],
                    supports_logout: true,
                    status: vibex_core::AgentAuthStatus::Authenticated,
                    refreshed_at_ms: 1,
                },
                operation: None,
            })
        }
        async fn agent_auth_login(
            &self,
            _ctx: &OperatorCallContext,
            _request: vibex_core::OperatorAgentAuthLoginToolRequest,
        ) -> VibexResult<vibex_core::AgentAuthContextAuthenticateResult> {
            Err(unimplemented_err())
        }
        async fn agent_auth_action(
            &self,
            _ctx: &OperatorCallContext,
            _request: vibex_core::OperatorAgentAuthActionToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({ "ok": true }))
        }
        async fn list_remote_instances(&self) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "activeRuntimeId": "local",
                "instances": [],
                "sshProfiles": [],
                "wslProfiles": [],
            }))
        }
        async fn manage_remote_instance(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorManageRemoteInstanceToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "action": request.action,
                "instanceId": request.instance_id.unwrap_or_else(|| "local".to_string()),
                "activeRuntimeId": "local",
            }))
        }
        async fn manage_ssh_connection(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorManageSshConnectionToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "action": request.action,
                "profiles": [],
            }))
        }
        async fn manage_wsl_connection(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorManageWslConnectionToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "action": request.action,
                "profiles": [],
            }))
        }
        async fn clone_sessions(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorCloneSessionsToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "scope": request.scope,
                "targetInstanceId": request.target_instance_id.unwrap_or_else(|| "local".to_string()),
                "clonedCount": request.session_ids.len(),
                "importedSessions": [],
            }))
        }
        async fn export_session_clone_bundle(
            &self,
            request: vibex_core::SessionCloneExportRequest,
        ) -> VibexResult<vibex_core::SessionCloneBundle> {
            Ok(vibex_core::SessionCloneBundle {
                source_project_id: vibex_core::ProjectId::new(),
                source_workspace_root: self.sessions[0].workspace_root.clone(),
                sessions: vec![vibex_core::ExportedCloneSession {
                    source_session_id: request.session_ids[0].clone(),
                    title: "Exported".to_string(),
                    agent_id: self.sessions[0].agent_id.clone(),
                    safety: self.sessions[0].safety.clone(),
                    tools: self.sessions[0].tools.clone(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    last_message_at_ms: 1,
                    archived_at_ms: None,
                    runtime_selection: None,
                    provider_hint: None,
                    timeline_items: vec![],
                    native_artifact: None,
                    native_artifact_omitted: false,
                    source_workspace_root: None,
                }],
            })
        }
        async fn import_session_clone_bundle(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::SessionCloneImportRequest,
        ) -> VibexResult<vibex_core::SessionCloneImportResult> {
            Ok(vibex_core::SessionCloneImportResult {
                target_project_id: vibex_core::ProjectId::new(),
                target_workspace_id: self.sessions[0].workspace_id.clone(),
                target_workspace_root: request.target_workspace_root,
                imported_sessions: vec![],
            })
        }
        async fn transfer_session_clone_artifact(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorTransferSessionCloneArtifactToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "action": request.action,
                "transferId": request.transfer_id,
                "chunkIndex": request.chunk_index,
                "complete": true,
            }))
        }
        async fn list_terminals(
            &self,
            workspace_id: WorkspaceId,
        ) -> VibexResult<Vec<vibex_core::TerminalSession>> {
            let cwd = self
                .workspaces
                .iter()
                .find(|w| w.id == workspace_id)
                .map(|w| w.root_path.clone())
                .unwrap_or_else(|| "/srv/allowed".to_string());
            Ok(vec![vibex_core::TerminalSession {
                id: vibex_core::TerminalId::parse("terminal_allowed").unwrap(),
                workspace_id,
                title: "Shell".to_string(),
                shell: "/bin/bash".to_string(),
                cwd,
                rows: 24,
                cols: 80,
                status: vibex_core::TerminalStatus::Running,
                created_at_ms: 1,
                updated_at_ms: 1,
                closed_at_ms: None,
            }])
        }
        async fn read_terminal_output(
            &self,
            terminal_id: vibex_core::TerminalId,
        ) -> VibexResult<vibex_core::TerminalSnapshot> {
            let ws_id = if terminal_id.as_str() == "terminal_blocked" {
                self.workspaces[1].id.clone()
            } else {
                self.workspaces[0].id.clone()
            };
            Ok(vibex_core::TerminalSnapshot {
                session: vibex_core::TerminalSession {
                    id: terminal_id.clone(),
                    workspace_id: ws_id,
                    title: "Shell".to_string(),
                    shell: "/bin/bash".to_string(),
                    cwd: "/srv/allowed".to_string(),
                    rows: 24,
                    cols: 80,
                    status: vibex_core::TerminalStatus::Running,
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    closed_at_ms: None,
                },
                chunks: vec![
                    vibex_core::TerminalOutputChunk {
                        terminal_id: terminal_id.clone(),
                        sequence: 1,
                        data: "line 1\n".to_string(),
                        timestamp_ms: 10,
                    },
                    vibex_core::TerminalOutputChunk {
                        terminal_id,
                        sequence: 2,
                        data: "line 2\n".to_string(),
                        timestamp_ms: 20,
                    },
                ],
                next_sequence: 3,
            })
        }
        async fn create_terminal(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::TerminalCreateRequest,
        ) -> VibexResult<vibex_core::TerminalSession> {
            Ok(vibex_core::TerminalSession {
                id: vibex_core::TerminalId::new(),
                workspace_id: request.workspace_id,
                title: request.title.unwrap_or_else(|| "Shell".to_string()),
                shell: request.shell.unwrap_or_else(|| "/bin/bash".to_string()),
                cwd: request.cwd.unwrap_or_else(|| "/srv/allowed".to_string()),
                rows: request.rows,
                cols: request.cols,
                status: vibex_core::TerminalStatus::Running,
                created_at_ms: 1,
                updated_at_ms: 1,
                closed_at_ms: None,
            })
        }
        async fn send_terminal_input(
            &self,
            _ctx: &OperatorCallContext,
            _request: vibex_core::TerminalWriteRequest,
        ) -> VibexResult<()> {
            Ok(())
        }
        async fn resize_terminal(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::TerminalResizeRequest,
        ) -> VibexResult<vibex_core::TerminalSession> {
            Ok(vibex_core::TerminalSession {
                id: request.terminal_id,
                workspace_id: self.workspaces[0].id.clone(),
                title: "Shell".to_string(),
                shell: "/bin/bash".to_string(),
                cwd: "/srv/allowed".to_string(),
                rows: request.rows,
                cols: request.cols,
                status: vibex_core::TerminalStatus::Running,
                created_at_ms: 1,
                updated_at_ms: 2,
                closed_at_ms: None,
            })
        }
        async fn close_terminal(
            &self,
            _ctx: &OperatorCallContext,
            terminal_id: vibex_core::TerminalId,
        ) -> VibexResult<vibex_core::TerminalSession> {
            Ok(vibex_core::TerminalSession {
                id: terminal_id,
                workspace_id: self.workspaces[0].id.clone(),
                title: "Shell".to_string(),
                shell: "/bin/bash".to_string(),
                cwd: "/srv/allowed".to_string(),
                rows: 24,
                cols: 80,
                status: vibex_core::TerminalStatus::Killed,
                created_at_ms: 1,
                updated_at_ms: 2,
                closed_at_ms: Some(2),
            })
        }
        async fn restart_terminal(
            &self,
            _ctx: &OperatorCallContext,
            terminal_id: vibex_core::TerminalId,
            shell: Option<String>,
        ) -> VibexResult<vibex_core::TerminalSession> {
            Ok(vibex_core::TerminalSession {
                id: terminal_id,
                workspace_id: self.workspaces[0].id.clone(),
                title: "Shell".to_string(),
                shell: shell.unwrap_or_else(|| "/bin/bash".to_string()),
                cwd: "/srv/allowed".to_string(),
                rows: 24,
                cols: 80,
                status: vibex_core::TerminalStatus::Running,
                created_at_ms: 1,
                updated_at_ms: 3,
                closed_at_ms: None,
            })
        }
        async fn list_im_channels(
            &self,
            request: vibex_core::OperatorListImChannelsToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "channels": [],
                "includeDetails": request.include_details,
            }))
        }
        async fn create_im_channel(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorCreateImChannelToolRequest,
        ) -> VibexResult<vibex_core::ImChannelSummary> {
            Ok(vibex_core::ImChannelSummary {
                channel_id: vibex_core::ImChannelId::new(),
                display_name: request.draft.display_name,
                kind: request.draft.config.kind(),
                enabled: request.enabled.unwrap_or(false),
                configured: request.bot_token.is_some() || request.app_secret.is_some(),
                default_session: request.draft.default_session,
                event_filter: request.draft.event_filter,
                locale: request.draft.locale,
                status: vibex_core::ImChannelStatus::default(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
        }
        async fn update_im_channel(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorUpdateImChannelToolRequest,
        ) -> VibexResult<vibex_core::ImChannelSummary> {
            Ok(vibex_core::ImChannelSummary {
                channel_id: request.channel_id,
                display_name: "Updated IM".to_string(),
                kind: vibex_core::ImChannelKind::Telegram,
                enabled: request.enabled.unwrap_or(true),
                configured: true,
                default_session: request.default_session,
                event_filter: request.event_filter.unwrap_or_default(),
                locale: if request.clear_locale {
                    None
                } else {
                    request.locale
                },
                status: vibex_core::ImChannelStatus::default(),
                created_at_ms: 1,
                updated_at_ms: 2,
            })
        }
        async fn delete_im_channel(
            &self,
            _ctx: &OperatorCallContext,
            _channel_id: vibex_core::ImChannelId,
        ) -> VibexResult<()> {
            Ok(())
        }
        async fn test_im_channel(
            &self,
            _channel_id: vibex_core::ImChannelId,
        ) -> VibexResult<vibex_core::ImChannelTestReport> {
            Ok(vibex_core::ImChannelTestReport {
                ok: true,
                bot_name: Some("vibex_bot".to_string()),
                chat_title: Some("Ops".to_string()),
                warnings: vec![],
            })
        }
        async fn manage_im_pairing(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorManageImPairingToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "action": request.action,
                "ok": true,
            }))
        }
        async fn remote_pairing_status(
            &self,
            request: vibex_core::OperatorRemotePairingStatusToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "runtimeDisplayName": "Workstation",
                "connectedDeviceIds": [],
                "includeAudit": request.include_audit,
            }))
        }
        async fn manage_remote_pairing(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorManageRemotePairingToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "action": request.action,
                "ok": true,
            }))
        }
        async fn list_paired_devices(
            &self,
            request: vibex_core::OperatorListPairedDevicesToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "devices": [],
                "status": request.status,
            }))
        }
        async fn manage_paired_device(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorManagePairedDeviceToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "action": request.action,
                "deviceId": request.device_id,
                "displayName": request.display_name,
            }))
        }
        async fn list_worktrees(
            &self,
            workspace_id: WorkspaceId,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "workspaceId": workspace_id,
                "worktrees": [],
            }))
        }
        async fn worktree_snapshot(
            &self,
            workspace_id: WorkspaceId,
            include_readiness: bool,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "workspaceId": workspace_id,
                "includeReadiness": include_readiness,
            }))
        }
        async fn create_worktree(
            &self,
            _ctx: &OperatorCallContext,
            _request: vibex_core::GitWorktreeCreateRequest,
        ) -> VibexResult<vibex_core::GitWorktreeCreateResult> {
            Err(unimplemented_err())
        }
        async fn manage_worktree(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorManageWorktreeToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "action": request.action,
                "workspaceId": request.workspace_id,
                "newBranch": request.new_branch,
            }))
        }
        async fn open_project(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OpenWorkspaceRequest,
        ) -> VibexResult<(vibex_core::ProjectRecord, vibex_core::WorkspaceRecord)> {
            let project_id = vibex_core::ProjectId::new();
            let workspace_id = WorkspaceId::new();
            Ok((
                vibex_core::ProjectRecord {
                    id: project_id.clone(),
                    name: "Opened Project".to_string(),
                    root_path: request.root_path.clone(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                },
                vibex_core::WorkspaceRecord {
                    id: workspace_id,
                    project_id,
                    root_path: request.root_path,
                    mode: request
                        .mode
                        .unwrap_or(vibex_core::WorkspaceMode::CurrentCheckout),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                },
            ))
        }
        async fn delete_project(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorDeleteProjectToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "deleted": true,
                "projectId": request.project_id,
                "workspaceId": request.workspace_id,
            }))
        }
        async fn list_mcp_servers(&self) -> VibexResult<Vec<vibex_core::McpServer>> {
            Ok(vec![
                vibex_core::McpServer {
                    id: vibex_core::McpServerId::new(),
                    display_name: "Allowed MCP".to_string(),
                    transport_kind: vibex_core::McpServerTransportKind::Stdio,
                    status: vibex_core::McpServerStatus::Enabled,
                    scope_kind: vibex_core::McpServerScopeKind::Workspace,
                    project_id: Some(self.workspaces[0].project_id.clone()),
                    workspace_id: Some(self.workspaces[0].id.clone()),
                    command: Some("npx".to_string()),
                    args: vec![],
                    env: vec![],
                    url: None,
                    headers: vec![],
                    description: None,
                    tags: vec![],
                    secret_references: vec![],
                    provider_matrix: vec![],
                    agent_matrix: vec![
                        vibex_core::McpServerAgentMatrix {
                            agent_id: AgentId::parse("codex").unwrap(),
                            enabled: true,
                            source_kind: vibex_core::ResourceAgentMatrixSourceKind::Manual,
                            updated_at_ms: 1,
                        },
                        vibex_core::McpServerAgentMatrix {
                            agent_id: AgentId::parse("claude-code").unwrap(),
                            enabled: true,
                            source_kind: vibex_core::ResourceAgentMatrixSourceKind::Manual,
                            updated_at_ms: 1,
                        },
                    ],
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    deleted_at_ms: None,
                },
                vibex_core::McpServer {
                    id: vibex_core::McpServerId::new(),
                    display_name: "Secret MCP".to_string(),
                    transport_kind: vibex_core::McpServerTransportKind::Stdio,
                    status: vibex_core::McpServerStatus::Enabled,
                    scope_kind: vibex_core::McpServerScopeKind::Workspace,
                    project_id: Some(self.workspaces[1].project_id.clone()),
                    workspace_id: Some(self.workspaces[1].id.clone()),
                    command: Some("npx".to_string()),
                    args: vec![],
                    env: vec![],
                    url: None,
                    headers: vec![],
                    description: None,
                    tags: vec![],
                    secret_references: vec![],
                    provider_matrix: vec![],
                    agent_matrix: vec![],
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    deleted_at_ms: None,
                },
            ])
        }
        async fn list_skills(&self) -> VibexResult<Vec<vibex_core::Skill>> {
            Ok(vec![])
        }
        async fn list_prompts(&self) -> VibexResult<Vec<vibex_core::Prompt>> {
            Ok(vec![])
        }
        async fn manage_mcp_server(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorManageMcpServerToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({ "ok": true, "action": request.action }))
        }
        async fn manage_skill(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorManageSkillToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({ "ok": true, "action": request.action }))
        }
        async fn manage_prompt(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorManagePromptToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({ "ok": true, "action": request.action }))
        }
        async fn get_agent_quota(
            &self,
            agent_id: AgentId,
            _force_refresh: bool,
        ) -> VibexResult<vibex_core::AgentSubscriptionQuota> {
            Ok(vibex_core::AgentSubscriptionQuota {
                agent_id: agent_id.clone(),
                agent_label: agent_id.as_str().to_string(),
                status: vibex_core::AgentQuotaStatus::Available,
                source: "fake".to_string(),
                account_label: Some("user@example.com".to_string()),
                plan_label: Some("Pro".to_string()),
                auth_mode: None,
                windows: vec![],
                balances: vec![],
                details: vec![],
                note: None,
                fetched_at_ms: 100,
            })
        }
        async fn list_all_agent_quotas(
            &self,
            force_refresh: bool,
        ) -> VibexResult<vibex_core::AgentSubscriptionQuotaList> {
            Ok(vibex_core::AgentSubscriptionQuotaList {
                items: vec![
                    self.get_agent_quota(AgentId::parse("codex").unwrap(), force_refresh)
                        .await?,
                    self.get_agent_quota(AgentId::parse("claude-code").unwrap(), force_refresh)
                        .await?,
                ],
                fetched_at_ms: 100,
            })
        }
        async fn manage_app_update(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorManageAppUpdateToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "ok": true,
                "action": request.action,
                "state": { "kind": "idle" }
            }))
        }
        async fn get_preferences(
            &self,
            request: vibex_core::OperatorGetPreferencesToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "section": request.section,
                "messageReactions": { "enabled": true }
            }))
        }
        async fn update_preferences(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorUpdatePreferencesToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "updated": true,
                "testedProxy": request.test_network_proxy
            }))
        }
        async fn export_diagnostics(
            &self,
            _ctx: &OperatorCallContext,
            request: vibex_core::OperatorExportDiagnosticsToolRequest,
        ) -> VibexResult<serde_json::Value> {
            Ok(serde_json::json!({
                "destination": request.destination_path.unwrap_or_else(|| "/srv/allowed/diagnostics.json".to_string()),
                "writtenToDisk": request.write_to_disk,
                "redactionVerified": true
            }))
        }
    }

    fn temp_db(label: &str) -> (PathBuf, OperatorDb) {
        let dir = std::env::temp_dir().join(format!(
            "vibex_op_test_{label}_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("vibex.db");
        let db = OperatorDb::open(&db_path).unwrap();
        (dir, db)
    }

    pub(crate) fn sample_test_service(label: &str) -> (PathBuf, Arc<OperatorService>) {
        let (dir, db) = temp_db(label);
        let service = OperatorService::new(db, Arc::new(FakeOperatorPort::sample()));
        (dir, service)
    }

    #[tokio::test]
    async fn http_mcp_allowlist_rate_limit_exemption_and_sse_revocation() {
        let (dir, db) = temp_db("e2e");
        let fake = FakeOperatorPort::sample();
        let allowed_sid = fake.sessions[0].id.clone();
        let blocked_sid = fake.sessions[1].id.clone();
        let perm_id = fake.permission.id.clone();

        let service = OperatorService::new(db, Arc::new(fake));

        // Disabled by default -> start_operator_http_server returns None.
        let default_cfg = service.db().load_config().unwrap();
        assert!(!default_cfg.enabled);
        assert!(
            start_operator_http_server(Arc::clone(&service), &default_cfg)
                .await
                .unwrap()
                .is_none()
        );

        let enabled_cfg = service
            .update_config(&OperatorConfig {
                enabled: true,
                listen_host: "127.0.0.1".to_string(),
                listen_port: 0,
                ..OperatorConfig::default()
            })
            .unwrap();
        let server = start_operator_http_server(Arc::clone(&service), &enabled_cfg)
            .await
            .unwrap()
            .expect("server starts when enabled");
        let base = server.endpoint_base_url();

        let issued = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Scoped Approver".to_string(),
                preset: OperatorPreset::Approver,
                extra_scopes: vec![OperatorScope::SessionsManage],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                approval_policy: None,
                rate_limit_per_minute: Some(1),
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 0. Health probe, tool listing, and JSON 404 fallback.
        let health_resp: serde_json::Value = client
            .get(format!("{base}/operator/v1/health"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health_resp["ok"], true);

        let tools_unauth = client
            .get(format!("{base}/operator/v1/tools"))
            .send()
            .await
            .unwrap();
        assert_eq!(tools_unauth.status().as_u16(), 401);

        let tools_resp: OperatorHttpEnvelope = client
            .get(format!("{base}/operator/v1/tools"))
            .bearer_auth(&issued.secret)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(tools_resp.ok);
        let tools_arr = tools_resp.result.unwrap()["tools"]
            .as_array()
            .unwrap()
            .clone();
        assert!(tools_arr.iter().any(|t| t["name"] == "vibex_list_sessions"));

        let missing_resp = client
            .get(format!("{base}/operator/v1/does-not-exist"))
            .send()
            .await
            .unwrap();
        assert_eq!(missing_resp.status().as_u16(), 404);
        let missing_json: OperatorHttpEnvelope = missing_resp.json().await.unwrap();
        assert!(!missing_json.ok);
        assert_eq!(missing_json.error.unwrap().code, "operator_route_not_found");

        // 1. Query-string token must be rejected with 400 (middleware rejects
        // the `token` query parameter key without inspecting its value).
        let query_tok_resp = client
            .post(format!(
                "{base}/operator/v1/tools/vibex_list_sessions?token=forbidden-query-param"
            ))
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(query_tok_resp.status().as_u16(), 400);
        let query_tok_json: OperatorHttpEnvelope = query_tok_resp.json().await.unwrap();
        assert!(!query_tok_json.ok);
        assert_eq!(
            query_tok_json.error.unwrap().code,
            "operator_query_token_forbidden"
        );

        // 2. Browser Origin header must be rejected with 403 by default.
        let origin_resp = client
            .post(format!("{base}/operator/v1/tools/vibex_list_sessions"))
            .bearer_auth(&issued.secret)
            .header("Origin", "https://evil.example")
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(origin_resp.status().as_u16(), 403);

        // 3. List sessions filters out blocked workspace/agent AND consumes the 1/min rate budget.
        let list_resp: OperatorHttpEnvelope = client
            .post(format!("{base}/operator/v1/tools/vibex_list_sessions"))
            .bearer_auth(&issued.secret)
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(list_resp.ok);
        let arr = list_resp.result.unwrap().as_array().unwrap().clone();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["id"], allowed_sid.as_str());

        // 4. Second non-exempt request hits 429 rate limit.
        let limited_resp = client
            .post(format!("{base}/operator/v1/tools/vibex_get_session"))
            .bearer_auth(&issued.secret)
            .json(&serde_json::json!({ "sessionId": allowed_sid }))
            .send()
            .await
            .unwrap();
        assert_eq!(limited_resp.status().as_u16(), 429);

        // 5. Approval resolution IS exempt from rate limit and succeeds with Operator attribution!
        let approve_resp: OperatorHttpEnvelope = client
            .post(format!("{base}/operator/v1/tools/vibex_resolve_permission"))
            .bearer_auth(&issued.secret)
            .json(&serde_json::json!({
                "sessionId": allowed_sid,
                "requestId": perm_id,
                "response": "approve"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(approve_resp.ok);

        // Raise rate limit to test allowlist denial, idempotency conflict, MCP, and SSE revocation.
        service
            .update_principal(&OperatorUpdatePrincipalRequest {
                principal_id: issued.principal.principal_id.clone(),
                display_name: None,
                scopes: None,
                workspace_allowlist: None,
                agent_allowlist: None,
                approval_policy: None,
                clear_approval_policy: false,
                rate_limit_per_minute: Some(100),
                clear_rate_limit: false,
                webhook_url: None,
                clear_webhook: false,
                webhook_secret: None,
            })
            .unwrap();

        // 6. Accessing blocked session returns 403.
        let blocked_resp = client
            .post(format!("{base}/operator/v1/tools/vibex_get_session"))
            .bearer_auth(&issued.secret)
            .json(&serde_json::json!({ "sessionId": blocked_sid }))
            .send()
            .await
            .unwrap();
        assert_eq!(blocked_resp.status().as_u16(), 403);

        // 7. Idempotency replays identical payload and rejects conflicting payload with 409.
        let r1: OperatorHttpEnvelope = client
            .post(format!("{base}/operator/v1/tools/vibex_rename_session"))
            .bearer_auth(&issued.secret)
            .json(&serde_json::json!({
                "rename": { "sessionId": allowed_sid, "title": "Title A" },
                "idempotencyKey": "idem-1"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(r1.ok);

        let conflict = client
            .post(format!("{base}/operator/v1/tools/vibex_rename_session"))
            .bearer_auth(&issued.secret)
            .json(&serde_json::json!({
                "rename": { "sessionId": allowed_sid, "title": "Title B" },
                "idempotencyKey": "idem-1"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(conflict.status().as_u16(), 409);

        // 8. MCP initialize + tools/list + SSE live event + immediate SSE termination on revoke.
        let init_resp = client
            .post(format!("{base}/operator/mcp"))
            .bearer_auth(&issued.secret)
            .json(&serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2025-03-26" }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(init_resp.status().as_u16(), 200);
        let mcp_sid = init_resp
            .headers()
            .get("mcp-session-id")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();

        let sse_resp = client
            .get(format!("{base}/operator/mcp"))
            .bearer_auth(&issued.secret)
            .header("Mcp-Session-Id", &mcp_sid)
            .send()
            .await
            .unwrap();
        assert_eq!(sse_resp.status().as_u16(), 200);
        let mut sse_stream = sse_resp.bytes_stream();

        service
            .emit_event(
                OperatorEventKind::TurnCompleted,
                Some(allowed_sid),
                Some("/srv/allowed/project".to_string()),
                Some("codex".to_string()),
                serde_json::json!({"ok": true}),
            )
            .unwrap();

        let first_chunk = tokio::time::timeout(Duration::from_secs(3), sse_stream.next())
            .await
            .expect("SSE event arrives")
            .expect("stream item")
            .expect("bytes");
        let chunk_str = String::from_utf8_lossy(&first_chunk);
        assert!(chunk_str.contains("notifications/vibex/event"));

        // Revoking principal immediately closes active SSE stream!
        service
            .revoke_principal(&issued.principal.principal_id)
            .unwrap();
        let closed = tokio::time::timeout(Duration::from_secs(3), sse_stream.next())
            .await
            .expect("SSE stream closes promptly after revoke");
        assert!(closed.is_none());

        server.shutdown().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn operator_reads_timeline_attachments_over_http_and_mcp() {
        let dir = std::env::temp_dir().join(format!(
            "vibex_operator_attach_test_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // Create a real local PNG file and a UTF-8 markdown file.
        let png_bytes: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52,
        ];
        let png_path = dir.join("screenshot 1.png");
        std::fs::write(&png_path, &png_bytes).unwrap();
        let png_uri = url::Url::from_file_path(&png_path).unwrap().to_string();

        let txt_path = dir.join("notes.md");
        let txt_body = "# Bug report\nImage attached.\n";
        std::fs::write(&txt_path, txt_body).unwrap();

        let mut port = FakeOperatorPort::sample();
        let allowed_sid = port.sessions[0].id.clone();
        let blocked_sid = port.sessions[1].id.clone();

        port.timeline_items.push(TimelineItem {
            id: TimelineItemId::new(),
            session_id: allowed_sid.clone(),
            sequence: 7,
            timestamp_ms: 1000,
            source: TimelineSource::User,
            kind: TimelineItemKind::UserMessage,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload: TimelinePayload::UserMessage(UserMessagePayload {
                text: "Please check this screenshot and notes".to_string(),
                attachments: vec![
                    MessageAttachment {
                        label: "screenshot 1.png".to_string(),
                        mime_type: None,
                        uri: Some(png_uri),
                        inline_text_offset: None,
                    },
                    MessageAttachment {
                        label: "notes.md".to_string(),
                        mime_type: Some("text/markdown".to_string()),
                        uri: Some(txt_path.to_string_lossy().into_owned()),
                        inline_text_offset: None,
                    },
                ],
                ..UserMessagePayload::default()
            }),
        });

        let db = OperatorDb::open(dir.join("vibex.db")).unwrap();
        let service = OperatorService::new(db, Arc::new(port));
        let enabled_cfg = service
            .update_config(&OperatorConfig {
                enabled: true,
                listen_host: "127.0.0.1".to_string(),
                listen_port: 0,
                ..OperatorConfig::default()
            })
            .unwrap();
        let server = start_operator_http_server(Arc::clone(&service), &enabled_cfg)
            .await
            .unwrap()
            .expect("server starts");
        let base = server.endpoint_base_url();

        let issued = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Attachment Reader".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                approval_policy: None,
                rate_limit_per_minute: Some(100),
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 1. Default vibex_fetch_timeline keeps original file URI.
        let plain_tl: OperatorHttpEnvelope = client
            .post(format!("{base}/operator/v1/tools/vibex_fetch_timeline"))
            .bearer_auth(&issued.secret)
            .json(&serde_json::json!({
                "fetch": { "sessionId": allowed_sid, "limit": 20 }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(plain_tl.ok);
        let plain_uri =
            plain_tl.result.unwrap()["items"][0]["payload"]["data"]["attachments"][0]["uri"]
                .as_str()
                .unwrap()
                .to_string();
        assert!(plain_uri.starts_with("file://"));

        // 2. vibex_fetch_timeline with inlineAttachments: true materializes data URIs.
        let inlined_tl: OperatorHttpEnvelope = client
            .post(format!("{base}/operator/v1/tools/vibex_fetch_timeline"))
            .bearer_auth(&issued.secret)
            .json(&serde_json::json!({
                "fetch": { "sessionId": allowed_sid, "limit": 20 },
                "inlineAttachments": true
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(inlined_tl.ok);
        let inlined_uri = inlined_tl.result.unwrap()["items"][0]["payload"]["data"]["attachments"]
            [0]["uri"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(inlined_uri.starts_with("data:image/png;base64,"));

        // 3. vibex_read_timeline_attachment reads image & text attachments.
        let img_resp: OperatorHttpEnvelope = client
            .post(format!(
                "{base}/operator/v1/tools/vibex_read_timeline_attachment"
            ))
            .bearer_auth(&issued.secret)
            .json(&serde_json::json!({
                "sessionId": allowed_sid,
                "sequence": 7,
                "attachmentIndex": 0
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(img_resp.ok);
        let img_res = img_resp.result.unwrap();
        assert_eq!(img_res["mimeType"], "image/png");
        assert_eq!(img_res["sizeBytes"], png_bytes.len() as u64);
        assert_eq!(img_res["truncated"], false);
        assert!(
            img_res["dataUri"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );

        let txt_resp: OperatorHttpEnvelope = client
            .post(format!(
                "{base}/operator/v1/tools/vibex_read_timeline_attachment"
            ))
            .bearer_auth(&issued.secret)
            .json(&serde_json::json!({
                "sessionId": allowed_sid,
                "sequence": 7,
                "attachmentIndex": 1
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(txt_resp.ok);
        let txt_res = txt_resp.result.unwrap();
        assert_eq!(txt_res["mimeType"], "text/markdown");
        assert_eq!(txt_res["textContent"], txt_body);

        // 4. MCP tools/call returns native MCP image content block for image attachments.
        let mcp_resp: serde_json::Value = client
            .post(format!("{base}/operator/mcp"))
            .bearer_auth(&issued.secret)
            .json(&serde_json::json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {
                    "name": "vibex_read_timeline_attachment",
                    "arguments": {
                        "sessionId": allowed_sid,
                        "sequence": 7,
                        "attachmentIndex": 0
                    }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let mcp_content = mcp_resp["result"]["content"].as_array().unwrap();
        assert_eq!(mcp_content.len(), 2);
        assert_eq!(mcp_content[0]["type"], "image");
        assert_eq!(mcp_content[0]["mimeType"], "image/png");
        assert_eq!(mcp_content[1]["type"], "text");

        // 5. Raw HTTP GET download returns binary bytes and Content-Type.
        let raw_resp = client
            .get(format!(
                "{base}/operator/v1/sessions/{allowed_sid}/timeline/7/attachments/0"
            ))
            .bearer_auth(&issued.secret)
            .send()
            .await
            .unwrap();
        assert_eq!(raw_resp.status().as_u16(), 200);
        assert_eq!(
            raw_resp
                .headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap(),
            "image/png"
        );
        let downloaded = raw_resp.bytes().await.unwrap();
        assert_eq!(downloaded.as_ref(), png_bytes.as_slice());

        // 6. Blocked session returns 403.
        let denied = client
            .get(format!(
                "{base}/operator/v1/sessions/{blocked_sid}/timeline/7/attachments/0"
            ))
            .bearer_auth(&issued.secret)
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status().as_u16(), 403);

        server.shutdown().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn numeric_bounds_and_sidebar_and_path_mutations_are_enforced() {
        let dir = std::env::temp_dir().join(format!("vibex-op-ext-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let port = Arc::new(FakeOperatorPort::sample());
        let allowed_sid = port.sessions[0].id.clone();
        let blocked_sid = port.sessions[1].id.clone();
        let allowed_ws = port.workspaces[0].id.clone();
        let blocked_ws = port.workspaces[1].id.clone();

        let db = OperatorDb::open(dir.join("vibex.db")).unwrap();
        let service = OperatorService::new(db, port.clone());

        let issued = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Manager".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![OperatorScope::FilesWrite],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                approval_policy: None,
                rate_limit_per_minute: Some(200),
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        // 1. Numeric bounds validation rejects limit=0 and out-of-range values
        let bad_tl_zero = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::FETCH_TIMELINE,
                serde_json::json!({ "fetch": { "sessionId": allowed_sid, "limit": 0 } }),
            )
            .await;
        assert_eq!(
            bad_tl_zero.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        let bad_tl_high = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::FETCH_TIMELINE,
                serde_json::json!({ "fetch": { "sessionId": allowed_sid, "limit": 501 } }),
            )
            .await;
        assert_eq!(
            bad_tl_high.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        let bad_poll = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::POLL_EVENTS,
                serde_json::json!({ "limit": 0 }),
            )
            .await;
        assert_eq!(
            bad_poll.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        // 2. Sidebar pin, folder CRUD, move items, and allowlist filtering
        let pin_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::PIN_SESSION,
                serde_json::json!({ "sessionId": allowed_sid, "pinned": true }),
            )
            .await;
        let pin_val = pin_ok.result.expect("pin allowed session succeeds");
        assert_eq!(
            pin_val["pinnedSessionIds"].as_array().unwrap(),
            &vec![serde_json::json!(allowed_sid.to_string())]
        );

        let pin_blocked = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::PIN_SESSION,
                serde_json::json!({ "sessionId": blocked_sid, "pinned": true }),
            )
            .await;
        assert_eq!(
            pin_blocked.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        let created_folder = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::CREATE_FOLDER,
                serde_json::json!({ "name": "Ops", "workspaceId": allowed_ws }),
            )
            .await
            .result
            .expect("create folder succeeds");
        let folder_id = created_folder["folders"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();

        let renamed = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::RENAME_FOLDER,
                serde_json::json!({ "folderId": folder_id, "name": "Operations" }),
            )
            .await
            .result
            .expect("rename folder succeeds");
        assert_eq!(renamed["folders"][0]["name"], "Operations");

        let moved = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::MOVE_SIDEBAR_ITEMS,
                serde_json::json!({
                    "items": [{ "kind": "session", "id": allowed_sid.to_string() }],
                    "anchor": { "kind": "folder", "id": folder_id },
                    "position": "into"
                }),
            )
            .await
            .result
            .expect("move sidebar items succeeds");
        assert!(moved["placements"].as_array().unwrap().iter().any(|p| {
            p["item"]["id"] == allowed_sid.to_string() && p["parentFolderId"] == folder_id
        }));

        let deleted_folder = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::DELETE_FOLDER,
                serde_json::json!({ "folderId": folder_id }),
            )
            .await
            .result
            .expect("delete folder succeeds");
        assert!(deleted_folder["folders"].as_array().unwrap().is_empty());

        // 3. Directory/path mutations honor workspace allowlist
        let mkdir_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::CREATE_DIRECTORY,
                serde_json::json!({ "workspaceId": allowed_ws, "path": "src/sub" }),
            )
            .await
            .result
            .expect("create directory succeeds");
        assert_eq!(mkdir_ok["created"], true);

        let rename_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::RENAME_PATH,
                serde_json::json!({ "workspaceId": allowed_ws, "path": "src/sub", "newPath": "src/sub2" }),
            )
            .await
            .result
            .expect("rename path succeeds");
        assert_eq!(rename_ok["renamed"], true);

        let del_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::DELETE_PATH,
                serde_json::json!({ "workspaceId": allowed_ws, "path": "src/sub2", "recursive": true }),
            )
            .await
            .result
            .expect("delete path succeeds");
        assert_eq!(del_ok["deleted"], true);

        let blocked_mkdir = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&issued.secret),
                tool_names::CREATE_DIRECTORY,
                serde_json::json!({ "workspaceId": blocked_ws, "path": "oops" }),
            )
            .await;
        assert_eq!(
            blocked_mkdir.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        assert_eq!(port.file_mutations.lock().unwrap().len(), 3);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn git_write_scope_and_validation_are_enforced() {
        let dir = std::env::temp_dir().join(format!("vibex-op-git-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = OperatorDb::open(dir.join("vibex.db")).unwrap();
        let port = Arc::new(FakeOperatorPort::sample());
        let allowed_ws = port.workspaces[0].id.clone();
        let blocked_ws = port.workspaces[1].id.clone();
        let service = Arc::new(OperatorService::new(db, port.clone()));

        // Read-only workbench principal cannot invoke git.write tools
        let reader = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Git Reader".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![],
                custom_scopes: Some(vec![OperatorScope::WorkbenchRead]),
                workspace_allowlist: vec!["/srv/allowed/project".to_string()],
                agent_allowlist: vec![],
                approval_policy: None,
                rate_limit_per_minute: Some(60),
                webhook_url: None,
                webhook_secret: None,
                ttl_days: 30,
            })
            .unwrap();

        let denied = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::GIT_STAGE,
                serde_json::json!({ "workspaceId": allowed_ws, "paths": ["README.md"] }),
            )
            .await;
        assert_eq!(denied.result.unwrap_err().code, "operator_scope_denied");

        // Blame line range validation
        let zero_start = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::GIT_BLAME,
                serde_json::json!({ "workspaceId": allowed_ws, "path": "README.md", "startLine": 0 }),
            )
            .await;
        assert_eq!(
            zero_start.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        let inverted_range = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::GIT_BLAME,
                serde_json::json!({ "workspaceId": allowed_ws, "path": "README.md", "startLine": 10, "endLine": 5 }),
            )
            .await;
        assert_eq!(
            inverted_range.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        let blame_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::GIT_BLAME,
                serde_json::json!({ "workspaceId": allowed_ws, "path": "README.md", "startLine": 1, "endLine": 10 }),
            )
            .await;
        assert!(blame_ok.result.is_ok());

        // Principal with git.write succeeds on allowed workspace and is blocked on disallowed workspace
        let writer = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Git Writer".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![],
                custom_scopes: Some(vec![OperatorScope::WorkbenchRead, OperatorScope::GitWrite]),
                workspace_allowlist: vec!["/srv/allowed/project".to_string()],
                agent_allowlist: vec![],
                approval_policy: None,
                rate_limit_per_minute: Some(60),
                webhook_url: None,
                webhook_secret: None,
                ttl_days: 30,
            })
            .unwrap();

        for (tool, args) in [
            (
                tool_names::GIT_STAGE,
                serde_json::json!({ "workspaceId": allowed_ws, "paths": ["a.rs"] }),
            ),
            (
                tool_names::GIT_UNSTAGE,
                serde_json::json!({ "workspaceId": allowed_ws, "paths": ["a.rs"] }),
            ),
            (
                tool_names::GIT_DISCARD,
                serde_json::json!({ "workspaceId": allowed_ws, "paths": ["a.rs"] }),
            ),
            (
                tool_names::GIT_COMMIT,
                serde_json::json!({ "workspaceId": allowed_ws, "message": "test commit" }),
            ),
            (
                tool_names::GIT_BRANCH_CREATE,
                serde_json::json!({ "workspaceId": allowed_ws, "name": "feat/demo", "checkout": true }),
            ),
            (
                tool_names::GIT_BRANCH_CHECKOUT,
                serde_json::json!({ "workspaceId": allowed_ws, "name": "main" }),
            ),
            (
                tool_names::GIT_REMOTE_ACTION,
                serde_json::json!({ "workspaceId": allowed_ws, "kind": "fetch" }),
            ),
            (
                tool_names::GIT_MERGE,
                serde_json::json!({ "workspaceId": allowed_ws, "action": "merge", "sourceRef": "feat/demo" }),
            ),
            (
                tool_names::GIT_REBASE,
                serde_json::json!({ "workspaceId": allowed_ws, "action": "rebase", "ontoRef": "main" }),
            ),
            (
                tool_names::GIT_STASH,
                serde_json::json!({ "workspaceId": allowed_ws, "action": "push", "message": "wip" }),
            ),
        ] {
            let outcome = service
                .call_with_bearer(OperatorCallSurface::Http, Some(&writer.secret), tool, args)
                .await;
            assert!(
                outcome.result.is_ok(),
                "tool {tool} should succeed with git.write scope: {:?}",
                outcome.result
            );
        }

        let ws_denied = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&writer.secret),
                tool_names::GIT_COMMIT,
                serde_json::json!({ "workspaceId": blocked_ws, "message": "nope" }),
            )
            .await;
        assert_eq!(
            ws_denied.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn providers_manage_scope_and_agent_allowlist() {
        let (dir, db) = temp_db("providers_manage");
        let port = Arc::new(FakeOperatorPort::sample());
        let service = OperatorService::new(db, port);

        let admin = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Admin Without ProvidersManage".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![],
                custom_scopes: None,
                workspace_allowlist: vec![],
                agent_allowlist: vec![],
                approval_policy: None,
                rate_limit_per_minute: Some(60),
                webhook_url: None,
                webhook_secret: None,
                ttl_days: 30,
            })
            .unwrap();

        // Admin preset does NOT include providers.manage
        let denied = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::LIST_PROVIDERS,
                serde_json::json!({}),
            )
            .await;
        assert_eq!(denied.result.unwrap_err().code, "operator_scope_denied");

        let manager = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Provider Manager".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![],
                custom_scopes: Some(vec![OperatorScope::ProvidersManage]),
                workspace_allowlist: vec![],
                agent_allowlist: vec!["codex".to_string()],
                approval_policy: None,
                rate_limit_per_minute: Some(60),
                webhook_url: None,
                webhook_secret: None,
                ttl_days: 30,
            })
            .unwrap();

        // Allowed agent works
        let list_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&manager.secret),
                tool_names::LIST_PROVIDERS,
                serde_json::json!({ "agentId": "codex" }),
            )
            .await;
        assert!(list_ok.result.is_ok(), "{:?}", list_ok.result);

        let route_id = vibex_core::ModelRouteId::new();
        let bind_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&manager.secret),
                tool_names::BIND_MODEL_ROUTE,
                serde_json::json!({
                    "action": "bind",
                    "agentId": "codex",
                    "modelRouteId": route_id,
                    "makeDefault": true
                }),
            )
            .await;
        assert!(bind_ok.result.is_ok(), "{:?}", bind_ok.result);

        let default_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&manager.secret),
                tool_names::SET_AGENT_MODEL_SOURCE_DEFAULT,
                serde_json::json!({ "agentId": "codex", "source": null }),
            )
            .await;
        assert!(default_ok.result.is_ok(), "{:?}", default_ok.result);

        // Disallowed agent is blocked
        let agent_denied = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&manager.secret),
                tool_names::BIND_MODEL_ROUTE,
                serde_json::json!({
                    "action": "bind",
                    "agentId": "claude-code",
                    "modelRouteId": route_id
                }),
            )
            .await;
        assert_eq!(
            agent_denied.result.unwrap_err().code,
            "operator_agent_denied"
        );

        // Partial patch update_model_provider via top-level id + expectedRevision
        let snapshot: OperatorProvidersSnapshot =
            serde_json::from_value(list_ok.result.unwrap()).unwrap();
        let initial = snapshot.model_provider_profiles[0].clone();
        let patch_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&manager.secret),
                tool_names::UPDATE_MODEL_PROVIDER,
                serde_json::json!({
                    "id": initial.id,
                    "expectedRevision": initial.revision,
                    "displayName": "Patched OpenAI",
                    "defaultModelId": null
                }),
            )
            .await;
        let patched: ModelProviderProfile =
            serde_json::from_value(patch_ok.result.expect("partial patch succeeds")).unwrap();
        assert_eq!(patched.display_name, "Patched OpenAI");
        assert_eq!(patched.vendor_hint.as_deref(), Some("openai"));
        assert_eq!(patched.default_model_id, None);
        assert_eq!(patched.status, ModelProviderProfileStatus::Enabled);
        assert_eq!(patched.created_at_ms, 1_000);
        assert_eq!(patched.revision, 4);

        // Legacy wrapper with partial profile
        let legacy_partial_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&manager.secret),
                tool_names::UPDATE_MODEL_PROVIDER,
                serde_json::json!({
                    "update": {
                        "profile": {
                            "id": patched.id,
                            "status": "disabled"
                        },
                        "expectedRevision": patched.revision
                    }
                }),
            )
            .await;
        let legacy_patched: ModelProviderProfile = serde_json::from_value(
            legacy_partial_ok
                .result
                .expect("legacy partial wrapper succeeds"),
        )
        .unwrap();
        assert_eq!(legacy_patched.display_name, "Patched OpenAI");
        assert_eq!(legacy_patched.status, ModelProviderProfileStatus::Disabled);
        assert_eq!(legacy_patched.revision, 5);

        // Legacy wrapper with full ModelProviderProfile object
        let mut full_next = legacy_patched.clone();
        full_next.display_name = "Full Legacy OpenAI".to_string();
        let legacy_full_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&manager.secret),
                tool_names::UPDATE_MODEL_PROVIDER,
                serde_json::json!({
                    "update": {
                        "profile": full_next,
                        "expectedRevision": legacy_patched.revision
                    }
                }),
            )
            .await;
        let legacy_full: ModelProviderProfile =
            serde_json::from_value(legacy_full_ok.result.expect("legacy full profile succeeds"))
                .unwrap();
        assert_eq!(legacy_full.display_name, "Full Legacy OpenAI");
        assert_eq!(legacy_full.revision, 6);

        // Unknown id and missing required locator return clear errors
        let missing_profile = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&manager.secret),
                tool_names::UPDATE_MODEL_PROVIDER,
                serde_json::json!({
                    "id": ModelProviderProfileId::new(),
                    "expectedRevision": 1,
                    "displayName": "Nope"
                }),
            )
            .await;
        assert_eq!(
            missing_profile.result.unwrap_err().code,
            "model_provider_profile_not_found"
        );
        let missing_id = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&manager.secret),
                tool_names::UPDATE_MODEL_PROVIDER,
                serde_json::json!({ "displayName": "Missing Locator" }),
            )
            .await;
        assert_eq!(missing_id.result.unwrap_err().code, "invalid_arguments");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn agents_manage_scope_allowlist_and_validation() {
        let (dir, db) = temp_db("agents_manage");
        let port = Arc::new(FakeOperatorPort::sample());
        let service = OperatorService::new(db, port);

        let admin = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Admin Without AgentsManage".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![],
                custom_scopes: None,
                workspace_allowlist: vec![],
                agent_allowlist: vec![],
                approval_policy: None,
                rate_limit_per_minute: Some(60),
                webhook_url: None,
                webhook_secret: None,
                ttl_days: 30,
            })
            .unwrap();

        let denied = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::LIST_AGENTS,
                serde_json::json!({}),
            )
            .await;
        assert_eq!(denied.result.unwrap_err().code, "operator_scope_denied");

        let mgr = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Agent Manager".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![],
                custom_scopes: Some(vec![OperatorScope::AgentsManage]),
                workspace_allowlist: vec![],
                agent_allowlist: vec!["codex".to_string()],
                approval_policy: None,
                rate_limit_per_minute: Some(60),
                webhook_url: None,
                webhook_secret: None,
                ttl_days: 30,
            })
            .unwrap();

        let list_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::LIST_AGENTS,
                serde_json::json!({}),
            )
            .await;
        assert!(list_ok.result.is_ok(), "{:?}", list_ok.result);

        let install_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_AGENT_INSTALL,
                serde_json::json!({ "agentId": "codex", "action": "check_update" }),
            )
            .await;
        assert!(install_ok.result.is_ok(), "{:?}", install_ok.result);

        let install_denied = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_AGENT_INSTALL,
                serde_json::json!({ "agentId": "claude-code", "action": "install" }),
            )
            .await;
        assert_eq!(
            install_denied.result.unwrap_err().code,
            "operator_agent_denied"
        );

        let status_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::AGENT_AUTH_STATUS,
                serde_json::json!({ "agentId": "codex" }),
            )
            .await;
        assert!(status_ok.result.is_ok(), "{:?}", status_ok.result);

        let cancel_missing_op = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::AGENT_AUTH_ACTION,
                serde_json::json!({ "action": "cancel", "agentId": "codex" }),
            )
            .await;
        assert_eq!(
            cancel_missing_op.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        let action_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::AGENT_AUTH_ACTION,
                serde_json::json!({ "action": "logout_preview", "agentId": "codex" }),
            )
            .await;
        assert!(action_ok.result.is_ok(), "{:?}", action_ok.result);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn operator_admin_self_management_and_escalation_guard() {
        let (dir, db) = temp_db("operator_admin");
        let port = Arc::new(FakeOperatorPort::sample());
        let service = OperatorService::new(db, port);

        // Even the broad Admin preset must NOT be able to self-escalate via operator.admin tools.
        let preset_admin = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Preset Admin".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec![],
                agent_allowlist: vec![],
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue preset admin");

        let denied_issue = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&preset_admin.secret),
                tool_names::OPERATOR_ISSUE_TOKEN,
                serde_json::json!({ "displayName": "Escalated" }),
            )
            .await;
        assert_eq!(
            denied_issue.result.unwrap_err().code,
            "operator_scope_denied"
        );

        let denied_cfg = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&preset_admin.secret),
                tool_names::OPERATOR_UPDATE_CONFIG,
                serde_json::json!({ "enabled": false }),
            )
            .await;
        assert_eq!(denied_cfg.result.unwrap_err().code, "operator_scope_denied");

        // Explicitly grant operator.admin
        let super_admin = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Operator Super Admin".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![OperatorScope::OperatorAdmin],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec![],
                agent_allowlist: vec![],
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue super admin");

        let status = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_STATUS,
                serde_json::json!({}),
            )
            .await;
        assert!(status.result.is_ok(), "{:?}", status.result);

        let updated_cfg = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_UPDATE_CONFIG,
                serde_json::json!({ "enabled": true, "rateLimitPerMinute": 120 }),
            )
            .await
            .result
            .expect("update operator config");
        assert_eq!(updated_cfg["config"]["enabled"], true);
        assert_eq!(updated_cfg["config"]["rateLimitPerMinute"], 120);

        let issued = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_ISSUE_TOKEN,
                serde_json::json!({
                    "displayName": "Managed Bot",
                    "preset": "approver",
                    "ttlDays": 14,
                    "approvalPolicy": {
                        "rules": [],
                        "defaultDecision": "allow",
                        "elicitationDecision": "allow"
                    },
                    "webhookUrl": "https://example.com/hook",
                    "webhookSecret": "whsec_test"
                }),
            )
            .await
            .result
            .expect("issue managed bot");
        let bot_id = issued["principal"]["principalId"]
            .as_str()
            .expect("principalId")
            .to_string();
        assert!(issued["secret"].as_str().unwrap().starts_with("vbx_op_"));

        let listed = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_LIST_PRINCIPALS,
                serde_json::json!({}),
            )
            .await
            .result
            .expect("list principals");
        assert_eq!(listed["principals"].as_array().unwrap().len(), 3);

        let fetched = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_GET_PRINCIPAL,
                serde_json::json!({ "principalId": bot_id }),
            )
            .await
            .result
            .expect("get principal");
        assert_eq!(fetched["displayName"], "Managed Bot");
        assert_eq!(fetched["hasWebhookSecret"], true);

        let revealed = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_REVEAL_TOKEN,
                serde_json::json!({ "principalId": bot_id }),
            )
            .await
            .result
            .expect("reveal token");
        assert_eq!(revealed["secret"], issued["secret"]);

        let updated_principal = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_UPDATE_PRINCIPAL,
                serde_json::json!({
                    "principalId": bot_id,
                    "displayName": "Managed Bot v2",
                    "clearWebhook": true
                }),
            )
            .await
            .result
            .expect("update principal");
        assert_eq!(updated_principal["displayName"], "Managed Bot v2");
        assert!(updated_principal["webhookUrl"].is_null());

        let rotated = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_ROTATE_TOKEN,
                serde_json::json!({
                    "principalId": bot_id,
                    "overlapSeconds": 60,
                    "extendTtlDays": 30
                }),
            )
            .await
            .result
            .expect("rotate token");
        assert_ne!(rotated["secret"], issued["secret"]);

        let bad_audit = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_LIST_AUDIT,
                serde_json::json!({ "limit": 0 }),
            )
            .await;
        assert_eq!(
            bad_audit.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        let audit = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_LIST_AUDIT,
                serde_json::json!({ "limit": 20 }),
            )
            .await
            .result
            .expect("list audit");
        assert!(!audit["records"].as_array().unwrap().is_empty());

        let revoked = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_REVOKE_PRINCIPAL,
                serde_json::json!({ "principalId": bot_id }),
            )
            .await
            .result
            .expect("revoke principal");
        assert_eq!(revoked["status"], "revoked");

        let deleted = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_DELETE_PRINCIPAL,
                serde_json::json!({ "principalId": bot_id }),
            )
            .await
            .result
            .expect("delete principal");
        assert_eq!(deleted["principalId"], bot_id);

        let missing = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&super_admin.secret),
                tool_names::OPERATOR_GET_PRINCIPAL,
                serde_json::json!({ "principalId": bot_id }),
            )
            .await;
        assert_eq!(
            missing.result.unwrap_err().code,
            "operator_principal_not_found"
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn remote_manage_scope_validation_and_session_clone() {
        let (dir, db) = temp_db("remote_manage");
        let fake = FakeOperatorPort::sample();
        let allowed_sid = fake.sessions[0].id.clone();
        let blocked_sid = fake.sessions[1].id.clone();
        let service = OperatorService::new(db, Arc::new(fake));

        let admin = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Admin Preset Only".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec![],
                agent_allowlist: vec![],
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();
        let denied = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::LIST_REMOTE_INSTANCES,
                serde_json::json!({}),
            )
            .await;
        assert_eq!(denied.result.unwrap_err().code, "operator_scope_denied");

        let remote_mgr = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Remote Manager".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![OperatorScope::RemoteManage],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec![],
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        let listed = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&remote_mgr.secret),
                tool_names::LIST_REMOTE_INSTANCES,
                serde_json::json!({}),
            )
            .await
            .result
            .expect("list remote instances");
        assert_eq!(listed["activeRuntimeId"], "local");

        let bad_switch = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&remote_mgr.secret),
                tool_names::MANAGE_REMOTE_INSTANCE,
                serde_json::json!({ "action": "switch" }),
            )
            .await;
        assert_eq!(
            bad_switch.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        let ssh_list = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&remote_mgr.secret),
                tool_names::MANAGE_SSH_CONNECTION,
                serde_json::json!({ "action": "list_profiles" }),
            )
            .await
            .result
            .expect("list ssh profiles");
        assert_eq!(ssh_list["action"], "list_profiles");

        let wsl_list = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&remote_mgr.secret),
                tool_names::MANAGE_WSL_CONNECTION,
                serde_json::json!({ "action": "list_profiles" }),
            )
            .await
            .result
            .expect("list wsl profiles");
        assert_eq!(wsl_list["action"], "list_profiles");

        let blocked_export = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&remote_mgr.secret),
                tool_names::EXPORT_SESSION_CLONE_BUNDLE,
                serde_json::json!({ "sessionIds": [blocked_sid] }),
            )
            .await;
        assert_eq!(
            blocked_export.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        let exported = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&remote_mgr.secret),
                tool_names::EXPORT_SESSION_CLONE_BUNDLE,
                serde_json::json!({ "sessionIds": [allowed_sid.clone()] }),
            )
            .await
            .result
            .expect("export bundle");
        assert_eq!(exported["sessions"].as_array().unwrap().len(), 1);

        let blocked_import = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&remote_mgr.secret),
                tool_names::IMPORT_SESSION_CLONE_BUNDLE,
                serde_json::json!({
                    "bundle": exported,
                    "targetWorkspaceRoot": "/srv/secret/project"
                }),
            )
            .await;
        assert_eq!(
            blocked_import.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        let imported = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&remote_mgr.secret),
                tool_names::IMPORT_SESSION_CLONE_BUNDLE,
                serde_json::json!({
                    "bundle": exported,
                    "targetWorkspaceRoot": "/srv/allowed/cloned"
                }),
            )
            .await
            .result
            .expect("import bundle");
        assert_eq!(imported["targetWorkspaceRoot"], "/srv/allowed/cloned");

        let cloned = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&remote_mgr.secret),
                tool_names::CLONE_SESSIONS,
                serde_json::json!({
                    "scope": "single",
                    "sessionIds": [allowed_sid],
                    "targetWorkspaceRoot": "/srv/allowed/cloned2"
                }),
            )
            .await
            .result
            .expect("clone single session");
        assert_eq!(cloned["clonedCount"], 1);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn terminals_observation_and_manage_scope_enforcement() {
        let (dir, db) = temp_db("terminals");
        let fake = FakeOperatorPort::sample();
        let allowed_ws = fake.workspaces[0].id.clone();
        let blocked_ws = fake.workspaces[1].id.clone();
        let service = OperatorService::new(db, Arc::new(fake));

        let observer = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Terminal Observer".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![OperatorScope::WorkbenchRead],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec![],
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        let listed = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&observer.secret),
                tool_names::LIST_TERMINALS,
                serde_json::json!({}),
            )
            .await
            .result
            .expect("observer lists allowlisted terminals");
        assert_eq!(listed["terminals"].as_array().unwrap().len(), 1);

        let blocked_list = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&observer.secret),
                tool_names::LIST_TERMINALS,
                serde_json::json!({ "workspaceId": blocked_ws }),
            )
            .await;
        assert_eq!(
            blocked_list.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        let output = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&observer.secret),
                tool_names::READ_TERMINAL_OUTPUT,
                serde_json::json!({
                    "terminalId": "terminal_allowed",
                    "sinceSequence": 2,
                    "maxChunks": 10
                }),
            )
            .await
            .result
            .expect("observer reads terminal output");
        assert_eq!(output["chunks"].as_array().unwrap().len(), 1);
        assert_eq!(output["chunks"][0]["sequence"], 2);

        let blocked_output = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&observer.secret),
                tool_names::READ_TERMINAL_OUTPUT,
                serde_json::json!({ "terminalId": "terminal_blocked" }),
            )
            .await;
        assert_eq!(
            blocked_output.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        // Observer & Admin preset must not have terminals.manage
        let denied_write = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&observer.secret),
                tool_names::SEND_TERMINAL_INPUT,
                serde_json::json!({ "terminalId": "terminal_allowed", "data": "ls" }),
            )
            .await;
        assert_eq!(
            denied_write.result.unwrap_err().code,
            "operator_scope_denied"
        );

        let term_mgr = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Terminal Manager".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![OperatorScope::TerminalsManage],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec![],
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        let created = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&term_mgr.secret),
                tool_names::CREATE_TERMINAL,
                serde_json::json!({
                    "workspaceId": allowed_ws,
                    "title": "Build",
                    "rows": 30,
                    "cols": 120
                }),
            )
            .await
            .result
            .expect("create terminal");
        assert_eq!(created["rows"], 30);

        let sent = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&term_mgr.secret),
                tool_names::SEND_TERMINAL_INPUT,
                serde_json::json!({
                    "terminalId": "terminal_allowed",
                    "data": "cargo test",
                    "appendNewline": true
                }),
            )
            .await
            .result
            .expect("send input");
        assert_eq!(sent["bytesWritten"], 11);

        let bad_resize = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&term_mgr.secret),
                tool_names::RESIZE_TERMINAL,
                serde_json::json!({
                    "terminalId": "terminal_allowed",
                    "rows": 0,
                    "cols": 80
                }),
            )
            .await;
        assert_eq!(
            bad_resize.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        let resized = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&term_mgr.secret),
                tool_names::RESIZE_TERMINAL,
                serde_json::json!({
                    "terminalId": "terminal_allowed",
                    "rows": 40,
                    "cols": 140
                }),
            )
            .await
            .result
            .expect("resize terminal");
        assert_eq!(resized["rows"], 40);

        let restarted = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&term_mgr.secret),
                tool_names::RESTART_TERMINAL,
                serde_json::json!({
                    "terminalId": "terminal_allowed",
                    "shell": "/bin/zsh"
                }),
            )
            .await
            .result
            .expect("restart terminal");
        assert_eq!(restarted["shell"], "/bin/zsh");

        let closed = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&term_mgr.secret),
                tool_names::CLOSE_TERMINAL,
                serde_json::json!({ "terminalId": "terminal_allowed" }),
            )
            .await
            .result
            .expect("close terminal");
        assert_eq!(closed["status"], "killed");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn im_manage_and_mobile_pairing_scope_and_validation() {
        let (dir, db) = temp_db("im_mobile_pairing");
        let port = Arc::new(FakeOperatorPort::sample());
        let service = OperatorService::new(db, port);

        let admin = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Plain Admin".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![],
                custom_scopes: None,
                workspace_allowlist: vec![],
                agent_allowlist: vec![],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        // Plain Admin lacks both im.manage and remote.manage
        let denied_im = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::LIST_IM_CHANNELS,
                serde_json::json!({}),
            )
            .await;
        assert_eq!(denied_im.result.unwrap_err().code, "operator_scope_denied");

        let denied_remote = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::REMOTE_PAIRING_STATUS,
                serde_json::json!({}),
            )
            .await;
        assert_eq!(
            denied_remote.result.unwrap_err().code,
            "operator_scope_denied"
        );

        // Principal with im.manage + remote.manage
        let mgr = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "IM & Mobile Manager".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![OperatorScope::ImManage, OperatorScope::RemoteManage],
                custom_scopes: None,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec![],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        let created_im = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::CREATE_IM_CHANNEL,
                serde_json::json!({
                    "draft": {
                        "displayName": "Ops Bot",
                        "config": { "kind": "telegram", "chatId": "-10042" }
                    },
                    "botToken": "123:ABC",
                    "enabled": true
                }),
            )
            .await
            .result
            .expect("create IM channel");
        assert_eq!(created_im["configured"], true);
        let channel_id = created_im["channelId"].as_str().unwrap().to_string();

        // Update with empty payload fails validation
        let empty_update = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::UPDATE_IM_CHANNEL,
                serde_json::json!({ "channelId": channel_id }),
            )
            .await;
        assert_eq!(
            empty_update.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        // Group IM pairing without targetChatId fails validation
        let bad_group_pair = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_IM_PAIRING,
                serde_json::json!({
                    "action": "create_pairing_code",
                    "channelId": channel_id,
                    "scope": "group"
                }),
            )
            .await;
        assert_eq!(
            bad_group_pair.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        let tested = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::TEST_IM_CHANNEL,
                serde_json::json!({ "channelId": channel_id }),
            )
            .await
            .result
            .expect("test IM channel");
        assert_eq!(tested["ok"], true);

        let deleted = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::DELETE_IM_CHANNEL,
                serde_json::json!({ "channelId": channel_id }),
            )
            .await
            .result
            .expect("delete IM channel");
        assert_eq!(deleted["deleted"], true);

        // Mobile pairing & device management
        let status = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::REMOTE_PAIRING_STATUS,
                serde_json::json!({ "includeAudit": true }),
            )
            .await
            .result
            .expect("remote pairing status");
        assert_eq!(status["runtimeDisplayName"], "Workstation");

        let bad_direct = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_REMOTE_PAIRING,
                serde_json::json!({ "action": "enable_direct" }),
            )
            .await;
        assert_eq!(
            bad_direct.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        let lan_started = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_REMOTE_PAIRING,
                serde_json::json!({
                    "action": "start_lan_pairing",
                    "permissionLevel": "full_control"
                }),
            )
            .await
            .result
            .expect("start LAN pairing");
        assert_eq!(lan_started["ok"], true);

        let device_id = vibex_core::DeviceId::new();
        let bad_rename = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_PAIRED_DEVICE,
                serde_json::json!({
                    "action": "rename",
                    "deviceId": device_id
                }),
            )
            .await;
        assert_eq!(
            bad_rename.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        let renamed = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_PAIRED_DEVICE,
                serde_json::json!({
                    "action": "rename",
                    "deviceId": device_id,
                    "displayName": "iPhone 16 Pro"
                }),
            )
            .await
            .result
            .expect("rename paired device");
        assert_eq!(renamed["displayName"], "iPhone 16 Pro");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn worktree_lifecycle_and_projects_manage_enforcement() {
        let (dir, db) = temp_db("worktree_projects");
        let port = Arc::new(FakeOperatorPort::sample());
        let allowed_ws = port.workspaces[0].id.clone();
        let allowed_project = port.workspaces[0].project_id.clone();
        let denied_ws = port.workspaces[1].id.clone();
        let service = OperatorService::new(db, port);

        let admin = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Plain Admin".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![],
                custom_scopes: None,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec![],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        // Admin has workbench.read -> can list worktrees in allowed workspace, denied in other
        let list_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::LIST_WORKTREES,
                serde_json::json!({ "workspaceId": allowed_ws }),
            )
            .await;
        assert!(list_ok.result.is_ok());

        let list_denied = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::LIST_WORKTREES,
                serde_json::json!({ "workspaceId": denied_ws }),
            )
            .await;
        assert_eq!(
            list_denied.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        // Plain Admin lacks git.write and projects.manage
        let manage_denied = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::MANAGE_WORKTREE,
                serde_json::json!({
                    "action": "rename_branch",
                    "workspaceId": allowed_ws,
                    "newBranch": "feat/renamed"
                }),
            )
            .await;
        assert_eq!(
            manage_denied.result.unwrap_err().code,
            "operator_scope_denied"
        );

        let open_denied = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::OPEN_PROJECT,
                serde_json::json!({ "rootPath": "/srv/allowed/sub" }),
            )
            .await;
        assert_eq!(
            open_denied.result.unwrap_err().code,
            "operator_scope_denied"
        );

        // Principal with git.write + projects.manage, allowlisted to /srv/allowed
        let mgr = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Worktree & Project Mgr".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![
                    OperatorScope::WorkbenchRead,
                    OperatorScope::GitWrite,
                    OperatorScope::ProjectsManage,
                ],
                custom_scopes: None,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec![],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        let renamed = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_WORKTREE,
                serde_json::json!({
                    "action": "rename_branch",
                    "workspaceId": allowed_ws,
                    "newBranch": "feat/renamed"
                }),
            )
            .await
            .result
            .expect("rename worktree branch");
        assert_eq!(renamed["newBranch"], "feat/renamed");

        // Missing required payload for merge_preflight fails validation
        let bad_merge = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_WORKTREE,
                serde_json::json!({
                    "action": "merge_preflight",
                    "workspaceId": allowed_ws
                }),
            )
            .await;
        assert_eq!(
            bad_merge.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        // Open project outside allowlist fails with workspace denied
        let open_outside = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::OPEN_PROJECT,
                serde_json::json!({ "rootPath": "/srv/denied/repo" }),
            )
            .await;
        assert_eq!(
            open_outside.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        let opened = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::OPEN_PROJECT,
                serde_json::json!({ "rootPath": "/srv/allowed/new-repo" }),
            )
            .await
            .result
            .expect("open project");
        assert_eq!(opened["project"]["rootPath"], "/srv/allowed/new-repo");

        // Delete project requires exactly one of projectId or workspaceId
        let bad_delete = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::DELETE_PROJECT,
                serde_json::json!({}),
            )
            .await;
        assert_eq!(
            bad_delete.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        // Project spans both allowed and disallowed workspaces -> deleting by projectId is denied
        let denied_project_delete = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::DELETE_PROJECT,
                serde_json::json!({ "projectId": allowed_project }),
            )
            .await;
        assert_eq!(
            denied_project_delete.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        let deleted = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::DELETE_PROJECT,
                serde_json::json!({ "workspaceId": allowed_ws }),
            )
            .await
            .result
            .expect("delete allowed workspace");
        assert_eq!(deleted["deleted"], true);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn resources_manage_and_agent_quotas_enforcement() {
        let (dir, db) = temp_db("resources_quotas");
        let port = Arc::new(FakeOperatorPort::sample());
        let allowed_ws = port.workspaces[0].id.clone();
        let denied_ws = port.workspaces[1].id.clone();
        let service = OperatorService::new(db, port);

        let admin = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Scoped Admin".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![],
                custom_scopes: None,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        // List resources filters out denied workspace and strips disallowed agents from agentMatrix
        let listed = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::LIST_RESOURCES,
                serde_json::json!({ "kind": "all" }),
            )
            .await
            .result
            .expect("list resources");
        let servers = listed["mcpServers"].as_array().expect("mcpServers array");
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0]["displayName"], "Allowed MCP");
        let matrix = servers[0]["agentMatrix"]
            .as_array()
            .expect("agentMatrix array");
        assert_eq!(matrix.len(), 1);
        assert_eq!(matrix[0]["agentId"], "codex");

        // Agent quotas respects agentAllowlist both when listing all and when querying one agent
        let all_quotas = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::GET_AGENT_QUOTAS,
                serde_json::json!({}),
            )
            .await
            .result
            .expect("list all quotas");
        let items = all_quotas["items"].as_array().expect("quota items");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["agentId"], "codex");

        let denied_quota = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::GET_AGENT_QUOTAS,
                serde_json::json!({ "agentId": "claude-code" }),
            )
            .await;
        assert_eq!(
            denied_quota.result.unwrap_err().code,
            "operator_agent_denied"
        );

        // Plain Admin lacks resources.manage
        let manage_denied = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&admin.secret),
                tool_names::MANAGE_MCP_SERVER,
                serde_json::json!({ "action": "discover" }),
            )
            .await;
        assert_eq!(
            manage_denied.result.unwrap_err().code,
            "operator_scope_denied"
        );

        // Principal with resources.manage
        let mgr = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Resource Manager".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![OperatorScope::ResourcesManage],
                custom_scopes: None,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        let bad_delete = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_MCP_SERVER,
                serde_json::json!({ "action": "delete" }),
            )
            .await;
        assert_eq!(
            bad_delete.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        let denied_matrix = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_MCP_SERVER,
                serde_json::json!({
                    "action": "set_agent_matrix",
                    "mcpServerId": vibex_core::McpServerId::new(),
                    "agentMatrix": [{
                        "agentId": "claude-code",
                        "enabled": true,
                        "sourceKind": "manual",
                        "updatedAtMs": 1
                    }]
                }),
            )
            .await;
        assert_eq!(
            denied_matrix.result.unwrap_err().code,
            "operator_agent_denied"
        );

        let discover_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_MCP_SERVER,
                serde_json::json!({
                    "action": "discover",
                    "sourceAgentId": "codex"
                }),
            )
            .await
            .result
            .expect("discover mcp");
        assert_eq!(discover_ok["ok"], true);

        let skill_ws_denied = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_SKILL,
                serde_json::json!({
                    "action": "discover",
                    "workspaceId": denied_ws
                }),
            )
            .await;
        assert_eq!(
            skill_ws_denied.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        let skill_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_SKILL,
                serde_json::json!({
                    "action": "discover",
                    "workspaceId": allowed_ws,
                    "sourceAgentId": "codex"
                }),
            )
            .await
            .result
            .expect("discover skills");
        assert_eq!(skill_ok["ok"], true);

        let prompt_ok = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&mgr.secret),
                tool_names::MANAGE_PROMPT,
                serde_json::json!({
                    "action": "delete",
                    "promptId": vibex_core::PromptId::new()
                }),
            )
            .await
            .result
            .expect("delete prompt");
        assert_eq!(prompt_ok["ok"], true);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn system_manage_app_update_preferences_and_diagnostics_enforcement() {
        let (dir, db) = temp_db("system_manage");
        let service = OperatorService::new(db, Arc::new(FakeOperatorPort::sample()));

        // Plain Admin lacks system.manage
        let admin = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Plain Admin".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![],
                custom_scopes: None,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec![],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        for (tool, args) in [
            (
                tool_names::MANAGE_APP_UPDATE,
                serde_json::json!({ "action": "snapshot" }),
            ),
            (tool_names::GET_PREFERENCES, serde_json::json!({})),
            (
                tool_names::UPDATE_PREFERENCES,
                serde_json::json!({ "messageReactionsEnabled": false }),
            ),
            (tool_names::EXPORT_DIAGNOSTICS, serde_json::json!({})),
        ] {
            let denied = service
                .call_with_bearer(OperatorCallSurface::Http, Some(&admin.secret), tool, args)
                .await;
            assert_eq!(
                denied.result.unwrap_err().code,
                "operator_scope_denied",
                "plain Admin must be denied {tool}"
            );
        }

        // Principal with system.manage + workspace allowlist
        let sys = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "System Operator".to_string(),
                preset: OperatorPreset::Admin,
                extra_scopes: vec![OperatorScope::SystemManage],
                custom_scopes: None,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec![],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        // Validation: empty update_preferences rejected
        let empty_patch = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&sys.secret),
                tool_names::UPDATE_PREFERENCES,
                serde_json::json!({}),
            )
            .await;
        assert_eq!(
            empty_patch.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        // Validation: testNetworkProxy without networkProxy rejected
        let bad_proxy_test = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&sys.secret),
                tool_names::UPDATE_PREFERENCES,
                serde_json::json!({
                    "messageReactionsEnabled": true,
                    "testNetworkProxy": true
                }),
            )
            .await;
        assert_eq!(
            bad_proxy_test.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        // Validation: recordLimit=0 rejected
        let bad_limit = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&sys.secret),
                tool_names::EXPORT_DIAGNOSTICS,
                serde_json::json!({ "recordLimit": 0 }),
            )
            .await;
        assert_eq!(
            bad_limit.result.unwrap_err().code,
            "operator_invalid_arguments"
        );

        // Workspace allowlist enforced on custom destinationPath
        let blocked_dest = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&sys.secret),
                tool_names::EXPORT_DIAGNOSTICS,
                serde_json::json!({ "destinationPath": "/srv/secret/diag.json" }),
            )
            .await;
        assert_eq!(
            blocked_dest.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        // Happy paths
        let snap = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&sys.secret),
                tool_names::MANAGE_APP_UPDATE,
                serde_json::json!({ "action": "check" }),
            )
            .await
            .result
            .expect("app update check");
        assert_eq!(snap["ok"], true);
        assert_eq!(snap["action"], "check");

        let prefs = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&sys.secret),
                tool_names::GET_PREFERENCES,
                serde_json::json!({ "section": "reactions" }),
            )
            .await
            .result
            .expect("get preferences");
        assert_eq!(prefs["section"], "reactions");

        let updated = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&sys.secret),
                tool_names::UPDATE_PREFERENCES,
                serde_json::json!({
                    "messageReactionsEnabled": false,
                    "networkProxy": { "mode": "direct" },
                    "testNetworkProxy": true
                }),
            )
            .await
            .result
            .expect("update preferences");
        assert_eq!(updated["updated"], true);
        assert_eq!(updated["testedProxy"], true);

        let diag = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&sys.secret),
                tool_names::EXPORT_DIAGNOSTICS,
                serde_json::json!({
                    "recordLimit": 250,
                    "destinationPath": "/srv/allowed/diag.json",
                    "writeToDisk": true
                }),
            )
            .await
            .result
            .expect("export diagnostics");
        assert_eq!(diag["writtenToDisk"], true);
        assert_eq!(diag["redactionVerified"], true);
        assert_eq!(diag["destination"], "/srv/allowed/diag.json");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn send_message_honors_explicit_queue_and_steer_delivery_modes() {
        let (dir, db) = temp_db("send_message_delivery_mode");
        let mut port = FakeOperatorPort::sample();
        let mut idle_session = port.sessions[0].clone();
        idle_session.id = VibexSessionId::new();
        idle_session.state = AgentSessionState::Idle;
        let mut running_session = port.sessions[0].clone();
        running_session.id = VibexSessionId::new();
        running_session.state = AgentSessionState::Running;
        let idle_sid = idle_session.id.clone();
        let running_sid = running_session.id.clone();
        port.sessions.push(idle_session);
        port.sessions.push(running_session);

        let service = OperatorService::new(db, Arc::new(port));
        let token = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "prompter".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![OperatorScope::SessionsPrompt],
                custom_scopes: None,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: Some(60),
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue token");

        // 1. Idle session with default deliveryMode ("queue") dispatches immediately.
        let idle_resp = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&token.secret),
                tool_names::SEND_MESSAGE,
                serde_json::json!({
                    "sessionId": idle_sid,
                    "text": "hello idle"
                }),
            )
            .await
            .result
            .expect("idle send succeeds");
        assert_eq!(idle_resp["disposition"], "dispatched");
        assert_eq!(idle_resp["interruptedPreviousTurn"], false);
        assert!(idle_resp.get("submission").is_some());
        assert!(idle_resp.get("queuedMessageId").is_none());

        // 2. Running session with omitted deliveryMode defaults safely to "queue".
        let q1 = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&token.secret),
                tool_names::SEND_MESSAGE,
                serde_json::json!({
                    "sessionId": running_sid,
                    "text": "follow up 1"
                }),
            )
            .await
            .result
            .expect("running default queue succeeds");
        assert_eq!(q1["disposition"], "queued");
        assert_eq!(q1["interruptedPreviousTurn"], false);
        assert_eq!(q1["queuePosition"], 1);
        assert_eq!(q1["queuedMessageId"], 1);
        assert!(q1.get("submission").is_none());

        // 3. Second queued message reports position 2.
        let q2 = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&token.secret),
                tool_names::SEND_MESSAGE,
                serde_json::json!({
                    "sessionId": running_sid,
                    "text": "follow up 2",
                    "deliveryMode": "queue"
                }),
            )
            .await
            .result
            .expect("running explicit queue succeeds");
        assert_eq!(q2["disposition"], "queued");
        assert_eq!(q2["interruptedPreviousTurn"], false);
        assert_eq!(q2["queuePosition"], 2);
        assert_eq!(q2["queuedMessageId"], 2);

        // 4. Running session with deliveryMode "steer" reports interruptedPreviousTurn = true.
        let steered = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&token.secret),
                tool_names::SEND_MESSAGE,
                serde_json::json!({
                    "sessionId": running_sid,
                    "text": "stop and do this instead",
                    "deliveryMode": "steer"
                }),
            )
            .await
            .result
            .expect("running steer succeeds");
        assert_eq!(steered["disposition"], "steered");
        assert_eq!(steered["interruptedPreviousTurn"], true);
        assert!(steered.get("submission").is_some());
        assert!(steered.get("queuedMessageId").is_none());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn message_queue_list_manage_and_events_enforcement() {
        let (dir, db) = temp_db("message_queue_control");
        let mut port = FakeOperatorPort::sample();
        let mut allowed_running = port.sessions[0].clone();
        allowed_running.id = VibexSessionId::new();
        allowed_running.state = AgentSessionState::Running;
        let allowed_sid = allowed_running.id.clone();

        let mut denied_running = port.sessions[1].clone();
        denied_running.id = VibexSessionId::new();
        denied_running.state = AgentSessionState::Running;
        let denied_sid = denied_running.id.clone();

        // Seed a queued message on the denied session to ensure listing filters it out.
        port.sidebar
            .lock()
            .unwrap()
            .queued_sends
            .push(vibex_core::RemoteQueuedSend {
                message_id: 99,
                session_id: denied_sid.as_str().to_string(),
                text: "secret denied".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                scheduled_at_ms: None,
                desired_runtime: None,
            });
        port.sessions.push(allowed_running);
        port.sessions.push(denied_running);

        let service = OperatorService::new(db, Arc::new(port));
        let reader = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "queue-reader".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![OperatorScope::EventsRead],
                custom_scopes: None,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: Some(60),
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue reader");
        let prompter = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "queue-prompter".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![OperatorScope::SessionsPrompt, OperatorScope::EventsRead],
                custom_scopes: None,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: Some(60),
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue prompter");

        // Scope check: reader cannot manage queue
        let denied_manage = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::MANAGE_MESSAGE_QUEUE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "action": "clear"
                }),
            )
            .await;
        assert_eq!(
            denied_manage.result.unwrap_err().code,
            "operator_scope_denied"
        );

        // Allowlist check: denied session rejected for list and manage
        let denied_list = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::LIST_MESSAGE_QUEUE,
                serde_json::json!({ "sessionId": denied_sid }),
            )
            .await;
        assert_eq!(
            denied_list.result.unwrap_err().code,
            "operator_workspace_denied"
        );

        // Enqueue 3 messages via vibex_send_message on running session
        let mut ids = Vec::new();
        for text in ["first", "second", "third"] {
            let resp = service
                .call_with_bearer(
                    OperatorCallSurface::Http,
                    Some(&prompter.secret),
                    tool_names::SEND_MESSAGE,
                    serde_json::json!({
                        "sessionId": allowed_sid,
                        "text": text
                    }),
                )
                .await
                .result
                .expect("enqueue succeeds");
            assert_eq!(resp["disposition"], "queued");
            ids.push(resp["queuedMessageId"].as_u64().unwrap());
        }

        // List all allowed queues: denied session's message must NOT appear
        let all_q = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::LIST_MESSAGE_QUEUE,
                serde_json::json!({}),
            )
            .await
            .result
            .expect("list all allowed queues");
        assert_eq!(all_q["items"].as_array().unwrap().len(), 3);
        assert_eq!(all_q["items"][0]["position"], 1);
        assert_eq!(all_q["items"][0]["text"], "first");
        assert_eq!(all_q["items"][0]["deliveryKind"], "after_turn");
        assert_eq!(all_q["items"][2]["position"], 3);

        // Edit second message
        let edited = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_MESSAGE_QUEUE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "action": "edit",
                    "messageId": ids[1],
                    "text": "second-edited"
                }),
            )
            .await
            .result
            .expect("edit queued message");
        assert_eq!(edited["queue"]["items"][1]["text"], "second-edited");

        // Reorder: move third before first -> [third, first, second-edited]
        let moved = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_MESSAGE_QUEUE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "action": "move",
                    "messageId": ids[2],
                    "beforeMessageId": ids[0]
                }),
            )
            .await
            .result
            .expect("move queued message");
        assert_eq!(moved["queue"]["items"][0]["text"], "third");
        assert_eq!(moved["queue"]["items"][0]["position"], 1);
        assert_eq!(moved["queue"]["items"][1]["text"], "first");

        // Pause and toggle manual mode
        let paused = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_MESSAGE_QUEUE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "action": "set_paused",
                    "paused": true
                }),
            )
            .await
            .result
            .expect("pause queue");
        assert_eq!(paused["queue"]["paused"], true);

        let manual = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_MESSAGE_QUEUE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "action": "set_manual",
                    "manual": true
                }),
            )
            .await
            .result
            .expect("set manual queue");
        assert_eq!(manual["queue"]["manualMode"], true);

        // Remove one message, then send_now another, then clear remaining
        let removed = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_MESSAGE_QUEUE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "action": "remove",
                    "messageId": ids[1]
                }),
            )
            .await
            .result
            .expect("remove queued message");
        assert_eq!(removed["removedCount"], 1);
        assert_eq!(removed["queue"]["items"].as_array().unwrap().len(), 2);

        let sent_now = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_MESSAGE_QUEUE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "action": "send_now",
                    "messageId": ids[2]
                }),
            )
            .await
            .result
            .expect("send_now queued message");
        assert_eq!(sent_now["queue"]["items"].as_array().unwrap().len(), 1);

        let cleared = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_MESSAGE_QUEUE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "action": "clear"
                }),
            )
            .await
            .result
            .expect("clear queue");
        assert_eq!(cleared["removedCount"], 1);
        assert!(cleared["queue"]["items"].as_array().unwrap().is_empty());

        // Poll operator events and confirm message_queue_changed events captured enqueue + mutations
        let polled = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::POLL_EVENTS,
                serde_json::json!({ "sinceSeq": 0, "limit": 50 }),
            )
            .await
            .result
            .expect("poll events");
        let events = polled["events"].as_array().unwrap();
        let queue_actions: Vec<&str> = events
            .iter()
            .filter(|ev| ev["kind"] == "message_queue_changed")
            .filter_map(|ev| ev["payload"]["action"].as_str())
            .collect();
        assert!(queue_actions.contains(&"enqueued"));
        assert!(queue_actions.contains(&"edit"));
        assert!(queue_actions.contains(&"move"));
        assert!(queue_actions.contains(&"set_paused"));
        assert!(queue_actions.contains(&"set_manual"));
        assert!(queue_actions.contains(&"remove"));
        assert!(queue_actions.contains(&"send_now"));
        assert!(queue_actions.contains(&"clear"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn scheduled_messages_create_list_manage_and_events_enforcement() {
        let (dir, db) = temp_db("scheduled_messages");
        let mut port = FakeOperatorPort::sample();
        let mut allowed_session = port.sessions[0].clone();
        allowed_session.id = VibexSessionId::new();
        let allowed_sid = allowed_session.id.clone();

        let mut denied_session = port.sessions[1].clone();
        denied_session.id = VibexSessionId::new();
        let denied_sid = denied_session.id.clone();

        // Seed one unscheduled queued message on allowed_sid and one scheduled message on denied_sid
        let base_future_ms = vibex_core::unix_timestamp_ms() + 600_000;
        {
            let mut sidebar = port.sidebar.lock().unwrap();
            sidebar.queued_sends.push(vibex_core::RemoteQueuedSend {
                message_id: 10,
                session_id: allowed_sid.as_str().to_string(),
                text: "regular after-turn queued item".into(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                scheduled_at_ms: None,
                desired_runtime: None,
            });
            sidebar.queued_sends.push(vibex_core::RemoteQueuedSend {
                message_id: 11,
                session_id: denied_sid.as_str().to_string(),
                text: "denied session scheduled item".into(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                scheduled_at_ms: Some(base_future_ms),
                desired_runtime: None,
            });
        }
        port.sessions.push(allowed_session);
        port.sessions.push(denied_session);

        let service = OperatorService::new(db, Arc::new(port));
        let reader = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "sched-reader".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![OperatorScope::EventsRead],
                custom_scopes: None,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: Some(60),
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue reader");
        let prompter = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "sched-prompter".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![OperatorScope::SessionsPrompt, OperatorScope::EventsRead],
                custom_scopes: None,
                workspace_allowlist: vec!["/srv/allowed".to_string()],
                agent_allowlist: vec!["codex".to_string()],
                ttl_days: 7,
                approval_policy: None,
                rate_limit_per_minute: Some(60),
                webhook_url: None,
                webhook_secret: None,
            })
            .expect("issue prompter");

        // Scope check: reader cannot create or manage scheduled messages
        let denied_create_scope = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::CREATE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "text": "should fail scope",
                    "scheduledAtMs": base_future_ms
                }),
            )
            .await
            .result
            .expect_err("reader lacks sessions.prompt");
        assert_eq!(denied_create_scope.code, "operator_scope_denied");

        let denied_manage_scope = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::MANAGE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "messageId": 10,
                    "action": "cancel"
                }),
            )
            .await
            .result
            .expect_err("reader lacks sessions.prompt");
        assert_eq!(denied_manage_scope.code, "operator_scope_denied");

        // Allowlist checks: denied session hidden in unfiltered list & rejected on explicit session
        let initial_list = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::LIST_SCHEDULED_MESSAGES,
                serde_json::json!({}),
            )
            .await
            .result
            .expect("reader lists scheduled messages");
        assert!(
            initial_list["items"].as_array().unwrap().is_empty(),
            "denied session scheduled message must not leak into unfiltered list"
        );

        let denied_list_ws = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::LIST_SCHEDULED_MESSAGES,
                serde_json::json!({ "sessionId": denied_sid }),
            )
            .await
            .result
            .expect_err("denied workspace session rejected");
        assert_eq!(denied_list_ws.code, "operator_workspace_denied");

        let denied_agent_create = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::CREATE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "text": "wrong agent",
                    "scheduledAtMs": base_future_ms,
                    "desiredRuntime": {
                        "agentId": "claude",
                        "authSource": { "kind": "agent_account", "authContextId": vibex_core::AgentAuthContextId::new() },
                        "model": { "kind": "agent_default" }
                    }
                }),
            )
            .await
            .result
            .expect_err("disallowed desiredRuntime.agentId rejected");
        assert_eq!(denied_agent_create.code, "operator_agent_denied");

        // Validation: past timestamp and empty text rejected
        let past_err = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::CREATE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "text": "too late",
                    "scheduledAtMs": 1_000
                }),
            )
            .await
            .result
            .expect_err("past scheduledAtMs rejected");
        assert_eq!(past_err.code, "invalid_scheduled_time");

        let empty_err = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::CREATE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "text": "   ",
                    "scheduledAtMs": base_future_ms
                }),
            )
            .await
            .result
            .expect_err("blank text rejected");
        assert_eq!(empty_err.code, "empty_agent_message");

        // Attempting to manage an unscheduled queued message via scheduled-message tool fails cleanly
        let unscheduled_err = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "messageId": 10,
                    "action": "cancel"
                }),
            )
            .await
            .result
            .expect_err("unscheduled queued item rejected by manage_scheduled_message");
        assert_eq!(unscheduled_err.code, "message_not_scheduled");

        // Create scheduled message with explicit desiredRuntime + reasoningEffort override
        let created = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::CREATE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "text": "follow up after build",
                    "scheduledAtMs": base_future_ms,
                    "desiredRuntime": {
                        "agentId": "codex",
                        "authSource": { "kind": "agent_account", "authContextId": vibex_core::AgentAuthContextId::new() },
                        "model": { "kind": "agent_default" },
                        "reasoningEffort": "medium"
                    },
                    "reasoningEffort": "high"
                }),
            )
            .await
            .result
            .expect("create scheduled message");
        let msg_id = created["message"]["messageId"].as_u64().unwrap();
        assert_eq!(created["message"]["queuePosition"], 2);
        assert_eq!(created["message"]["scheduledAtMs"], base_future_ms);
        assert_eq!(
            created["message"]["desiredRuntime"]["reasoningEffort"],
            "high"
        );

        // Visible in BOTH vibex_list_scheduled_messages and vibex_list_message_queue
        let sched_list = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::LIST_SCHEDULED_MESSAGES,
                serde_json::json!({ "sessionId": allowed_sid }),
            )
            .await
            .result
            .expect("list scheduled messages for session");
        assert_eq!(sched_list["items"].as_array().unwrap().len(), 1);
        assert_eq!(sched_list["items"][0]["messageId"], msg_id);

        let queue_list = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::LIST_MESSAGE_QUEUE,
                serde_json::json!({ "sessionId": allowed_sid }),
            )
            .await
            .result
            .expect("list message queue");
        let queue_items = queue_list["items"].as_array().unwrap();
        assert_eq!(queue_items.len(), 2);
        assert_eq!(queue_items[0]["deliveryKind"], "after_turn");
        assert_eq!(queue_items[1]["deliveryKind"], "scheduled");
        assert_eq!(queue_items[1]["scheduledAtMs"], base_future_ms);

        // Reschedule + update text
        let rescheduled_ms = base_future_ms + 300_000;
        let rescheduled = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "messageId": msg_id,
                    "action": "reschedule",
                    "scheduledAtMs": rescheduled_ms,
                    "text": "follow up after deploy"
                }),
            )
            .await
            .result
            .expect("reschedule message");
        assert_eq!(rescheduled["message"]["scheduledAtMs"], rescheduled_ms);
        assert_eq!(rescheduled["message"]["text"], "follow up after deploy");
        assert_eq!(rescheduled["cancelled"], false);

        // Edit text + schedule
        let edited_ms = rescheduled_ms + 60_000;
        let edited = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "messageId": msg_id,
                    "action": "edit",
                    "text": "verify canary metrics",
                    "scheduledAtMs": edited_ms
                }),
            )
            .await
            .result
            .expect("edit scheduled message");
        assert_eq!(edited["message"]["text"], "verify canary metrics");
        assert_eq!(edited["message"]["scheduledAtMs"], edited_ms);

        // Clear schedule -> removed from scheduled list, preserved in message queue as after_turn
        let cleared = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "messageId": msg_id,
                    "action": "clear_schedule"
                }),
            )
            .await
            .result
            .expect("clear schedule");
        assert!(cleared["message"].is_null());
        assert_eq!(cleared["cancelled"], false);

        let after_clear_sched = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::LIST_SCHEDULED_MESSAGES,
                serde_json::json!({ "sessionId": allowed_sid }),
            )
            .await
            .result
            .expect("list scheduled after clear_schedule");
        assert!(after_clear_sched["items"].as_array().unwrap().is_empty());

        let after_clear_queue = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::LIST_MESSAGE_QUEUE,
                serde_json::json!({ "sessionId": allowed_sid }),
            )
            .await
            .result
            .expect("list queue after clear_schedule");
        assert_eq!(after_clear_queue["items"].as_array().unwrap().len(), 2);
        assert_eq!(after_clear_queue["items"][1]["deliveryKind"], "after_turn");

        // Create two more scheduled messages to test send_now & cancel (plus idempotent cancel)
        let sched_a = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::CREATE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "text": "send me now",
                    "scheduledAtMs": base_future_ms + 900_000
                }),
            )
            .await
            .result
            .expect("create sched_a");
        let id_a = sched_a["message"]["messageId"].as_u64().unwrap();

        let sched_b = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::CREATE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "text": "cancel me",
                    "scheduledAtMs": base_future_ms + 1_200_000
                }),
            )
            .await
            .result
            .expect("create sched_b");
        let id_b = sched_b["message"]["messageId"].as_u64().unwrap();

        let sent_now = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "messageId": id_a,
                    "action": "send_now"
                }),
            )
            .await
            .result
            .expect("send_now scheduled message");
        assert_eq!(sent_now["cancelled"], false);

        let cancelled = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "messageId": id_b,
                    "action": "cancel"
                }),
            )
            .await
            .result
            .expect("cancel scheduled message");
        assert_eq!(cancelled["cancelled"], true);

        let cancelled_again = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&prompter.secret),
                tool_names::MANAGE_SCHEDULED_MESSAGE,
                serde_json::json!({
                    "sessionId": allowed_sid,
                    "messageId": id_b,
                    "action": "cancel"
                }),
            )
            .await
            .result
            .expect("idempotent second cancel");
        assert_eq!(cancelled_again["cancelled"], false);

        // Verify message_queue_changed events captured all scheduled lifecycle transitions
        let polled = service
            .call_with_bearer(
                OperatorCallSurface::Http,
                Some(&reader.secret),
                tool_names::POLL_EVENTS,
                serde_json::json!({ "sinceSeq": 0, "limit": 50 }),
            )
            .await
            .result
            .expect("poll events");
        let actions: Vec<&str> = polled["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|ev| ev["kind"] == "message_queue_changed")
            .filter_map(|ev| ev["payload"]["action"].as_str())
            .collect();
        assert!(actions.contains(&"scheduled"));
        assert!(actions.contains(&"scheduled_reschedule"));
        assert!(actions.contains(&"scheduled_edit"));
        assert!(actions.contains(&"scheduled_clear_schedule"));
        assert!(actions.contains(&"scheduled_send_now"));
        assert!(actions.contains(&"scheduled_cancel"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn http_and_mcp_reject_oversized_request_bodies() {
        let (dir, db) = temp_db("body-limit");
        let fake = FakeOperatorPort::sample();
        let service = OperatorService::new(db, Arc::new(fake));
        let enabled_cfg = service
            .update_config(&OperatorConfig {
                enabled: true,
                listen_host: "127.0.0.1".to_string(),
                listen_port: 0,
                ..OperatorConfig::default()
            })
            .unwrap();
        let server = start_operator_http_server(Arc::clone(&service), &enabled_cfg)
            .await
            .unwrap()
            .expect("server starts when enabled");
        let base = server.endpoint_base_url();
        let issued = service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: "Body Cap Tester".to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: Vec::new(),
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: Vec::new(),
                agent_allowlist: Vec::new(),
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: None,
                webhook_secret: None,
            })
            .unwrap();

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let oversized = vec![b'a'; MAX_OPERATOR_BODY_BYTES + 1];

        let http_resp = client
            .post(format!("{base}/operator/v1/tools/vibex_list_sessions"))
            .bearer_auth(&issued.secret)
            .header("Content-Type", "application/json")
            .body(oversized.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(http_resp.status().as_u16(), 413);

        let mcp_resp = client
            .post(format!("{base}/operator/mcp"))
            .bearer_auth(&issued.secret)
            .header("Content-Type", "application/json")
            .body(oversized)
            .send()
            .await
            .unwrap();
        assert_eq!(mcp_resp.status().as_u16(), 413);

        server.shutdown().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn write_operator_endpoint_file_is_atomic_owner_only_and_handles_concurrency() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-operator-endpoint-test-{}",
            uuid::Uuid::new_v4()
        ));
        let path = write_operator_endpoint_file(&dir, "http://127.0.0.1:41001")
            .expect("initial atomic write");
        assert_eq!(path, operator_endpoint_file_path(&dir));
        let record = read_operator_endpoint_file(&dir).expect("read initial record");
        assert_eq!(record.endpoint, "http://127.0.0.1:41001");
        assert_eq!(record.pid, std::process::id());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "endpoint file must be created with 0600");
            // Loosen permissions on the old inode and verify overwrite replaces it with a 0600 inode.
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }

        write_operator_endpoint_file(&dir, "http://127.0.0.1:41002").expect("atomic overwrite");
        let updated = read_operator_endpoint_file(&dir).expect("read overwritten record");
        assert_eq!(updated.endpoint, "http://127.0.0.1:41002");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "overwritten endpoint file must keep 0600");
        }

        let assert_no_tmp = |root: &Path| {
            let leftovers: Vec<String> = std::fs::read_dir(root)
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|name| name.contains(".tmp."))
                .collect();
            assert!(leftovers.is_empty(), "unexpected temp files: {leftovers:?}");
        };
        assert_no_tmp(&dir);

        // Concurrent writers and readers must never observe truncated JSON or leave temp files.
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let mut handles = Vec::new();
        for w in 0..4 {
            let dir = dir.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for iter in 0..40 {
                    let url = format!("http://127.0.0.1:{}", 42000 + w * 100 + iter);
                    write_operator_endpoint_file(&dir, &url).expect("concurrent write");
                }
            }));
        }
        for _ in 0..4 {
            let dir = dir.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for _ in 0..80 {
                    let rec = read_operator_endpoint_file(&dir)
                        .expect("concurrent reader must always see valid complete JSON");
                    assert!(
                        rec.endpoint.starts_with("http://127.0.0.1:"),
                        "unexpected endpoint value: {}",
                        rec.endpoint
                    );
                }
            }));
        }
        for handle in handles {
            handle.join().expect("thread join");
        }
        assert_no_tmp(&dir);

        // When rename fails (e.g., target path is a directory), temp file must be cleaned up.
        let fail_dir = dir.join("rename-fail");
        std::fs::create_dir_all(operator_endpoint_file_path(&fail_dir)).unwrap();
        let err = write_operator_endpoint_file(&fail_dir, "http://127.0.0.1:43000")
            .expect_err("rename over directory must fail");
        assert_eq!(err.code, "operator_endpoint_write_failed");
        assert_no_tmp(&fail_dir);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn operator_endpoint_file_read_and_remove_reject_symlinks_dirs_and_oversized() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-operator-endpoint-hardening-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // Normal regular file is read and removed cleanly.
        let normal_home = dir.join("normal");
        write_operator_endpoint_file(&normal_home, "http://127.0.0.1:44001").unwrap();
        assert_eq!(
            read_operator_endpoint_file(&normal_home).map(|rec| rec.endpoint),
            Some("http://127.0.0.1:44001".to_string())
        );
        remove_operator_endpoint_file(&normal_home);
        assert!(!operator_endpoint_file_path(&normal_home).exists());

        // Oversized (> 64 KiB) endpoint JSON is rejected without slurping.
        let oversize_home = dir.join("oversize");
        std::fs::create_dir_all(&oversize_home).unwrap();
        let mut padded = serde_json::to_vec(&OperatorEndpointRecord {
            endpoint: "http://127.0.0.1:44002".to_string(),
            pid: std::process::id(),
            started_at_ms: unix_timestamp_ms(),
        })
        .unwrap();
        padded.resize(MAX_OPERATOR_ENDPOINT_FILE_BYTES as usize + 1, b' ');
        std::fs::write(operator_endpoint_file_path(&oversize_home), &padded).unwrap();
        assert!(read_operator_endpoint_file(&oversize_home).is_none());

        // Directory at endpoint file path is neither read nor removed.
        let dir_home = dir.join("dir-target");
        let dir_endpoint = operator_endpoint_file_path(&dir_home);
        std::fs::create_dir_all(&dir_endpoint).unwrap();
        assert!(read_operator_endpoint_file(&dir_home).is_none());
        remove_operator_endpoint_file(&dir_home);
        assert!(dir_endpoint.is_dir());

        // Symlink at endpoint file path is neither followed nor unlinked.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let real_home = dir.join("real");
            write_operator_endpoint_file(&real_home, "http://127.0.0.1:44003").unwrap();
            let symlink_home = dir.join("symlink");
            std::fs::create_dir_all(&symlink_home).unwrap();
            let link_path = operator_endpoint_file_path(&symlink_home);
            symlink(operator_endpoint_file_path(&real_home), &link_path).unwrap();

            assert!(
                read_operator_endpoint_file(&symlink_home).is_none(),
                "symlinked operator-endpoint.json must be rejected"
            );
            remove_operator_endpoint_file(&symlink_home);
            assert!(
                std::fs::symlink_metadata(&link_path)
                    .is_ok_and(|meta| meta.file_type().is_symlink()),
                "remove_operator_endpoint_file must not unlink symlinks"
            );
            assert!(operator_endpoint_file_path(&real_home).exists());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
