//! Authoritative `DesktopRuntime` integration for Vibex Operator Access:
//! implements `OperatorPort` over the runtime's session, team, approval,
//! workbench, scheduled-task, and automation subsystems, and manages the
//! dynamic HTTP/MCP listener, runtime event bridge, webhook delivery worker,
//! `operator-endpoint.json` discovery file, and retention pruning lifecycle.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{Mutex as AsyncMutex, broadcast, watch};
use tokio::task::JoinHandle;
use vibex_agent::{AgentManager, MessageSubmissionCoordinator, RuntimeSelectionService};
use vibex_core::{
    AgentAuthContextAuthenticateRequest, AgentAuthContextAuthenticateResult,
    AgentAuthContextCancelAuthenticationRequest, AgentAuthContextLogoutRequest,
    AgentAuthContextRefreshModelsRequest, AgentAuthContextVerifyRequest, AgentGoalControlRequest,
    AgentGoalControlResult, AgentId, AgentListRequest, AgentManagedInstallState,
    AgentModelProviderBinding, AgentModelProviderBindingCreateRequest,
    AgentModelProviderBindingUpdateRequest, AgentModelRouteBinding, AgentModelSourceDefault,
    AgentModelSourceRef, AgentNotificationIntent, AgentNotificationKind, AgentSession,
    AgentSessionRuntimeSelectionState, AgentSessionState, AgentSnapshotEntry, AgentTokenUsage,
    AgentUpdateConfigRequest, AgentUsageStatistics, AgentUsageStatisticsRequest, AutomationGraph,
    AutomationGraphCreateRequest, AutomationGraphId, AutomationGraphListRequest,
    AutomationGraphStatus, AutomationGraphUpdateRequest, AutomationRun, AutomationRunCancelRequest,
    AutomationRunId, AutomationRunListRequest, AutomationRunStartRequest,
    ClearAgentModelSourceDefaultRequest, ContinueAgentTurnRequest, CreateAgentSessionRequest,
    CustomAgentCreateRequest, CustomAgentDeleteRequest, DelegationTaskEventKind,
    DelegationTaskView, ElicitationRequest, FetchTimelineItemRequest, FetchTimelineRequest,
    FileMutationRequest, FileReadRequest, FileReadResponse, FileSearchRequest, FileSearchResult,
    FileTreeEntry, FileTreeRequest, FileWriteRequest, ForkAgentSessionRequest, GitBlameRequest,
    GitBlameResponse, GitBranchCheckoutRequest, GitBranchCreateRequest, GitBranchListResponse,
    GitCommitDetail, GitCommitDetailRequest, GitCommitRequest, GitCommitResult, GitDiffRequest,
    GitDiffResponse, GitHistoryRequest, GitHistoryResponse, GitMergeRequest, GitMergeResult,
    GitRebaseRequest, GitRebaseResult, GitRemoteActionRequest, GitRemoteActionResult,
    GitStageRequest, GitStashRequest, GitStashResult, GitStatusSummary, GoalChangeKind, GoalPhase,
    HumanAgentMessageRequest, HumanDelegationRequest, HumanDelegationResult,
    ImportCloneSessionEntry, MAX_CLONE_SESSIONS_PER_BUNDLE, MessageProvenance, MessageSubmissionId,
    MessageSubmissionLiveEvent, MessageSubmissionState, MessageSubmissionStatus,
    ModelProviderFetchModelsRequest, ModelProviderFetchModelsResponse, ModelProviderProfile,
    ModelProviderProfileCreateRequest, ModelProviderProfileId, ModelProviderProfileUpdateRequest,
    ModelProviderTestRequest, ModelProviderTestResult, ModelRoute, ModelRouteId,
    ModelRouteUpdateRequest, OperatorAgentAuthActionKind, OperatorAgentAuthActionToolRequest,
    OperatorAgentAuthLoginToolRequest, OperatorAgentAuthStatusResponse,
    OperatorAgentAuthStatusToolRequest, OperatorAgentInstallAction, OperatorAgentsSnapshot,
    OperatorAuditListRequest, OperatorAuditRecord, OperatorCloneSessionsToolRequest,
    OperatorConfig, OperatorCreateSessionResponse, OperatorEventKind, OperatorIssueTokenRequest,
    OperatorIssuedToken, OperatorManageRemoteInstanceToolRequest,
    OperatorManageSshConnectionToolRequest, OperatorManageWslConnectionToolRequest,
    OperatorPendingApprovalsResponse, OperatorPrincipal, OperatorPrincipalId,
    OperatorProvidersSnapshot, OperatorRemoteInstanceAction, OperatorRotateTokenRequest,
    OperatorRuntimeOptionsResponse, OperatorSendMessageResponse, OperatorSendMessageToolRequest,
    OperatorSessionCloneArtifactAction, OperatorSessionCloneScope, OperatorSshConnectionAction,
    OperatorStatusSnapshot, OperatorTokenSecret, OperatorTransferSessionCloneArtifactToolRequest,
    OperatorUpdatePrincipalRequest, OperatorWslConnectionAction, PermissionRequest,
    PermissionRequestStatus, ProviderCredentialSecretMutationRequest, ProviderProfile,
    ProviderProfileCreateRequest, ProviderProfileDefaultScope, ProviderProfileDeleteRequest,
    ProviderProfileId, ProviderProfileUpdateRequest, RemoteSidebarItemKind,
    RemoteSidebarOrganizationMutation, RemoteSidebarOrganizationSnapshot,
    RenameAgentSessionRequest, RequestId, ResolveElicitationRequest, ResolvePermissionRequest,
    ScheduledTask, ScheduledTaskCreateRequest, ScheduledTaskId, ScheduledTaskListRequest,
    ScheduledTaskRun, ScheduledTaskRunListRequest, ScheduledTaskStatus, ScheduledTaskUpdateRequest,
    SendAgentMessageRequest, SessionCloneBundle, SessionCloneDownloadArtifactChunkRequest,
    SessionCloneExportRequest, SessionCloneImportRequest, SessionCloneImportResult,
    SessionCloneUploadArtifactChunkRequest, SessionRuntimeSelectionStatus, SessionTreePage,
    SessionTreeRequest, SetAgentModelSourceDefaultRequest, SetDesiredAgentSessionRuntimeRequest,
    TeamAcknowledgeRequest, TeamSnapshot, TeamSnapshotRequest, TeamTaskControlRequest,
    TimelineItem, TimelineLiveEvent, TimelinePage, TimelinePayload, UserMessageDelivery,
    VibexError, VibexResult, VibexSessionId, VibexUseMention, WorkspaceId, WorkspaceMode,
    WorkspaceRecord, unix_timestamp_ms,
};
use vibex_db::{
    AutomationGraphRepository, ElicitationRepository, OperatorDb, PermissionRepository,
    ScheduledTaskRepository, SessionRepository, VibexUseEventRepository, apply_migrations,
    database_is_current, open_database,
};
use vibex_operator::{
    OperatorCallContext, OperatorHttpServerHandle, OperatorPort, OperatorService,
    remove_operator_endpoint_file, spawn_operator_webhook_worker, start_operator_http_server,
    write_operator_endpoint_file,
};
use vibex_remote::RemoteSidebarOrganizationSource;

use crate::catalog::RuntimeOptionCatalogService;
use crate::sidebar_organization::SidebarOrganizationBridge;
use crate::usage::AgentUsageService;
use crate::vibex_use::VibexUseService;
use crate::{
    AutomationHandle, DesktopRuntime, FileHandle, GitHandle, RuntimeLifecycleService,
    ScheduledHandle, WorkspaceHandle, merge_token_usage_snapshots,
};

pub const MAX_OPERATOR_WAIT_MS: u64 = 25_000;
const RETENTION_PRUNE_INTERVAL: Duration = Duration::from_secs(3_600);
const BRIDGE_TASK_POLL_INTERVAL: Duration = Duration::from_millis(750);

/// Parses optional `VIBEX_OPERATOR_*` environment overrides onto `config`.
/// Returns `Ok(true)` when at least one environment variable modified `config`.
pub fn apply_operator_env_overrides(config: &mut OperatorConfig) -> VibexResult<bool> {
    let mut changed = false;

    if let Ok(raw) = std::env::var("VIBEX_OPERATOR_ENABLED") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            config.enabled = parse_env_bool("VIBEX_OPERATOR_ENABLED", trimmed)?;
            changed = true;
        }
    }
    if let Ok(raw) = std::env::var("VIBEX_OPERATOR_HOST") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            config.listen_host = trimmed.to_string();
            changed = true;
        }
    }
    if let Ok(raw) = std::env::var("VIBEX_OPERATOR_PORT") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            config.listen_port = trimmed.parse::<u16>().map_err(|_| {
                VibexError::validation(
                    "operator_env_port_invalid",
                    format!("VIBEX_OPERATOR_PORT `{trimmed}` is not a valid TCP port"),
                )
            })?;
            changed = true;
        }
    }
    if let Ok(raw) = std::env::var("VIBEX_OPERATOR_PUBLIC_MODE") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            config.public_mode = parse_env_bool("VIBEX_OPERATOR_PUBLIC_MODE", trimmed)?;
            changed = true;
        }
    }
    if let Ok(raw) = std::env::var("VIBEX_OPERATOR_ALLOWED_HOSTS") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            config.allowed_hosts = split_csv_list(trimmed);
            changed = true;
        }
    }
    if let Ok(raw) = std::env::var("VIBEX_OPERATOR_ALLOWED_ORIGINS") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            config.allowed_origins = split_csv_list(trimmed);
            changed = true;
        }
    }

    if changed {
        config.validate()?;
    }
    Ok(changed)
}

fn parse_env_bool(var_name: &str, value: &str) -> VibexResult<bool> {
    match value.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(VibexError::validation(
            "operator_env_bool_invalid",
            format!("{var_name} must be a boolean (`true`/`false`/`1`/`0`), got `{value}`"),
        )),
    }
}

fn split_csv_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

fn open_migrated_db(db_path: &Path) -> VibexResult<rusqlite::Connection> {
    let mut conn = open_database(db_path)?;
    if !database_is_current(&conn)? {
        apply_migrations(&mut conn)?;
    }
    Ok(conn)
}

fn check_runtime_selection_ready_for_send(
    state: &AgentSessionRuntimeSelectionState,
) -> VibexResult<()> {
    if state.status == SessionRuntimeSelectionStatus::FailedUsingPrevious
        && state.pending_switch_id.is_none()
    {
        let (code, message, hint) = match state.actionable_error.as_ref() {
            Some(err) => {
                let message = match err
                    .detail
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(detail) => format!("{} ({detail})", err.message),
                    None => err.message.clone(),
                };
                let hint = err.recovery_hint.clone().unwrap_or_else(|| {
                    "Call vibex_set_runtime with an available runtime or reset to the default model before sending another message."
                        .to_string()
                });
                (err.code.clone(), message, hint)
            }
            None => (
                "runtime_selection_failed_using_previous".to_string(),
                "The session's desired runtime failed to materialize and is currently in failed_using_previous state."
                    .to_string(),
                "Call vibex_set_runtime with an available runtime or reset to the default model before sending another message."
                    .to_string(),
            ),
        };
        return Err(VibexError::conflict(code, message).with_recovery_hint(hint));
    }
    Ok(())
}

fn finalize_submission_outcome(
    submission: MessageSubmissionState,
    session: AgentSession,
) -> VibexResult<(MessageSubmissionState, AgentSession)> {
    match submission.status {
        MessageSubmissionStatus::Failed => {
            let code = submission
                .error_code
                .clone()
                .unwrap_or_else(|| "message_submission_failed".to_string());
            let message = submission.error_detail_redacted.clone().unwrap_or_else(|| {
                "Message submission failed before execution; no timeline message was created."
                    .to_string()
            });
            Err(VibexError::provider(code, message)
                .with_diagnostic("submissionId", submission.submission_id.as_str())
                .with_diagnostic("sessionId", session.id.as_str()))
        }
        MessageSubmissionStatus::Cancelled => {
            let code = submission
                .error_code
                .clone()
                .unwrap_or_else(|| "message_submission_cancelled".to_string());
            let message = submission.error_detail_redacted.clone().unwrap_or_else(|| {
                "Message submission was cancelled before execution.".to_string()
            });
            Err(VibexError::conflict(code, message)
                .with_diagnostic("submissionId", submission.submission_id.as_str())
                .with_diagnostic("sessionId", session.id.as_str()))
        }
        _ => Ok((submission, session)),
    }
}

fn session_is_active_for_approvals(
    conn: &rusqlite::Connection,
    cache: &mut HashMap<VibexSessionId, bool>,
    session_id: &VibexSessionId,
) -> VibexResult<bool> {
    if let Some(&active) = cache.get(session_id) {
        return Ok(active);
    }
    let active = SessionRepository::get(conn, session_id)?.is_some_and(|session| {
        session.archived_at_ms.is_none()
            && session.deleted_at_ms.is_none()
            && !matches!(
                session.state,
                AgentSessionState::Archived | AgentSessionState::Closed
            )
    });
    cache.insert(session_id.clone(), active);
    Ok(active)
}

pub struct RuntimeOperatorPort {
    db_path: PathBuf,
    manager: Arc<AgentManager>,
    runtime_selection: Arc<RuntimeSelectionService>,
    runtime_lifecycle: Arc<RuntimeLifecycleService>,
    message_submission: Arc<MessageSubmissionCoordinator>,
    runtime_catalog: Arc<RuntimeOptionCatalogService>,
    vibex_use: Arc<VibexUseService>,
    usage: AgentUsageService,
    workspace: WorkspaceHandle,
    files: FileHandle,
    git: GitHandle,
    scheduled: ScheduledHandle,
    automation: AutomationHandle,
    sidebar_organization: Arc<SidebarOrganizationBridge>,
    runtime: Arc<OnceLock<Weak<DesktopRuntime>>>,
}

impl RuntimeOperatorPort {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db_path: PathBuf,
        manager: Arc<AgentManager>,
        runtime_selection: Arc<RuntimeSelectionService>,
        runtime_lifecycle: Arc<RuntimeLifecycleService>,
        message_submission: Arc<MessageSubmissionCoordinator>,
        runtime_catalog: Arc<RuntimeOptionCatalogService>,
        vibex_use: Arc<VibexUseService>,
        usage: AgentUsageService,
        workspace: WorkspaceHandle,
        files: FileHandle,
        git: GitHandle,
        scheduled: ScheduledHandle,
        automation: AutomationHandle,
        sidebar_organization: Arc<SidebarOrganizationBridge>,
    ) -> Self {
        Self {
            db_path,
            manager,
            runtime_selection,
            runtime_lifecycle,
            message_submission,
            runtime_catalog,
            vibex_use,
            usage,
            workspace,
            files,
            git,
            scheduled,
            automation,
            sidebar_organization,
            runtime: Arc::new(OnceLock::new()),
        }
    }

    fn runtime_slot(&self) -> Arc<OnceLock<Weak<DesktopRuntime>>> {
        Arc::clone(&self.runtime)
    }

    fn runtime(&self) -> VibexResult<Arc<DesktopRuntime>> {
        self.runtime.get().and_then(Weak::upgrade).ok_or_else(|| {
            VibexError::process(
                "operator_runtime_not_attached",
                "DesktopRuntime is not attached to OperatorPort",
            )
        })
    }

    fn operator_identity(ctx: &OperatorCallContext) -> String {
        format!("operator:{}", ctx.principal.principal_id)
    }

    fn operator_provenance(ctx: &OperatorCallContext) -> MessageProvenance {
        MessageProvenance::OperatorInput {
            principal_id: ctx.principal.principal_id.clone(),
            label: ctx.principal.display_name.clone(),
        }
    }

    fn session_has_pending_interaction(&self, session_id: &VibexSessionId) -> bool {
        if let Ok(conn) = open_migrated_db(&self.db_path) {
            let has_perm = PermissionRepository::pending_for_session(&conn, session_id)
                .map(|items| !items.is_empty())
                .unwrap_or(false);
            if has_perm {
                return true;
            }
            let has_elicit = ElicitationRepository::pending_for_session(&conn, session_id)
                .map(|items| !items.is_empty())
                .unwrap_or(false);
            if has_elicit {
                return true;
            }
        }
        self.runtime_lifecycle
            .get_session_attachment_snapshot(session_id)
            .ok()
            .and_then(|snap| snap.attachment)
            .is_some_and(|att| !att.pending_permissions.is_empty())
    }

    async fn enqueue_and_optionally_wait(
        &self,
        ctx: &OperatorCallContext,
        mut send_req: SendAgentMessageRequest,
        mentions: Vec<VibexUseMention>,
        wait_ms: Option<u64>,
    ) -> VibexResult<(MessageSubmissionState, AgentSession)> {
        let session_id = send_req.session_id.clone();
        send_req.provenance = Self::operator_provenance(ctx);
        if send_req.message_idempotency_key.trim().is_empty() {
            send_req.message_idempotency_key = ctx.effective_idempotency_key();
        }
        if send_req.reasoning_effort != send_req.desired_runtime.reasoning_effort {
            send_req.desired_runtime.reasoning_effort = send_req.reasoning_effort.clone();
        }

        let mut session_updates = self.manager.subscribe_session_updates();
        let mut notifications = self.manager.subscribe_notifications();

        let effective_mentions = if !mentions.is_empty() {
            mentions
        } else {
            std::mem::take(&mut send_req.mentions)
        };

        let submission_id: MessageSubmissionId = if !effective_mentions.is_empty() {
            self.vibex_use.human_enqueue_message_with_mentions(
                HumanAgentMessageRequest {
                    message: send_req,
                    mentions: effective_mentions,
                    side_chat_parent_session_id: None,
                    plugin_authoring_id: None,
                },
                Self::operator_identity(ctx),
            )?
        } else {
            self.message_submission.submit_in_background(send_req)?
        };

        let clamped_wait_ms = wait_ms.unwrap_or(0).min(MAX_OPERATOR_WAIT_MS);
        if clamped_wait_ms > 0 {
            let deadline = tokio::time::Instant::now() + Duration::from_millis(clamped_wait_ms);
            loop {
                let sub = self
                    .message_submission
                    .get_submission_by_id(&submission_id)?;
                let session = self.manager.get_session(&session_id).await?;
                if sub.status.is_terminal()
                    || matches!(
                        session.state,
                        AgentSessionState::NeedsInput
                            | AgentSessionState::Error
                            | AgentSessionState::Closed
                            | AgentSessionState::Archived
                    )
                    || self.session_has_pending_interaction(&session_id)
                {
                    return finalize_submission_outcome(sub, session);
                }

                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return finalize_submission_outcome(sub, session);
                }
                let remaining = (deadline - now).min(Duration::from_millis(150));
                tokio::select! {
                    _ = tokio::time::sleep(remaining) => {}
                    update = session_updates.recv() => {
                        if let Ok(updated) = update
                            && updated.id == session_id
                            && matches!(
                                updated.state,
                                AgentSessionState::Idle
                                    | AgentSessionState::NeedsInput
                                    | AgentSessionState::Error
                                    | AgentSessionState::Closed
                                    | AgentSessionState::Archived
                            )
                        {
                            let latest_sub = self.message_submission.get_submission_by_id(&submission_id)?;
                            if latest_sub.status.is_terminal()
                                || updated.state != AgentSessionState::Idle
                                || self.session_has_pending_interaction(&session_id)
                            {
                                return finalize_submission_outcome(latest_sub, updated);
                            }
                        }
                    }
                    notif = notifications.recv() => {
                        if let Ok(intent) = notif
                            && intent.session_id == session_id
                        {
                            let latest_sub = self.message_submission.get_submission_by_id(&submission_id)?;
                            let latest_session = self.manager.get_session(&session_id).await?;
                            return finalize_submission_outcome(latest_sub, latest_session);
                        }
                    }
                }
            }
        }

        let sub = self
            .message_submission
            .get_submission_by_id(&submission_id)?;
        let session = self.manager.get_session(&session_id).await?;
        finalize_submission_outcome(sub, session)
    }
}

#[async_trait]
impl OperatorPort for RuntimeOperatorPort {
    async fn get_session(&self, session_id: VibexSessionId) -> VibexResult<AgentSession> {
        self.manager.get_session(&session_id).await
    }

    async fn get_workspace(&self, workspace_id: WorkspaceId) -> VibexResult<WorkspaceRecord> {
        Ok(self.workspace.get(&workspace_id)?.1)
    }

    async fn get_permission_request(
        &self,
        request_id: RequestId,
    ) -> VibexResult<Option<PermissionRequest>> {
        let conn = open_migrated_db(&self.db_path)?;
        PermissionRepository::get_request(&conn, &request_id)
    }

    async fn get_elicitation_request(
        &self,
        request_id: RequestId,
    ) -> VibexResult<Option<ElicitationRequest>> {
        let conn = open_migrated_db(&self.db_path)?;
        ElicitationRepository::get_request(&conn, &request_id)
    }

    async fn get_automation_graph(
        &self,
        graph_id: AutomationGraphId,
    ) -> VibexResult<AutomationGraph> {
        let conn = open_migrated_db(&self.db_path)?;
        AutomationGraphRepository::get(&conn, &graph_id)?.ok_or_else(|| {
            VibexError::validation(
                "automation_graph_not_found",
                "automation graph was not found",
            )
        })
    }

    async fn get_automation_run(&self, run_id: AutomationRunId) -> VibexResult<AutomationRun> {
        let conn = open_migrated_db(&self.db_path)?;
        AutomationGraphRepository::get_run(&conn, &run_id)?.ok_or_else(|| {
            VibexError::validation("automation_run_not_found", "automation run was not found")
        })
    }

    async fn get_scheduled_task(&self, task_id: ScheduledTaskId) -> VibexResult<ScheduledTask> {
        let conn = open_migrated_db(&self.db_path)?;
        ScheduledTaskRepository::get(&conn, &task_id)?.ok_or_else(|| {
            VibexError::validation("scheduled_task_not_found", "scheduled task was not found")
        })
    }

    async fn list_sessions(
        &self,
        include_archived: bool,
        _timeline_limit: Option<u32>,
    ) -> VibexResult<Vec<AgentSession>> {
        self.manager.list_sessions(include_archived).await
    }

    async fn fetch_timeline(&self, request: FetchTimelineRequest) -> VibexResult<TimelinePage> {
        self.manager.fetch_timeline(request).await
    }

    async fn fetch_timeline_item(
        &self,
        request: FetchTimelineItemRequest,
    ) -> VibexResult<TimelineItem> {
        self.manager.fetch_timeline_item(request).await
    }

    async fn create_session(
        &self,
        ctx: &OperatorCallContext,
        mut request: CreateAgentSessionRequest,
        initial_prompt: Option<String>,
        mentions: Vec<VibexUseMention>,
        wait_ms: Option<u64>,
    ) -> VibexResult<OperatorCreateSessionResponse> {
        let has_prompt = initial_prompt
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());
        if has_prompt {
            request.defer_runtime_materialization = true;
        }
        let desired_runtime = request.runtime.clone();
        let session = self.manager.create_session(request).await?;
        if let Some(prompt_text) = initial_prompt.filter(|text| !text.trim().is_empty()) {
            let send_req = SendAgentMessageRequest {
                session_id: session.id.clone(),
                message_idempotency_key: format!("{}:initial", ctx.effective_idempotency_key()),
                desired_runtime: desired_runtime.clone(),
                text: prompt_text,
                attachments: Vec::new(),
                mentions: Vec::new(),
                reasoning_effort: desired_runtime.reasoning_effort.clone(),
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: Self::operator_provenance(ctx),
            };
            let (submission, latest_session) = self
                .enqueue_and_optionally_wait(ctx, send_req, mentions, wait_ms)
                .await?;
            return Ok(OperatorCreateSessionResponse {
                session: latest_session,
                submission: Some(submission),
            });
        }

        Ok(OperatorCreateSessionResponse {
            session,
            submission: None,
        })
    }

    async fn send_message(
        &self,
        ctx: &OperatorCallContext,
        request: OperatorSendMessageToolRequest,
    ) -> VibexResult<OperatorSendMessageResponse> {
        let wait_ms = request.wait_ms;
        let delivery_mode = request.delivery_mode;
        let mentions = request.mentions;
        let mut send_req = if let Some(mut inner) = request.send {
            let selection_state = self
                .runtime_selection
                .get_selection_state(&inner.session_id)?;
            check_runtime_selection_ready_for_send(&selection_state)?;
            if inner.message_idempotency_key.trim().is_empty() {
                inner.message_idempotency_key = ctx.effective_idempotency_key();
            }
            inner
        } else {
            let session_id = request.session_id.ok_or_else(|| {
                VibexError::validation(
                    "operator_invalid_arguments",
                    "sessionId (or send.sessionId) is required",
                )
            })?;
            let text = request.text.unwrap_or_default();
            if text.trim().is_empty() && request.attachments.is_empty() {
                return Err(VibexError::validation(
                    "empty_agent_message",
                    "text or attachments must not be empty",
                ));
            }
            let selection_state = self.runtime_selection.get_selection_state(&session_id)?;
            check_runtime_selection_ready_for_send(&selection_state)?;
            let mut desired_runtime = request.desired_runtime.unwrap_or(selection_state.desired);
            if let Some(ref effort) = request.reasoning_effort {
                desired_runtime.reasoning_effort = Some(effort.clone());
            }
            let reasoning_effort = desired_runtime.reasoning_effort.clone();
            SendAgentMessageRequest {
                session_id,
                message_idempotency_key: ctx.effective_idempotency_key(),
                desired_runtime,
                text,
                attachments: request.attachments,
                mentions: Vec::new(),
                reasoning_effort,
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: Self::operator_provenance(ctx),
            }
        };

        let session_id = send_req.session_id.clone();
        let current_session = self.manager.get_session(&session_id).await?;
        let is_running = current_session.state == AgentSessionState::Running
            || self.manager.session_turn_in_flight(&session_id);

        if is_running {
            match delivery_mode {
                vibex_core::OperatorMessageDeliveryMode::Queue => {
                    let effective_mentions = if !mentions.is_empty() {
                        mentions
                    } else {
                        std::mem::take(&mut send_req.mentions)
                    };
                    let snapshot = self
                        .sidebar_organization
                        .mutate_sidebar_organization(
                            RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
                                session_id: session_id.as_str().to_string(),
                                text: send_req.text.clone(),
                                attachments: send_req.attachments.clone(),
                                mentions: effective_mentions,
                                desired_runtime: Some(send_req.desired_runtime.clone()),
                            },
                            None,
                        )
                        .await?;
                    let session_queue: Vec<&vibex_core::RemoteQueuedSend> = snapshot
                        .queued_sends
                        .iter()
                        .filter(|entry| entry.session_id == session_id.as_str())
                        .collect();
                    let queued_message_id = session_queue.last().map(|entry| entry.message_id);
                    let queue_position = if session_queue.is_empty() {
                        None
                    } else {
                        Some(session_queue.len())
                    };
                    let session = self
                        .manager
                        .get_session(&session_id)
                        .await
                        .unwrap_or(current_session);
                    return Ok(OperatorSendMessageResponse {
                        disposition: vibex_core::OperatorMessageDeliveryDisposition::Queued,
                        interrupted_previous_turn: false,
                        queued_message_id,
                        queue_position,
                        submission: None,
                        session,
                    });
                }
                vibex_core::OperatorMessageDeliveryMode::Steer => {
                    self.manager.interrupt(&session_id).await?;
                    send_req.delivery = UserMessageDelivery::Steer;
                    let (submission, session) = self
                        .enqueue_and_optionally_wait(ctx, send_req, mentions, wait_ms)
                        .await?;
                    return Ok(OperatorSendMessageResponse {
                        disposition: vibex_core::OperatorMessageDeliveryDisposition::Steered,
                        interrupted_previous_turn: true,
                        queued_message_id: None,
                        queue_position: None,
                        submission: Some(submission),
                        session,
                    });
                }
            }
        }

        let (submission, session) = self
            .enqueue_and_optionally_wait(ctx, send_req, mentions, wait_ms)
            .await?;
        Ok(OperatorSendMessageResponse {
            disposition: vibex_core::OperatorMessageDeliveryDisposition::Dispatched,
            interrupted_previous_turn: false,
            queued_message_id: None,
            queue_position: None,
            submission: Some(submission),
            session,
        })
    }

    async fn continue_turn(
        &self,
        _ctx: &OperatorCallContext,
        request: ContinueAgentTurnRequest,
    ) -> VibexResult<Vec<TimelineItem>> {
        self.manager.continue_turn(request).await
    }

    async fn interrupt_session(
        &self,
        _ctx: &OperatorCallContext,
        session_id: VibexSessionId,
    ) -> VibexResult<AgentSession> {
        self.manager.interrupt(&session_id).await?;
        self.manager.get_session(&session_id).await
    }

    async fn fork_session(
        &self,
        _ctx: &OperatorCallContext,
        request: ForkAgentSessionRequest,
    ) -> VibexResult<AgentSession> {
        self.manager.fork_session(request).await
    }

    async fn rename_session(
        &self,
        _ctx: &OperatorCallContext,
        request: RenameAgentSessionRequest,
    ) -> VibexResult<AgentSession> {
        self.manager.rename_session(request).await
    }

    async fn set_session_archived(
        &self,
        _ctx: &OperatorCallContext,
        session_id: VibexSessionId,
        archived: bool,
    ) -> VibexResult<AgentSession> {
        if archived {
            self.manager.archive_session(&session_id).await?;
            self.manager.get_session(&session_id).await
        } else {
            self.manager.unarchive_session(&session_id).await
        }
    }

    async fn delete_session(
        &self,
        _ctx: &OperatorCallContext,
        session_id: VibexSessionId,
    ) -> VibexResult<()> {
        self.manager.delete_session(&session_id).await
    }

    async fn sidebar_organization(&self) -> VibexResult<RemoteSidebarOrganizationSnapshot> {
        self.sidebar_organization.sidebar_organization().await
    }

    async fn mutate_sidebar_organization(
        &self,
        _ctx: &OperatorCallContext,
        mutation: RemoteSidebarOrganizationMutation,
        expected_revision: Option<u64>,
    ) -> VibexResult<RemoteSidebarOrganizationSnapshot> {
        self.sidebar_organization
            .mutate_sidebar_organization(mutation, expected_revision)
            .await
    }

    async fn list_runtime_options(
        &self,
        session_id: Option<VibexSessionId>,
    ) -> VibexResult<OperatorRuntimeOptionsResponse> {
        let catalog = self.runtime_catalog.list().await?;
        let session_selection = match session_id {
            Some(sid) => Some(self.runtime_selection.get_selection_state(&sid)?),
            None => None,
        };
        Ok(OperatorRuntimeOptionsResponse {
            catalog,
            session_selection,
        })
    }

    async fn set_desired_runtime(
        &self,
        _ctx: &OperatorCallContext,
        request: SetDesiredAgentSessionRuntimeRequest,
    ) -> VibexResult<AgentSessionRuntimeSelectionState> {
        self.runtime_selection.set_desired_runtime(request).await
    }

    async fn usage_statistics(
        &self,
        request: AgentUsageStatisticsRequest,
    ) -> VibexResult<AgentUsageStatistics> {
        let usage = self.usage.clone();
        tokio::task::spawn_blocking(move || usage.query_statistics(request))
            .await
            .map_err(|_| {
                VibexError::process(
                    "agent_usage_query_task_failed",
                    "Agent usage query task did not complete",
                )
            })?
    }

    async fn session_token_usage(
        &self,
        session_id: VibexSessionId,
    ) -> VibexResult<Option<AgentTokenUsage>> {
        let attachment = self
            .runtime_lifecycle
            .get_session_attachment_snapshot(&session_id)?
            .attachment;
        let binding_id = attachment.as_ref().map(|att| &att.binding_id);
        let persisted = self.usage.latest_token_usage(&session_id, binding_id)?;
        Ok(merge_token_usage_snapshots(
            persisted,
            attachment.and_then(|att| att.usage),
        ))
    }

    async fn delegate_session(
        &self,
        ctx: &OperatorCallContext,
        request: HumanDelegationRequest,
    ) -> VibexResult<HumanDelegationResult> {
        self.vibex_use
            .human_delegate_session(
                request,
                ctx.effective_idempotency_key(),
                Self::operator_identity(ctx),
            )
            .await
    }

    async fn team_snapshot(
        &self,
        _ctx: &OperatorCallContext,
        request: TeamSnapshotRequest,
    ) -> VibexResult<TeamSnapshot> {
        self.vibex_use.human_team_snapshot(request).await
    }

    async fn session_tree(
        &self,
        _ctx: &OperatorCallContext,
        request: SessionTreeRequest,
    ) -> VibexResult<SessionTreePage> {
        self.vibex_use.human_session_tree(request).await
    }

    async fn control_team_task(
        &self,
        ctx: &OperatorCallContext,
        request: TeamTaskControlRequest,
    ) -> VibexResult<DelegationTaskView> {
        self.vibex_use
            .human_control_team_task(
                request,
                ctx.effective_idempotency_key(),
                Self::operator_identity(ctx),
            )
            .await
    }

    async fn control_goal(
        &self,
        _ctx: &OperatorCallContext,
        request: AgentGoalControlRequest,
    ) -> VibexResult<AgentGoalControlResult> {
        self.manager.control_goal(request).await
    }

    async fn acknowledge_team_events(
        &self,
        ctx: &OperatorCallContext,
        request: TeamAcknowledgeRequest,
    ) -> VibexResult<usize> {
        self.vibex_use
            .human_acknowledge_team_events(request, Self::operator_identity(ctx))
            .await
    }

    async fn list_pending_approvals(
        &self,
        session_id: Option<VibexSessionId>,
    ) -> VibexResult<OperatorPendingApprovalsResponse> {
        let live_session_ids: Vec<VibexSessionId> = match session_id.as_ref() {
            Some(sid) => vec![sid.clone()],
            None => self
                .manager
                .list_sessions(false)
                .await?
                .into_iter()
                .filter(|session| {
                    session.archived_at_ms.is_none()
                        && session.deleted_at_ms.is_none()
                        && !matches!(
                            session.state,
                            AgentSessionState::Archived | AgentSessionState::Closed
                        )
                })
                .map(|session| session.id)
                .collect(),
        };

        let conn = open_migrated_db(&self.db_path)?;
        let (mut permissions, mut elicitations) = match session_id.as_ref() {
            Some(sid) => (
                PermissionRepository::pending_for_session(&conn, sid)?,
                ElicitationRepository::pending_for_session(&conn, sid)?,
            ),
            None => {
                let mut active_cache: HashMap<VibexSessionId, bool> = HashMap::new();
                let mut perms = Vec::new();
                for perm in PermissionRepository::list_all_pending(&conn)? {
                    if session_is_active_for_approvals(&conn, &mut active_cache, &perm.session_id)?
                    {
                        perms.push(perm);
                    }
                }
                let mut elicits = Vec::new();
                for elicit in ElicitationRepository::list_all_pending(&conn)? {
                    if session_is_active_for_approvals(
                        &conn,
                        &mut active_cache,
                        &elicit.session_id,
                    )? {
                        elicits.push(elicit);
                    }
                }
                (perms, elicits)
            }
        };

        let mut seen_permission_ids: HashSet<RequestId> =
            permissions.iter().map(|perm| perm.id.clone()).collect();
        for sid in live_session_ids {
            let Ok(snapshot) = self.runtime_lifecycle.get_session_attachment_snapshot(&sid) else {
                continue;
            };
            let Some(attachment) = snapshot.attachment else {
                continue;
            };
            for perm in attachment.pending_permissions {
                if seen_permission_ids.contains(&perm.id) {
                    continue;
                }
                if let Some(existing) = PermissionRepository::get_request(&conn, &perm.id)?
                    && existing.status != PermissionRequestStatus::Pending
                {
                    continue;
                }
                seen_permission_ids.insert(perm.id.clone());
                permissions.push(perm);
            }
        }

        permissions.sort_by_key(|perm| perm.requested_at_ms);
        elicitations.sort_by_key(|elicit| elicit.requested_at_ms);

        Ok(OperatorPendingApprovalsResponse {
            permissions,
            elicitations,
        })
    }

    async fn resolve_permission(
        &self,
        _ctx: &OperatorCallContext,
        request: ResolvePermissionRequest,
    ) -> VibexResult<AgentSession> {
        let session_id = request.session_id.clone();
        self.manager.resolve_permission(request).await?;
        self.manager.get_session(&session_id).await
    }

    async fn resolve_elicitation(
        &self,
        _ctx: &OperatorCallContext,
        request: ResolveElicitationRequest,
    ) -> VibexResult<AgentSession> {
        let session_id = request.session_id.clone();
        self.manager.resolve_elicitation(request).await?;
        self.manager.get_session(&session_id).await
    }

    async fn list_workspaces(&self) -> VibexResult<Vec<WorkspaceRecord>> {
        Ok(self
            .workspace
            .list()?
            .into_iter()
            .map(|(_, ws)| ws)
            .collect())
    }

    async fn list_files(&self, request: FileTreeRequest) -> VibexResult<Vec<FileTreeEntry>> {
        self.files.list_tree(&request)
    }

    async fn read_file(&self, request: FileReadRequest) -> VibexResult<FileReadResponse> {
        self.files.read(&request)
    }

    async fn search_files(&self, request: FileSearchRequest) -> VibexResult<Vec<FileSearchResult>> {
        self.files.search(&request)
    }

    async fn write_file(
        &self,
        _ctx: &OperatorCallContext,
        request: FileWriteRequest,
    ) -> VibexResult<FileReadResponse> {
        self.files.write(&request)
    }

    async fn create_directory(
        &self,
        _ctx: &OperatorCallContext,
        request: FileMutationRequest,
    ) -> VibexResult<()> {
        self.files.create_directory(&request).map(|_| ())
    }

    async fn rename_path(
        &self,
        _ctx: &OperatorCallContext,
        request: FileMutationRequest,
    ) -> VibexResult<()> {
        self.files.rename(&request).map(|_| ())
    }

    async fn delete_path(
        &self,
        _ctx: &OperatorCallContext,
        request: FileMutationRequest,
    ) -> VibexResult<()> {
        self.files.delete(&request)
    }

    async fn git_status(&self, workspace_id: WorkspaceId) -> VibexResult<GitStatusSummary> {
        self.git.status(&workspace_id)
    }

    async fn git_diff(&self, request: GitDiffRequest) -> VibexResult<GitDiffResponse> {
        self.git.diff(&request)
    }

    async fn git_log(&self, request: GitHistoryRequest) -> VibexResult<GitHistoryResponse> {
        self.git.history(&request)
    }

    async fn git_commit_detail(
        &self,
        request: GitCommitDetailRequest,
    ) -> VibexResult<GitCommitDetail> {
        self.git.commit_detail(&request)
    }

    async fn git_blame(&self, request: GitBlameRequest) -> VibexResult<GitBlameResponse> {
        self.git.blame(&request)
    }

    async fn git_list_branches(
        &self,
        workspace_id: WorkspaceId,
    ) -> VibexResult<GitBranchListResponse> {
        self.git.branch_list(&workspace_id)
    }

    async fn git_stage(
        &self,
        _ctx: &OperatorCallContext,
        request: GitStageRequest,
    ) -> VibexResult<GitStatusSummary> {
        self.git.stage(&request)
    }

    async fn git_unstage(
        &self,
        _ctx: &OperatorCallContext,
        request: GitStageRequest,
    ) -> VibexResult<GitStatusSummary> {
        self.git.unstage(&request)
    }

    async fn git_discard(
        &self,
        _ctx: &OperatorCallContext,
        request: GitStageRequest,
    ) -> VibexResult<GitStatusSummary> {
        self.git.revert(&request)
    }

    async fn git_commit(
        &self,
        _ctx: &OperatorCallContext,
        request: GitCommitRequest,
    ) -> VibexResult<GitCommitResult> {
        self.git.commit(&request)
    }

    async fn git_branch_create(
        &self,
        _ctx: &OperatorCallContext,
        request: GitBranchCreateRequest,
    ) -> VibexResult<GitStatusSummary> {
        self.git.branch_create(&request)
    }

    async fn git_branch_checkout(
        &self,
        _ctx: &OperatorCallContext,
        request: GitBranchCheckoutRequest,
    ) -> VibexResult<GitStatusSummary> {
        self.git.branch_checkout(&request)
    }

    async fn git_remote_action(
        &self,
        _ctx: &OperatorCallContext,
        request: GitRemoteActionRequest,
    ) -> VibexResult<GitRemoteActionResult> {
        self.git.remote_action(&request)
    }

    async fn git_merge(
        &self,
        _ctx: &OperatorCallContext,
        request: GitMergeRequest,
    ) -> VibexResult<GitMergeResult> {
        self.git.merge(&request)
    }

    async fn git_rebase(
        &self,
        _ctx: &OperatorCallContext,
        request: GitRebaseRequest,
    ) -> VibexResult<GitRebaseResult> {
        self.git.rebase(&request)
    }

    async fn git_stash(
        &self,
        _ctx: &OperatorCallContext,
        request: GitStashRequest,
    ) -> VibexResult<GitStashResult> {
        self.git.stash(&request)
    }

    async fn forge_list_prs(
        &self,
        query: vibex_core::ChangeRequestListQuery,
    ) -> VibexResult<vibex_core::ChangeRequestPage> {
        self.runtime()?.forge().list_change_requests(query).await
    }

    async fn forge_get_pr(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        number: u64,
    ) -> VibexResult<vibex_core::ChangeRequestDetail> {
        self.runtime()?
            .forge()
            .get_change_request_detail(workspace_id.as_ref(), repo, number)
            .await
    }

    async fn forge_list_issues(
        &self,
        query: vibex_core::IssueListQuery,
    ) -> VibexResult<vibex_core::IssuePage> {
        self.runtime()?.forge().list_issues(query).await
    }

    async fn forge_get_issue(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        number: u64,
    ) -> VibexResult<vibex_core::ForgeIssueDetail> {
        self.runtime()?
            .forge()
            .get_issue_detail(workspace_id.as_ref(), repo, number)
            .await
    }

    async fn forge_list_ci_runs(
        &self,
        query: vibex_core::CiRunListQuery,
    ) -> VibexResult<vibex_core::CiRunPage> {
        self.runtime()?.forge().list_ci_runs(query).await
    }

    async fn forge_get_failed_log(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        run_id: u64,
        max_bytes: usize,
    ) -> VibexResult<vibex_core::RedactedLogTail> {
        self.runtime()?
            .forge()
            .get_failed_log_tail(workspace_id.as_ref(), repo, run_id, max_bytes)
            .await
    }

    async fn forge_post_comment(
        &self,
        ctx: &OperatorCallContext,
        input: vibex_core::PostCommentInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        self.runtime()?
            .forge()
            .post_comment(&ctx.effective_idempotency_key(), input)
            .await
    }

    async fn forge_create_pr(
        &self,
        ctx: &OperatorCallContext,
        input: vibex_core::CreateChangeRequestInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        self.runtime()?
            .forge()
            .create_change_request(&ctx.effective_idempotency_key(), input)
            .await
    }

    async fn forge_get_status(
        &self,
        workspace_id: WorkspaceId,
        branch_override: Option<String>,
    ) -> VibexResult<vibex_core::BranchForgeStatus> {
        self.runtime()?
            .forge()
            .get_branch_status(&workspace_id, branch_override)
            .await
    }

    async fn forge_get_pr_diff(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        number: u64,
        head_sha: Option<String>,
    ) -> VibexResult<Vec<vibex_core::ForgeDiffFile>> {
        self.runtime()?
            .forge()
            .get_change_request_diff(workspace_id.as_ref(), repo, number, head_sha)
            .await
    }

    async fn forge_stage_review_draft(
        &self,
        repo_key: String,
        pr_number: u64,
        head_sha: String,
        file_path: String,
        line_number: Option<u32>,
        side: Option<String>,
        body: String,
    ) -> VibexResult<vibex_core::ForgeReviewDraft> {
        self.runtime()?.forge().add_review_draft(
            &repo_key,
            pr_number,
            &head_sha,
            &file_path,
            line_number,
            side.as_deref(),
            &body,
        )
    }

    async fn forge_link_session(
        &self,
        input: vibex_core::LinkSessionForgeInput,
    ) -> VibexResult<vibex_core::SessionForgeLink> {
        self.runtime()?.forge().link_session(input)
    }

    async fn forge_submit_review(
        &self,
        ctx: &OperatorCallContext,
        input: vibex_core::SubmitReviewInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        self.runtime()?
            .forge()
            .submit_review(&ctx.effective_idempotency_key(), input)
            .await
    }

    async fn forge_create_issue(
        &self,
        ctx: &OperatorCallContext,
        input: vibex_core::CreateIssueInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        self.runtime()?
            .forge()
            .create_issue(&ctx.effective_idempotency_key(), input)
            .await
    }

    async fn forge_rerun_ci(
        &self,
        ctx: &OperatorCallContext,
        input: vibex_core::RerunCiInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        self.runtime()?
            .forge()
            .rerun_ci(&ctx.effective_idempotency_key(), input)
            .await
    }

    async fn forge_merge_pr(
        &self,
        ctx: &OperatorCallContext,
        input: vibex_core::MergeChangeRequestInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        self.runtime()?
            .forge()
            .merge_change_request(&ctx.effective_idempotency_key(), input)
            .await
    }

    async fn forge_close_pr(
        &self,
        ctx: &OperatorCallContext,
        input: vibex_core::CloseChangeRequestInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        self.runtime()?
            .forge()
            .close_change_request(&ctx.effective_idempotency_key(), input)
            .await
    }

    async fn list_automations(
        &self,
        request: AutomationGraphListRequest,
    ) -> VibexResult<Vec<AutomationGraph>> {
        self.automation.list(request)
    }

    async fn create_automation(
        &self,
        _ctx: &OperatorCallContext,
        request: AutomationGraphCreateRequest,
    ) -> VibexResult<AutomationGraph> {
        self.automation.create(request)
    }

    async fn update_automation(
        &self,
        _ctx: &OperatorCallContext,
        request: AutomationGraphUpdateRequest,
    ) -> VibexResult<AutomationGraph> {
        self.automation.update(request)
    }

    async fn set_automation_status(
        &self,
        _ctx: &OperatorCallContext,
        graph_id: AutomationGraphId,
        status: AutomationGraphStatus,
    ) -> VibexResult<AutomationGraph> {
        match status {
            AutomationGraphStatus::Active => self.automation.resume(&graph_id),
            AutomationGraphStatus::Paused => self.automation.pause(&graph_id),
            AutomationGraphStatus::Deleted => self.automation.archive(&graph_id),
        }
    }

    async fn archive_automation(
        &self,
        _ctx: &OperatorCallContext,
        graph_id: AutomationGraphId,
    ) -> VibexResult<AutomationGraph> {
        self.automation.archive(&graph_id)
    }

    async fn run_automation(
        &self,
        _ctx: &OperatorCallContext,
        request: AutomationRunStartRequest,
    ) -> VibexResult<AutomationRun> {
        self.automation.start_run(request).await
    }

    async fn list_automation_runs(
        &self,
        request: AutomationRunListRequest,
    ) -> VibexResult<Vec<AutomationRun>> {
        self.automation.list_runs(request)
    }

    async fn cancel_automation_run(
        &self,
        _ctx: &OperatorCallContext,
        request: AutomationRunCancelRequest,
    ) -> VibexResult<AutomationRun> {
        self.automation.cancel_run(request)
    }

    async fn list_scheduled_tasks(
        &self,
        request: ScheduledTaskListRequest,
    ) -> VibexResult<Vec<ScheduledTask>> {
        self.scheduled.list(request)
    }

    async fn create_scheduled_task(
        &self,
        _ctx: &OperatorCallContext,
        request: ScheduledTaskCreateRequest,
    ) -> VibexResult<ScheduledTask> {
        self.scheduled.create(request)
    }

    async fn update_scheduled_task(
        &self,
        _ctx: &OperatorCallContext,
        request: ScheduledTaskUpdateRequest,
    ) -> VibexResult<ScheduledTask> {
        self.scheduled.update(request)
    }

    async fn set_scheduled_task_status(
        &self,
        _ctx: &OperatorCallContext,
        task_id: ScheduledTaskId,
        status: ScheduledTaskStatus,
    ) -> VibexResult<ScheduledTask> {
        match status {
            ScheduledTaskStatus::Active => self.scheduled.resume(&task_id),
            ScheduledTaskStatus::Paused => self.scheduled.pause(&task_id),
            ScheduledTaskStatus::Deleted => self.scheduled.delete(&task_id),
        }
    }

    async fn delete_scheduled_task(
        &self,
        _ctx: &OperatorCallContext,
        task_id: ScheduledTaskId,
    ) -> VibexResult<()> {
        let _ = self.scheduled.delete(&task_id)?;
        Ok(())
    }

    async fn list_scheduled_task_runs(
        &self,
        request: ScheduledTaskRunListRequest,
    ) -> VibexResult<Vec<ScheduledTaskRun>> {
        self.scheduled.list_runs(request)
    }

    async fn list_providers(
        &self,
        include_hidden: bool,
        agent_id: Option<AgentId>,
    ) -> VibexResult<OperatorProvidersSnapshot> {
        let runtime = self.runtime()?;
        let mgmt = runtime.providers().management();
        let model_provider_profiles = if include_hidden {
            mgmt.list_model_provider_profiles()?
        } else {
            mgmt.list_visible_model_provider_profiles()?
        };
        let mut provider_profiles = mgmt.list_profiles()?;
        let mut agent_model_provider_bindings = mgmt.list_all_agent_model_provider_bindings()?;
        let model_routes = mgmt.list_model_routes()?;
        let mut agent_model_route_bindings = mgmt.list_all_agent_model_route_bindings()?;
        let mut agent_model_source_defaults = mgmt.list_agent_model_source_defaults()?;
        if let Some(ref target_agent) = agent_id {
            provider_profiles.retain(|prof| &prof.agent_id == target_agent);
            agent_model_provider_bindings.retain(|b| &b.agent_id == target_agent);
            agent_model_route_bindings.retain(|b| &b.agent_id == target_agent);
            agent_model_source_defaults.retain(|d| &d.agent_id == target_agent);
        }
        Ok(OperatorProvidersSnapshot {
            model_provider_profiles,
            provider_profiles,
            agent_model_provider_bindings,
            model_routes,
            agent_model_route_bindings,
            agent_model_source_defaults,
        })
    }

    async fn create_model_provider(
        &self,
        _ctx: &OperatorCallContext,
        request: ModelProviderProfileCreateRequest,
    ) -> VibexResult<ModelProviderProfile> {
        let runtime = self.runtime()?;
        let created = runtime
            .providers()
            .management()
            .create_model_provider_profile(request)?;
        runtime.refresh_gateway_catalog()?;
        Ok(created)
    }

    async fn update_model_provider(
        &self,
        _ctx: &OperatorCallContext,
        request: ModelProviderProfileUpdateRequest,
    ) -> VibexResult<ModelProviderProfile> {
        let runtime = self.runtime()?;
        let updated = runtime
            .providers()
            .management()
            .update_model_provider_profile(request)?;
        runtime.refresh_gateway_catalog()?;
        Ok(updated)
    }

    async fn delete_model_provider(
        &self,
        _ctx: &OperatorCallContext,
        model_provider_profile_id: ModelProviderProfileId,
    ) -> VibexResult<()> {
        let runtime = self.runtime()?;
        runtime
            .providers()
            .management()
            .delete_model_provider_profile(&model_provider_profile_id)?;
        runtime.refresh_gateway_catalog()?;
        Ok(())
    }

    async fn mutate_provider_secret(
        &self,
        _ctx: &OperatorCallContext,
        request: ProviderCredentialSecretMutationRequest,
    ) -> VibexResult<ModelProviderProfile> {
        let runtime = self.runtime()?;
        let updated = runtime
            .providers()
            .management()
            .mutate_provider_credential_secret(request)?;
        runtime.refresh_gateway_catalog()?;
        Ok(updated)
    }

    async fn test_model_provider(
        &self,
        model_provider_profile_id: ModelProviderProfileId,
    ) -> VibexResult<ModelProviderTestResult> {
        let runtime = self.runtime()?;
        tokio::task::spawn_blocking(move || {
            runtime
                .providers()
                .management()
                .test_model_provider_profile(ModelProviderTestRequest {
                    model_provider_profile_id,
                })
        })
        .await
        .map_err(|error| {
            VibexError::process(
                "operator_provider_test_join_failed",
                format!("provider test task failed: {error}"),
            )
        })?
    }

    async fn fetch_model_provider_models(
        &self,
        model_provider_profile_id: ModelProviderProfileId,
    ) -> VibexResult<ModelProviderFetchModelsResponse> {
        let runtime = self.runtime()?;
        tokio::task::spawn_blocking(move || {
            runtime
                .providers()
                .management()
                .fetch_model_provider_profile_models(ModelProviderFetchModelsRequest {
                    model_provider_profile_id,
                })
        })
        .await
        .map_err(|error| {
            VibexError::process(
                "operator_provider_fetch_models_join_failed",
                format!("provider fetch models task failed: {error}"),
            )
        })?
    }

    async fn create_model_provider_binding(
        &self,
        _ctx: &OperatorCallContext,
        request: AgentModelProviderBindingCreateRequest,
    ) -> VibexResult<AgentModelProviderBinding> {
        let runtime = self.runtime()?;
        let created = runtime
            .providers()
            .management()
            .create_agent_model_provider_binding(request)?;
        runtime.refresh_gateway_catalog()?;
        Ok(created)
    }

    async fn update_model_provider_binding(
        &self,
        _ctx: &OperatorCallContext,
        request: AgentModelProviderBindingUpdateRequest,
    ) -> VibexResult<AgentModelProviderBinding> {
        let runtime = self.runtime()?;
        let updated = runtime
            .providers()
            .management()
            .update_agent_model_provider_binding(request)?;
        runtime.refresh_gateway_catalog()?;
        Ok(updated)
    }

    async fn create_provider_profile(
        &self,
        _ctx: &OperatorCallContext,
        request: ProviderProfileCreateRequest,
    ) -> VibexResult<ProviderProfile> {
        let runtime = self.runtime()?;
        let created = runtime.providers().management().create_profile(request)?;
        runtime.refresh_gateway_catalog()?;
        Ok(created)
    }

    async fn update_provider_profile(
        &self,
        _ctx: &OperatorCallContext,
        request: ProviderProfileUpdateRequest,
    ) -> VibexResult<ProviderProfile> {
        let runtime = self.runtime()?;
        let updated = runtime.providers().management().update_profile(request)?;
        runtime.refresh_gateway_catalog()?;
        Ok(updated)
    }

    async fn delete_provider_profile(
        &self,
        _ctx: &OperatorCallContext,
        provider_profile_id: ProviderProfileId,
    ) -> VibexResult<()> {
        let runtime = self.runtime()?;
        runtime
            .providers()
            .management()
            .delete_profile(ProviderProfileDeleteRequest {
                provider_profile_id,
            })?;
        runtime.refresh_gateway_catalog()?;
        Ok(())
    }

    async fn create_model_route(
        &self,
        _ctx: &OperatorCallContext,
        route: ModelRoute,
    ) -> VibexResult<ModelRoute> {
        let runtime = self.runtime()?;
        let created = runtime.providers().service().create_model_route(route)?;
        runtime.refresh_gateway_catalog()?;
        Ok(created)
    }

    async fn update_model_route(
        &self,
        _ctx: &OperatorCallContext,
        request: ModelRouteUpdateRequest,
    ) -> VibexResult<ModelRoute> {
        let runtime = self.runtime()?;
        let updated = runtime
            .providers()
            .service()
            .update_model_route(request.route, request.expected_revision)?;
        runtime.refresh_gateway_catalog()?;
        Ok(updated)
    }

    async fn delete_model_route(
        &self,
        _ctx: &OperatorCallContext,
        model_route_id: ModelRouteId,
    ) -> VibexResult<bool> {
        let runtime = self.runtime()?;
        let deleted = runtime
            .providers()
            .service()
            .delete_model_route(&model_route_id)?;
        runtime.refresh_gateway_catalog()?;
        Ok(deleted)
    }

    async fn bind_model_route(
        &self,
        _ctx: &OperatorCallContext,
        agent_id: AgentId,
        model_route_id: ModelRouteId,
        make_default: bool,
    ) -> VibexResult<AgentModelRouteBinding> {
        let runtime = self.runtime()?;
        let binding = runtime.providers().service().bind_model_route(
            &agent_id,
            &model_route_id,
            make_default,
        )?;
        runtime.refresh_gateway_catalog()?;
        Ok(binding)
    }

    async fn unbind_model_route(
        &self,
        _ctx: &OperatorCallContext,
        agent_id: AgentId,
        model_route_id: ModelRouteId,
    ) -> VibexResult<bool> {
        let runtime = self.runtime()?;
        let removed = runtime
            .providers()
            .service()
            .unbind_model_route(&agent_id, &model_route_id)?;
        runtime.refresh_gateway_catalog()?;
        Ok(removed)
    }

    async fn set_agent_default_model_route(
        &self,
        _ctx: &OperatorCallContext,
        agent_id: AgentId,
        model_route_id: ModelRouteId,
    ) -> VibexResult<()> {
        let runtime = self.runtime()?;
        runtime
            .providers()
            .service()
            .set_agent_default_model_route(&agent_id, &model_route_id)?;
        runtime.refresh_gateway_catalog()?;
        Ok(())
    }

    async fn set_agent_model_source_default(
        &self,
        _ctx: &OperatorCallContext,
        agent_id: AgentId,
        scope: ProviderProfileDefaultScope,
        source: Option<AgentModelSourceRef>,
    ) -> VibexResult<Option<AgentModelSourceDefault>> {
        let runtime = self.runtime()?;
        let mgmt = runtime.providers().management();
        match source {
            Some(source) => {
                let updated =
                    mgmt.set_agent_model_source_default(SetAgentModelSourceDefaultRequest {
                        agent_id,
                        scope,
                        source,
                    })?;
                Ok(Some(updated))
            }
            None => {
                let _ =
                    mgmt.clear_agent_model_source_default(ClearAgentModelSourceDefaultRequest {
                        agent_id,
                        scope,
                    })?;
                Ok(None)
            }
        }
    }

    async fn list_agents(
        &self,
        include_disabled: bool,
        refresh_discovery: bool,
    ) -> VibexResult<OperatorAgentsSnapshot> {
        let runtime = self.runtime()?;
        let mgmt = runtime.providers().management();
        let req = AgentListRequest { include_disabled };
        let agents = if refresh_discovery {
            let mgmt_bg = mgmt.clone();
            tokio::task::spawn_blocking(move || mgmt_bg.list_agents(req))
                .await
                .map_err(|error| {
                    VibexError::process(
                        "operator_list_agents_join_failed",
                        format!("list_agents task failed: {error}"),
                    )
                })??
        } else {
            mgmt.list_agents_cached(req)?
        };
        let catalog = mgmt.list_agent_catalog()?;
        let auth_contexts = runtime.agent().list_auth_contexts()?;
        Ok(OperatorAgentsSnapshot {
            agents: agents.agents,
            catalog,
            auth_contexts,
        })
    }

    async fn create_custom_agent(
        &self,
        _ctx: &OperatorCallContext,
        request: CustomAgentCreateRequest,
    ) -> VibexResult<AgentSnapshotEntry> {
        let runtime = self.runtime()?;
        runtime
            .providers()
            .management()
            .create_custom_agent(request)
    }

    async fn delete_custom_agent(
        &self,
        _ctx: &OperatorCallContext,
        agent_id: AgentId,
    ) -> VibexResult<()> {
        let runtime = self.runtime()?;
        runtime
            .providers()
            .management()
            .delete_custom_agent(CustomAgentDeleteRequest { agent_id })
    }

    async fn update_agent_config(
        &self,
        _ctx: &OperatorCallContext,
        request: AgentUpdateConfigRequest,
    ) -> VibexResult<AgentSnapshotEntry> {
        let runtime = self.runtime()?;
        runtime
            .providers()
            .management()
            .update_agent_config(request)
    }

    async fn manage_agent_install(
        &self,
        _ctx: &OperatorCallContext,
        agent_id: AgentId,
        action: OperatorAgentInstallAction,
    ) -> VibexResult<AgentManagedInstallState> {
        let runtime = self.runtime()?;
        let agent = runtime.agent();
        match action {
            OperatorAgentInstallAction::Install => agent.install_managed_agent(agent_id).await,
            OperatorAgentInstallAction::CheckUpdate => {
                agent.check_managed_agent_update(agent_id).await
            }
            OperatorAgentInstallAction::Rollback => agent.rollback_managed_agent(agent_id).await,
            OperatorAgentInstallAction::Uninstall => agent.uninstall_managed_agent(agent_id).await,
        }
    }

    async fn agent_auth_status(
        &self,
        request: OperatorAgentAuthStatusToolRequest,
    ) -> VibexResult<OperatorAgentAuthStatusResponse> {
        let runtime = self.runtime()?;
        let agent = runtime.agent();
        let supports_agent_account = agent
            .auth_contexts()
            .supports_agent_account(&request.agent_id);
        let auth_context = if supports_agent_account {
            if request.ensure_default_context {
                Some(agent.ensure_default_auth_context(&request.agent_id)?)
            } else {
                agent
                    .list_auth_contexts()?
                    .into_iter()
                    .find(|ctx_item| ctx_item.agent_id == request.agent_id)
            }
        } else {
            None
        };
        let auth_catalog = if request.refresh_methods {
            agent
                .refresh_auth_methods(request.agent_id.clone(), request.provider_profile_id)
                .await?
        } else {
            agent
                .list_auth_methods(request.agent_id.clone(), request.provider_profile_id)
                .await?
        };
        let operation = match request.operation_id {
            Some(ref op_id) => Some(agent.authentication_operation(op_id)?),
            None => None,
        };
        Ok(OperatorAgentAuthStatusResponse {
            agent_id: request.agent_id,
            supports_agent_account,
            auth_context,
            auth_catalog,
            operation,
        })
    }

    async fn agent_auth_login(
        &self,
        _ctx: &OperatorCallContext,
        request: OperatorAgentAuthLoginToolRequest,
    ) -> VibexResult<AgentAuthContextAuthenticateResult> {
        let runtime = self.runtime()?;
        let agent = runtime.agent();
        let auth_context = match request.auth_context_id {
            Some(id) => agent.auth_contexts().get(&id)?,
            None => agent.ensure_default_auth_context(&request.agent_id)?,
        };
        let expected_context_revision = request
            .expected_context_revision
            .unwrap_or(auth_context.revision);
        let operation_id = request.operation_id.unwrap_or_default();
        agent
            .authenticate_context(AgentAuthContextAuthenticateRequest {
                operation_id,
                auth_context_id: auth_context.id,
                expected_context_revision,
                method_id: request.method_id,
                client_handles_browser: request.client_handles_browser,
            })
            .await
    }

    async fn agent_auth_action(
        &self,
        ctx: &OperatorCallContext,
        request: OperatorAgentAuthActionToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let runtime = self.runtime()?;
        let agent = runtime.agent();

        if request.action == OperatorAgentAuthActionKind::ForwardCallback {
            let callback = request.callback.ok_or_else(|| {
                VibexError::validation(
                    "operator_invalid_arguments",
                    "`callback` is required when action is `forward_callback`",
                )
            })?;
            let response = agent.forward_agent_auth_callback(callback).await?;
            return serde_json::to_value(response).map_err(|error| {
                VibexError::process(
                    "operator_serialize_failed",
                    format!("failed to serialize auth callback response: {error}"),
                )
            });
        }

        let auth_context = match (request.auth_context_id, request.agent_id) {
            (Some(id), _) => agent.auth_contexts().get(&id)?,
            (None, Some(agent_id)) => agent.ensure_default_auth_context(&agent_id)?,
            (None, None) => {
                return Err(VibexError::validation(
                    "operator_invalid_arguments",
                    "either `authContextId` or `agentId` is required",
                ));
            }
        };
        if !ctx.principal.allows_agent(auth_context.agent_id.as_str()) {
            return Err(VibexError::permission(
                "operator_agent_denied",
                format!(
                    "agent `{}` is outside principal's agentAllowlist",
                    auth_context.agent_id
                ),
            ));
        }

        let expected_context_revision = request
            .expected_context_revision
            .unwrap_or(auth_context.revision);
        let value = match request.action {
            OperatorAgentAuthActionKind::Verify => {
                let res = agent
                    .verify_auth_context(AgentAuthContextVerifyRequest {
                        auth_context_id: auth_context.id,
                        expected_context_revision,
                        operation_id: request.operation_id,
                    })
                    .await?;
                serde_json::to_value(res)
            }
            OperatorAgentAuthActionKind::Cancel => {
                let operation_id = request.operation_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`operationId` is required when action is `cancel`",
                    )
                })?;
                let res = agent
                    .cancel_context_authentication(AgentAuthContextCancelAuthenticationRequest {
                        operation_id,
                        auth_context_id: auth_context.id,
                        expected_context_revision,
                    })
                    .await?;
                serde_json::to_value(res)
            }
            OperatorAgentAuthActionKind::RefreshModels => {
                let res = agent
                    .refresh_auth_context_models(AgentAuthContextRefreshModelsRequest {
                        auth_context_id: auth_context.id,
                        expected_context_revision,
                    })
                    .await?;
                serde_json::to_value(res)
            }
            OperatorAgentAuthActionKind::LogoutPreview => {
                let res = agent.preview_auth_context_logout(&auth_context.id)?;
                serde_json::to_value(res)
            }
            OperatorAgentAuthActionKind::Logout => {
                let confirmed_count = match request.confirmed_affected_session_count {
                    Some(count) => count,
                    None if request.force_logout => agent
                        .preview_auth_context_logout(&auth_context.id)?
                        .affected_session_ids
                        .len(),
                    None => {
                        return Err(VibexError::validation(
                            "operator_logout_confirmation_required",
                            "pass `confirmedAffectedSessionCount` from `logout_preview`, or set `forceLogout: true`",
                        ));
                    }
                };
                let res = agent
                    .logout_auth_context(AgentAuthContextLogoutRequest {
                        auth_context_id: auth_context.id,
                        expected_context_revision,
                        confirmed_affected_session_count: confirmed_count,
                    })
                    .await?;
                serde_json::to_value(res)
            }
            OperatorAgentAuthActionKind::ForwardCallback => unreachable!(),
        };
        value.map_err(|error| {
            VibexError::process(
                "operator_serialize_failed",
                format!("failed to serialize agent auth action response: {error}"),
            )
        })
    }

    async fn apply_operator_config(&self, config: OperatorConfig) -> VibexResult<()> {
        let Some(runtime_weak) = self.runtime_slot().get().cloned() else {
            return Ok(());
        };
        // Defer rebind/shutdown slightly so the current HTTP/MCP response
        // flushes cleanly before any listener graceful shutdown runs.
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let Some(runtime) = runtime_weak.upgrade() else {
                return;
            };
            let controller = runtime.operator();
            controller.ensure_workers_started().await;
            if let Err(error) = controller.rebind_http_listener(&config).await {
                tracing::warn!(
                    target: "vibex_operator",
                    error_code = %error.code,
                    "deferred operator listener rebind after vibex_operator_update_config failed"
                );
            }
        });
        Ok(())
    }

    async fn list_remote_instances(&self) -> VibexResult<serde_json::Value> {
        let home_dir = self.runtime()?.operator().home_dir().to_path_buf();
        let registry = load_remote_runtimes_json(&home_dir)?;
        let active_runtime_id = registry
            .get("activeRuntimeId")
            .and_then(|value| value.as_str())
            .unwrap_or("local")
            .to_string();
        let instances: Vec<serde_json::Value> = registry
            .get("runtimes")
            .and_then(|value| value.as_array())
            .map(|items| items.iter().map(redact_remote_runtime_entry).collect())
            .unwrap_or_default();
        let ssh_profiles = load_json_profile_list(&home_dir.join("ssh-connections.json"))?;
        let wsl_profiles = load_json_profile_list(&home_dir.join("wsl-connections.json"))?;
        Ok(serde_json::json!({
            "activeRuntimeId": active_runtime_id,
            "instances": instances,
            "sshProfiles": ssh_profiles,
            "wslProfiles": wsl_profiles,
        }))
    }

    async fn manage_remote_instance(
        &self,
        _ctx: &OperatorCallContext,
        request: OperatorManageRemoteInstanceToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let home_dir = self.runtime()?.operator().home_dir().to_path_buf();
        let registry_path = home_dir.join("remote-runtimes.json");
        match request.action {
            OperatorRemoteInstanceAction::AddPairingCode => Err(VibexError::validation(
                "remote_pairing_claim_requires_desktop_client",
                "Claiming a remote pairing code or link requires the Desktop remote-client pairing flow; use the Vibex Desktop Add Remote Instance dialog, or manage already-paired instances (rename/switch/remove) via this tool.",
            )),
            OperatorRemoteInstanceAction::Switch => {
                let target_id = request.instance_id.as_deref().unwrap_or("").trim();
                let mut registry = load_remote_runtimes_json(&home_dir)?;
                if target_id != "local" {
                    let exists = registry
                        .get("runtimes")
                        .and_then(|v| v.as_array())
                        .is_some_and(|items| {
                            items.iter().any(|item| {
                                item.get("id").and_then(|v| v.as_str()) == Some(target_id)
                            })
                        });
                    if !exists {
                        return Err(VibexError::validation(
                            "remote_instance_not_found",
                            format!("paired remote instance `{target_id}` was not found"),
                        ));
                    }
                }
                if let Some(obj) = registry.as_object_mut() {
                    obj.insert(
                        "activeRuntimeId".to_string(),
                        serde_json::Value::String(target_id.to_string()),
                    );
                }
                write_json_atomic_0600(&registry_path, &registry)?;
                Ok(serde_json::json!({
                    "action": "switch",
                    "activeRuntimeId": target_id,
                }))
            }
            OperatorRemoteInstanceAction::Rename => {
                let target_id = request.instance_id.as_deref().unwrap_or("").trim();
                if target_id == "local" {
                    return Err(VibexError::validation(
                        "remote_instance_local_immutable",
                        "the synthetic `local` runtime cannot be renamed via remote-runtimes.json",
                    ));
                }
                let display_name = request.display_name.as_deref().unwrap_or("").trim();
                let mut registry = load_remote_runtimes_json(&home_dir)?;
                let mut updated_entry = None;
                if let Some(items) = registry.get_mut("runtimes").and_then(|v| v.as_array_mut()) {
                    for item in items.iter_mut() {
                        if item.get("id").and_then(|v| v.as_str()) == Some(target_id) {
                            if let Some(obj) = item.as_object_mut() {
                                obj.insert(
                                    "displayName".to_string(),
                                    serde_json::Value::String(display_name.to_string()),
                                );
                            }
                            updated_entry = Some(redact_remote_runtime_entry(item));
                            break;
                        }
                    }
                }
                let Some(entry) = updated_entry else {
                    return Err(VibexError::validation(
                        "remote_instance_not_found",
                        format!("paired remote instance `{target_id}` was not found"),
                    ));
                };
                write_json_atomic_0600(&registry_path, &registry)?;
                Ok(serde_json::json!({
                    "action": "rename",
                    "instance": entry,
                }))
            }
            OperatorRemoteInstanceAction::Remove => {
                let target_id = request.instance_id.as_deref().unwrap_or("").trim();
                if target_id == "local" {
                    return Err(VibexError::validation(
                        "remote_instance_local_immutable",
                        "the synthetic `local` runtime cannot be removed",
                    ));
                }
                let mut registry = load_remote_runtimes_json(&home_dir)?;
                let mut removed = false;
                if let Some(items) = registry.get_mut("runtimes").and_then(|v| v.as_array_mut()) {
                    let before = items.len();
                    items.retain(|item| item.get("id").and_then(|v| v.as_str()) != Some(target_id));
                    removed = items.len() < before;
                }
                if !removed {
                    return Err(VibexError::validation(
                        "remote_instance_not_found",
                        format!("paired remote instance `{target_id}` was not found"),
                    ));
                }
                let reset_active =
                    registry.get("activeRuntimeId").and_then(|v| v.as_str()) == Some(target_id);
                if reset_active && let Some(obj) = registry.as_object_mut() {
                    obj.insert(
                        "activeRuntimeId".to_string(),
                        serde_json::Value::String("local".to_string()),
                    );
                }
                write_json_atomic_0600(&registry_path, &registry)?;
                Ok(serde_json::json!({
                    "action": "remove",
                    "removedInstanceId": target_id,
                    "activeRuntimeId": registry
                        .get("activeRuntimeId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("local"),
                }))
            }
        }
    }

    async fn manage_ssh_connection(
        &self,
        _ctx: &OperatorCallContext,
        request: OperatorManageSshConnectionToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let home_dir = self.runtime()?.operator().home_dir().to_path_buf();
        let store_path = home_dir.join("ssh-connections.json");
        match request.action {
            OperatorSshConnectionAction::ListProfiles => {
                let profiles = load_json_profile_list(&store_path)?;
                Ok(serde_json::json!({
                    "action": "list_profiles",
                    "profiles": profiles,
                }))
            }
            OperatorSshConnectionAction::DiscoverConfig => {
                let config_path = match request.ssh_config_path.as_deref() {
                    Some(path) if !path.trim().is_empty() => PathBuf::from(path.trim()),
                    _ => default_ssh_config_path()?,
                };
                let hosts = parse_ssh_config_hosts(&config_path)?;
                Ok(serde_json::json!({
                    "action": "discover_config",
                    "sshConfigPath": config_path.to_string_lossy(),
                    "hosts": hosts,
                }))
            }
            OperatorSshConnectionAction::UpsertProfile => {
                let mut profile = request.profile.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "profile object is required for upsert_profile",
                    )
                })?;
                let obj = profile.as_object_mut().ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "profile must be a JSON object",
                    )
                })?;
                let host = obj
                    .get("host")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
                if host.is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "SSH profile requires a non-empty `host`",
                    ));
                }
                let id = obj
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        format!("ssh-{}", vibex_core::new_session_clone_transfer_id())
                    });
                obj.insert("id".to_string(), serde_json::Value::String(id.clone()));
                if obj
                    .get("displayName")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    obj.insert("displayName".to_string(), serde_json::Value::String(host));
                }
                obj.entry("sshAlias".to_string())
                    .or_insert_with(|| serde_json::Value::String(String::new()));
                obj.entry("port".to_string())
                    .or_insert_with(|| serde_json::json!(22));
                obj.entry("remoteInstallRoot".to_string())
                    .or_insert_with(|| serde_json::Value::String("~/.vibex-server".to_string()));
                obj.entry("remoteHome".to_string()).or_insert_with(|| {
                    serde_json::Value::String("~/.vibex-server/home".to_string())
                });
                obj.entry("workspaceRoots".to_string())
                    .or_insert_with(|| serde_json::json!([]));
                obj.entry("remotePort".to_string())
                    .or_insert_with(|| serde_json::json!(18888));
                obj.entry("localTunnelPort".to_string())
                    .or_insert_with(|| serde_json::json!(0));
                obj.entry("channel".to_string())
                    .or_insert_with(|| serde_json::Value::String("stable".to_string()));
                obj.entry("createdAtMs".to_string())
                    .or_insert_with(|| serde_json::json!(unix_timestamp_ms()));
                let mut profiles = load_json_profile_list(&store_path)?;
                if let Some(existing) = profiles
                    .iter_mut()
                    .find(|item| item.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
                {
                    *existing = profile.clone();
                } else {
                    profiles.push(profile.clone());
                }
                write_json_profile_list(&store_path, &profiles)?;
                Ok(serde_json::json!({
                    "action": "upsert_profile",
                    "profile": profile,
                }))
            }
            OperatorSshConnectionAction::DeleteProfile => {
                let profile_id = request.profile_id.as_deref().unwrap_or("").trim();
                let mut profiles = load_json_profile_list(&store_path)?;
                let before = profiles.len();
                profiles.retain(|item| item.get("id").and_then(|v| v.as_str()) != Some(profile_id));
                if profiles.len() == before {
                    return Err(VibexError::validation(
                        "ssh_profile_not_found",
                        format!("SSH profile `{profile_id}` was not found"),
                    ));
                }
                write_json_profile_list(&store_path, &profiles)?;
                Ok(serde_json::json!({
                    "action": "delete_profile",
                    "deletedProfileId": profile_id,
                }))
            }
            OperatorSshConnectionAction::Status => {
                let profiles = load_json_profile_list(&store_path)?;
                let filtered: Vec<serde_json::Value> = match request.profile_id.as_deref() {
                    Some(id) if !id.trim().is_empty() => profiles
                        .into_iter()
                        .filter(|item| item.get("id").and_then(|v| v.as_str()) == Some(id.trim()))
                        .collect(),
                    _ => profiles,
                };
                Ok(serde_json::json!({
                    "action": "status",
                    "desktopSupervisorAttached": false,
                    "profiles": filtered,
                }))
            }
            OperatorSshConnectionAction::Connect
            | OperatorSshConnectionAction::Disconnect
            | OperatorSshConnectionAction::Provision => Err(VibexError::validation(
                "ssh_desktop_supervisor_unavailable",
                "Live SSH tunnel connect/disconnect/provision is owned by the Vibex Desktop SSH supervisor process; manage profiles and ~/.ssh/config discovery via this tool and trigger live tunnel supervision from the Desktop shell.",
            )),
        }
    }

    async fn manage_wsl_connection(
        &self,
        _ctx: &OperatorCallContext,
        request: OperatorManageWslConnectionToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let home_dir = self.runtime()?.operator().home_dir().to_path_buf();
        let store_path = home_dir.join("wsl-connections.json");
        match request.action {
            OperatorWslConnectionAction::ListProfiles => {
                let profiles = load_json_profile_list(&store_path)?;
                Ok(serde_json::json!({
                    "action": "list_profiles",
                    "profiles": profiles,
                }))
            }
            OperatorWslConnectionAction::DiscoverDistros => {
                #[cfg(target_os = "windows")]
                {
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    let mut command = tokio::process::Command::new("wsl.exe");
                    command.args(["-l", "-q"]).creation_flags(CREATE_NO_WINDOW);
                    let output = run_bounded_async_probe(
                        &mut command,
                        WSL_DISCOVER_PROBE_TIMEOUT,
                        WSL_DISCOVER_PROBE_MAX_BYTES,
                    )
                    .await
                    .map_err(|error| {
                        VibexError::process(
                            "wsl_discover_failed",
                            format!("failed to run wsl.exe -l -q: {error}"),
                        )
                    })?;
                    let distros = parse_wsl_distro_list(&output.stdout);
                    Ok(serde_json::json!({
                        "action": "discover_distros",
                        "supported": true,
                        "distros": distros,
                    }))
                }
                #[cfg(not(target_os = "windows"))]
                {
                    Ok(serde_json::json!({
                        "action": "discover_distros",
                        "supported": false,
                        "distros": [],
                    }))
                }
            }
            OperatorWslConnectionAction::UpsertProfile => {
                let mut profile = request.profile.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "profile object is required for upsert_profile",
                    )
                })?;
                let obj = profile.as_object_mut().ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "profile must be a JSON object",
                    )
                })?;
                let distro = obj
                    .get("distro")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
                if distro.is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "WSL profile requires a non-empty `distro`",
                    ));
                }
                let id = obj
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        format!("wsl-{}", vibex_core::new_session_clone_transfer_id())
                    });
                obj.insert("id".to_string(), serde_json::Value::String(id.clone()));
                if obj
                    .get("displayName")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    obj.insert("displayName".to_string(), serde_json::Value::String(distro));
                }
                obj.entry("remoteHome".to_string())
                    .or_insert_with(|| serde_json::Value::String("/home/user".to_string()));
                obj.entry("installRoot".to_string()).or_insert_with(|| {
                    serde_json::Value::String("/home/user/.vibex-server".to_string())
                });
                obj.entry("workspaceRoots".to_string())
                    .or_insert_with(|| serde_json::json!(["/home/user"]));
                obj.entry("remotePort".to_string())
                    .or_insert_with(|| serde_json::json!(18888));
                obj.entry("createdAtMs".to_string())
                    .or_insert_with(|| serde_json::json!(unix_timestamp_ms()));
                let mut profiles = load_json_profile_list(&store_path)?;
                if let Some(existing) = profiles
                    .iter_mut()
                    .find(|item| item.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
                {
                    *existing = profile.clone();
                } else {
                    profiles.push(profile.clone());
                }
                write_json_profile_list(&store_path, &profiles)?;
                Ok(serde_json::json!({
                    "action": "upsert_profile",
                    "profile": profile,
                }))
            }
            OperatorWslConnectionAction::DeleteProfile => {
                let profile_id = request.profile_id.as_deref().unwrap_or("").trim();
                let mut profiles = load_json_profile_list(&store_path)?;
                let before = profiles.len();
                profiles.retain(|item| item.get("id").and_then(|v| v.as_str()) != Some(profile_id));
                if profiles.len() == before {
                    return Err(VibexError::validation(
                        "wsl_profile_not_found",
                        format!("WSL profile `{profile_id}` was not found"),
                    ));
                }
                write_json_profile_list(&store_path, &profiles)?;
                Ok(serde_json::json!({
                    "action": "delete_profile",
                    "deletedProfileId": profile_id,
                }))
            }
            OperatorWslConnectionAction::Status => {
                let profiles = load_json_profile_list(&store_path)?;
                let filtered: Vec<serde_json::Value> = match request.profile_id.as_deref() {
                    Some(id) if !id.trim().is_empty() => profiles
                        .into_iter()
                        .filter(|item| item.get("id").and_then(|v| v.as_str()) == Some(id.trim()))
                        .collect(),
                    _ => profiles,
                };
                Ok(serde_json::json!({
                    "action": "status",
                    "desktopSupervisorAttached": false,
                    "profiles": filtered,
                }))
            }
            OperatorWslConnectionAction::Connect
            | OperatorWslConnectionAction::Disconnect
            | OperatorWslConnectionAction::Provision => Err(VibexError::validation(
                "wsl_desktop_supervisor_unavailable",
                "Live WSL runtime connect/disconnect/provision is owned by the Vibex Desktop WSL supervisor process; manage profiles and distro discovery via this tool and trigger live WSL supervision from the Desktop shell.",
            )),
        }
    }

    async fn clone_sessions(
        &self,
        ctx: &OperatorCallContext,
        request: OperatorCloneSessionsToolRequest,
    ) -> VibexResult<serde_json::Value> {
        if let Some(target_instance) = request.target_instance_id.as_deref() {
            let trimmed = target_instance.trim();
            if !trimmed.is_empty() && trimmed != "local" {
                return Err(VibexError::validation(
                    "remote_target_clone_use_bundle_tools",
                    format!(
                        "Direct cloning into remote instance `{trimmed}` requires an active Desktop remote-client bridge; for cross-instance Operator cloning, call `vibex_export_session_clone_bundle` on the source runtime, transfer any staged artifacts with `vibex_transfer_session_clone_artifact`, and call `vibex_import_session_clone_bundle` on the target runtime."
                    ),
                ));
            }
        }

        let session_ids = self.resolve_clone_scope_session_ids(&request).await?;
        if session_ids.is_empty() {
            return Err(VibexError::validation(
                "session_clone_no_matching_sessions",
                "no active ACP sessions matched the requested clone scope",
            ));
        }

        // Enforce workspace & agent allowlists on every resolved source session.
        let mut first_workspace_root: Option<String> = None;
        for sid in &session_ids {
            let session = self.manager.get_session(sid).await?;
            if !ctx.principal.allows_workspace(&session.workspace_root) {
                return Err(VibexError::permission(
                    "operator_workspace_denied",
                    format!(
                        "principal is not authorized for source session workspace `{}`",
                        session.workspace_root
                    ),
                ));
            }
            if !ctx.principal.allows_agent(session.agent_id.as_str()) {
                return Err(VibexError::permission(
                    "operator_agent_denied",
                    format!(
                        "principal is not authorized for source session agent `{}`",
                        session.agent_id
                    ),
                ));
            }
            if first_workspace_root.is_none() {
                first_workspace_root = Some(session.workspace_root);
            }
        }

        let target_workspace_root = if let Some(root) = request
            .target_workspace_root
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            root.to_string()
        } else if let Some(ws_id) = request.target_workspace_id.as_ref() {
            let (_, ws) = self.workspace.get(ws_id)?;
            ws.root_path
        } else {
            first_workspace_root.ok_or_else(|| {
                VibexError::validation(
                    "session_clone_target_workspace_empty",
                    "targetWorkspaceRoot or targetWorkspaceId is required",
                )
            })?
        };

        if !ctx.principal.allows_workspace(&target_workspace_root) {
            return Err(VibexError::permission(
                "operator_workspace_denied",
                format!(
                    "principal is not authorized for target workspace `{target_workspace_root}`"
                ),
            ));
        }

        let workspace_mode = request
            .target_workspace_mode
            .unwrap_or(WorkspaceMode::CurrentCheckout);
        let mut imported_sessions = Vec::new();
        let mut target_project_id = None;
        let mut target_workspace_id = None;

        for chunk in session_ids.chunks(MAX_CLONE_SESSIONS_PER_BUNDLE) {
            let bundle = self
                .manager
                .export_session_clone_bundle(SessionCloneExportRequest {
                    session_ids: chunk.to_vec(),
                    include_native_artifacts: request.include_native_artifacts,
                    max_inline_artifact_bytes: None,
                })
                .await?;
            let entries: Vec<ImportCloneSessionEntry> = bundle
                .sessions
                .into_iter()
                .map(|session| {
                    let mapped_runtime_selection = session.runtime_selection.clone();
                    ImportCloneSessionEntry {
                        session,
                        mapped_runtime_selection,
                    }
                })
                .collect();
            let result = self
                .manager
                .import_session_clone_bundle(SessionCloneImportRequest {
                    source_workspace_root: bundle.source_workspace_root,
                    target_workspace_root: target_workspace_root.clone(),
                    workspace_mode,
                    sessions: entries,
                    root_map: None,
                    rewrite_prose: false,
                })
                .await?;
            target_project_id = Some(result.target_project_id);
            target_workspace_id = Some(result.target_workspace_id);
            imported_sessions.extend(result.imported_sessions);
        }

        Ok(serde_json::json!({
            "scope": request.scope,
            "targetInstanceId": "local",
            "targetProjectId": target_project_id,
            "targetWorkspaceId": target_workspace_id,
            "targetWorkspaceRoot": target_workspace_root,
            "clonedCount": imported_sessions.len(),
            "importedSessions": imported_sessions,
        }))
    }

    async fn export_session_clone_bundle(
        &self,
        request: SessionCloneExportRequest,
    ) -> VibexResult<SessionCloneBundle> {
        self.manager.export_session_clone_bundle(request).await
    }

    async fn import_session_clone_bundle(
        &self,
        _ctx: &OperatorCallContext,
        request: SessionCloneImportRequest,
    ) -> VibexResult<SessionCloneImportResult> {
        self.manager.import_session_clone_bundle(request).await
    }

    async fn transfer_session_clone_artifact(
        &self,
        _ctx: &OperatorCallContext,
        request: OperatorTransferSessionCloneArtifactToolRequest,
    ) -> VibexResult<serde_json::Value> {
        match request.action {
            OperatorSessionCloneArtifactAction::DownloadChunk => {
                let response = self
                    .manager
                    .download_session_clone_artifact_chunk(
                        SessionCloneDownloadArtifactChunkRequest {
                            transfer_id: request.transfer_id,
                            chunk_index: request.chunk_index,
                        },
                    )
                    .await?;
                serde_json::to_value(response).map_err(|error| {
                    VibexError::storage(
                        "session_clone_artifact_serialize_failed",
                        format!("failed to serialize downloaded chunk: {error}"),
                    )
                })
            }
            OperatorSessionCloneArtifactAction::UploadChunk => {
                let total_chunks = request.total_chunks.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "totalChunks is required for upload_chunk",
                    )
                })?;
                let data_base64 = request.data_base64.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "dataBase64 is required for upload_chunk",
                    )
                })?;
                let response = self
                    .manager
                    .upload_session_clone_artifact_chunk(SessionCloneUploadArtifactChunkRequest {
                        transfer_id: request.transfer_id,
                        chunk_index: request.chunk_index,
                        total_chunks,
                        data_base64,
                    })
                    .await?;
                serde_json::to_value(response).map_err(|error| {
                    VibexError::storage(
                        "session_clone_artifact_serialize_failed",
                        format!("failed to serialize upload chunk response: {error}"),
                    )
                })
            }
        }
    }

    async fn list_terminals(
        &self,
        workspace_id: WorkspaceId,
    ) -> VibexResult<Vec<vibex_core::TerminalSession>> {
        self.runtime()?.list_terminals(&workspace_id)
    }

    async fn read_terminal_output(
        &self,
        terminal_id: vibex_core::TerminalId,
    ) -> VibexResult<vibex_core::TerminalSnapshot> {
        self.runtime()?.terminals().manager().snapshot(&terminal_id)
    }

    async fn create_terminal(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::TerminalCreateRequest,
    ) -> VibexResult<vibex_core::TerminalSession> {
        let (_, workspace) = self.workspace.get(&request.workspace_id)?;
        self.runtime()?
            .create_terminal(workspace.root_path, request)
    }

    async fn send_terminal_input(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::TerminalWriteRequest,
    ) -> VibexResult<()> {
        self.runtime()?.terminals().manager().write(&request)
    }

    async fn resize_terminal(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::TerminalResizeRequest,
    ) -> VibexResult<vibex_core::TerminalSession> {
        self.runtime()?.terminals().manager().resize(&request)
    }

    async fn close_terminal(
        &self,
        _ctx: &OperatorCallContext,
        terminal_id: vibex_core::TerminalId,
    ) -> VibexResult<vibex_core::TerminalSession> {
        self.runtime()?.kill_terminal(&terminal_id)
    }

    async fn restart_terminal(
        &self,
        _ctx: &OperatorCallContext,
        terminal_id: vibex_core::TerminalId,
        shell: Option<String>,
    ) -> VibexResult<vibex_core::TerminalSession> {
        let runtime = self.runtime()?;
        let target_shell = match shell
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(explicit) => explicit.to_string(),
            None => {
                runtime
                    .terminals()
                    .manager()
                    .snapshot(&terminal_id)?
                    .session
                    .shell
            }
        };
        runtime.switch_terminal_shell(&vibex_core::TerminalSwitchShellRequest {
            terminal_id,
            shell: target_shell,
        })
    }

    async fn list_im_channels(
        &self,
        request: vibex_core::OperatorListImChannelsToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let im = self.runtime()?.im_channels();
        let channels = im.list_channels().await?;
        if !request.include_details {
            return Ok(serde_json::json!({ "channels": channels }));
        }
        let mut details = Vec::with_capacity(channels.len());
        for channel in &channels {
            let principals = im.list_principals(&channel.channel_id).await?;
            let bindings = im.list_bindings(&channel.channel_id).await?;
            details.push(serde_json::json!({
                "channel": channel,
                "principals": principals,
                "bindings": bindings,
            }));
        }
        Ok(serde_json::json!({
            "channels": channels,
            "details": details,
        }))
    }

    async fn create_im_channel(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorCreateImChannelToolRequest,
    ) -> VibexResult<vibex_core::ImChannelSummary> {
        let im = self.runtime()?.im_channels();
        let mut summary = im.create_channel(request.draft).await?;
        let mut secrets_updated = false;
        if let Some(token) = request.bot_token.as_deref()
            && !token.trim().is_empty()
        {
            im.set_bot_token(&summary.channel_id, token).await?;
            secrets_updated = true;
        }
        if let Some(secret) = request.app_secret.as_deref()
            && !secret.trim().is_empty()
        {
            im.set_app_secret(&summary.channel_id, secret).await?;
            secrets_updated = true;
        }
        if let Some(enabled) = request.enabled {
            summary = im.set_channel_enabled(&summary.channel_id, enabled).await?;
        } else if secrets_updated
            && let Some(refreshed) = im
                .list_channels()
                .await?
                .into_iter()
                .find(|c| c.channel_id == summary.channel_id)
        {
            summary = refreshed;
        }
        Ok(summary)
    }

    async fn update_im_channel(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorUpdateImChannelToolRequest,
    ) -> VibexResult<vibex_core::ImChannelSummary> {
        let im = self.runtime()?.im_channels();
        let channel_id = request.channel_id;
        let mut latest: Option<vibex_core::ImChannelSummary> = None;

        if let Some(token) = request.bot_token.as_deref() {
            im.set_bot_token(&channel_id, token).await?;
        }
        if let Some(secret) = request.app_secret.as_deref() {
            im.set_app_secret(&channel_id, secret).await?;
        }
        if request.clear_default_session {
            latest = Some(im.set_default_session(&channel_id, None).await?);
        } else if let Some(defaults) = request.default_session {
            latest = Some(im.set_default_session(&channel_id, Some(defaults)).await?);
        }
        if let Some(event_filter) = request.event_filter {
            latest = Some(im.set_event_filter(&channel_id, event_filter).await?);
        }
        if request.clear_locale {
            latest = Some(im.set_channel_locale(&channel_id, None).await?);
        } else if let Some(locale) = request.locale {
            latest = Some(im.set_channel_locale(&channel_id, Some(locale)).await?);
        }
        if let Some(enabled) = request.enabled {
            latest = Some(im.set_channel_enabled(&channel_id, enabled).await?);
        }

        if let Some(summary) = latest {
            Ok(summary)
        } else {
            im.list_channels()
                .await?
                .into_iter()
                .find(|c| c.channel_id == channel_id)
                .ok_or_else(|| {
                    VibexError::validation("im_channel_not_found", "IM channel was not found")
                })
        }
    }

    async fn delete_im_channel(
        &self,
        _ctx: &OperatorCallContext,
        channel_id: vibex_core::ImChannelId,
    ) -> VibexResult<()> {
        self.runtime()?
            .im_channels()
            .delete_channel(&channel_id)
            .await
    }

    async fn test_im_channel(
        &self,
        channel_id: vibex_core::ImChannelId,
    ) -> VibexResult<vibex_core::ImChannelTestReport> {
        self.runtime()?
            .im_channels()
            .test_channel(&channel_id)
            .await
    }

    async fn manage_im_pairing(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorManageImPairingToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let im = self.runtime()?.im_channels();
        match request.action {
            vibex_core::OperatorImPairingAction::CreatePairingCode => {
                let channel_id = request.channel_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`channelId` is required for action `create_pairing_code`",
                    )
                })?;
                let code = im
                    .create_pairing_code(vibex_core::ImPairingRequest {
                        channel_id,
                        ttl_ms: request.ttl_ms,
                        scope: request.scope.unwrap_or_default(),
                        target_chat_id: request.target_chat_id,
                    })
                    .await?;
                serde_json::to_value(code).map_err(|e| {
                    VibexError::process(
                        "im_pairing_serialize_failed",
                        format!("failed to serialize IM pairing code: {e}"),
                    )
                })
            }
            vibex_core::OperatorImPairingAction::ListPrincipals => {
                let channel_id = request.channel_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`channelId` is required for action `list_principals`",
                    )
                })?;
                let principals = im.list_principals(&channel_id).await?;
                Ok(serde_json::json!({
                    "channelId": channel_id,
                    "principals": principals,
                }))
            }
            vibex_core::OperatorImPairingAction::RevokePrincipal => {
                let principal_id = request.principal_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`principalId` is required for action `revoke_principal`",
                    )
                })?;
                im.revoke_principal(&principal_id).await?;
                Ok(serde_json::json!({
                    "revoked": true,
                    "principalId": principal_id,
                }))
            }
            vibex_core::OperatorImPairingAction::ListBindings => {
                let channel_id = request.channel_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`channelId` is required for action `list_bindings`",
                    )
                })?;
                let bindings = im.list_bindings(&channel_id).await?;
                Ok(serde_json::json!({
                    "channelId": channel_id,
                    "bindings": bindings,
                }))
            }
            vibex_core::OperatorImPairingAction::RevokeBinding => {
                let binding_id = request.binding_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`bindingId` is required for action `revoke_binding`",
                    )
                })?;
                im.revoke_binding(&binding_id).await?;
                Ok(serde_json::json!({
                    "revoked": true,
                    "bindingId": binding_id,
                }))
            }
        }
    }

    async fn remote_pairing_status(
        &self,
        request: vibex_core::OperatorRemotePairingStatusToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let runtime = self.runtime()?;
        let remote = runtime.remote();
        let connectivity = runtime.remote_connectivity();
        let snapshot = connectivity.snapshot().await;
        let publications = connectivity.pairing_publications().await;
        let active_lan_window = connectivity.active_lan_pairing_window()?;
        let runtime_display_name = remote.runtime_display_name()?;
        let connected_device_ids = remote.connected_device_ids();
        let offer_status = match request.offer_id {
            Some(ref offer_id) => Some(connectivity.pairing_offer_status(offer_id)?),
            None => None,
        };
        let audit = if request.include_audit {
            Some(remote.list_audit(vibex_core::RemoteAuditListRequest {
                device_id: None,
                limit: Some(request.audit_limit.unwrap_or(50).min(500)),
            })?)
        } else {
            None
        };
        Ok(serde_json::json!({
            "runtimeDisplayName": runtime_display_name,
            "connectedDeviceIds": connected_device_ids,
            "connectivity": snapshot,
            "publications": publications,
            "activeLanWindow": active_lan_window,
            "offerStatus": offer_status,
            "audit": audit,
        }))
    }

    async fn manage_remote_pairing(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorManageRemotePairingToolRequest,
    ) -> VibexResult<serde_json::Value> {
        const DEFAULT_PAIRING_TTL_MS: u32 = 10 * 60 * 1000;
        let runtime = self.runtime()?;
        let remote = runtime.remote();
        let connectivity = runtime.remote_connectivity();
        let map_method = |m: vibex_core::OperatorRemoteConnectivityMethod| match m {
            vibex_core::OperatorRemoteConnectivityMethod::TailscaleServe => {
                crate::RemoteConnectivityMethod::TailscaleServe
            }
            vibex_core::OperatorRemoteConnectivityMethod::Direct => {
                crate::RemoteConnectivityMethod::Direct
            }
            vibex_core::OperatorRemoteConnectivityMethod::SelfHostedRelay => {
                crate::RemoteConnectivityMethod::SelfHostedRelay
            }
        };

        let result = match request.action {
            vibex_core::OperatorRemotePairingAction::CreatePairingCode => {
                let response =
                    remote.create_pairing_code(vibex_core::RemoteCreatePairingCodeRequest {
                        permission_level: request
                            .permission_level
                            .unwrap_or(vibex_core::RemoteDevicePermissionLevel::FullControl),
                        ttl_ms: request.ttl_ms,
                    })?;
                serde_json::to_value(response)
            }
            vibex_core::OperatorRemotePairingAction::CreatePairingOffer => {
                let response = connectivity.create_pairing_offer(
                    request
                        .permission_level
                        .unwrap_or(vibex_core::RemoteDevicePermissionLevel::FullControl),
                    request.ttl_ms.unwrap_or(DEFAULT_PAIRING_TTL_MS),
                )?;
                serde_json::to_value(response)
            }
            vibex_core::OperatorRemotePairingAction::CancelPairingOffer => {
                let offer_id = request.offer_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`offerId` is required for action `cancel_pairing_offer`",
                    )
                })?;
                let summary = connectivity.cancel_pairing_offer(offer_id)?;
                serde_json::to_value(summary)
            }
            vibex_core::OperatorRemotePairingAction::StartLanPairing => {
                let permission_level = request
                    .permission_level
                    .unwrap_or(vibex_core::RemoteDevicePermissionLevel::FullControl);
                let ttl_ms = request.ttl_ms.unwrap_or(DEFAULT_PAIRING_TTL_MS);
                let window = if request.zero_config.unwrap_or(true) {
                    connectivity
                        .start_zero_config_lan_pairing(permission_level, ttl_ms)
                        .await?
                } else {
                    connectivity
                        .start_lan_pairing_window(permission_level, ttl_ms)
                        .await?
                };
                serde_json::to_value(window)
            }
            vibex_core::OperatorRemotePairingAction::DecideLanPairing => {
                let request_id = request.request_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`requestId` is required for action `decide_lan_pairing`",
                    )
                })?;
                let approve = request.approve.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`approve` is required for action `decide_lan_pairing`",
                    )
                })?;
                let window = connectivity.decide_active_lan_pairing(&request_id, approve)?;
                serde_json::to_value(window)
            }
            vibex_core::OperatorRemotePairingAction::CancelLanPairing => {
                connectivity.cancel_active_lan_pairing().await?;
                Ok(serde_json::json!({ "cancelled": true }))
            }
            vibex_core::OperatorRemotePairingAction::EnableDirect => {
                let origin = request.origin.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`origin` is required for action `enable_direct`",
                    )
                })?;
                let snapshot = connectivity.enable_direct(origin).await?;
                serde_json::to_value(snapshot)
            }
            vibex_core::OperatorRemotePairingAction::EnableRelay => {
                let origin = request.origin.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`origin` is required for action `enable_relay`",
                    )
                })?;
                let snapshot = connectivity.enable_relay(origin).await?;
                serde_json::to_value(snapshot)
            }
            vibex_core::OperatorRemotePairingAction::EnableTailscale => {
                let snapshot = connectivity
                    .enable_tailscale(request.confirmed_port)
                    .await?;
                serde_json::to_value(snapshot)
            }
            vibex_core::OperatorRemotePairingAction::DisableMethod => {
                let method = request.method.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`method` is required for action `disable_method`",
                    )
                })?;
                let snapshot = connectivity.disable_method(map_method(method)).await?;
                serde_json::to_value(snapshot)
            }
            vibex_core::OperatorRemotePairingAction::RepairMethod => {
                let method = request.method.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`method` is required for action `repair_method`",
                    )
                })?;
                let snapshot = connectivity.repair_method(map_method(method)).await?;
                serde_json::to_value(snapshot)
            }
            vibex_core::OperatorRemotePairingAction::DisableAll => {
                let snapshot = connectivity.disable_all().await?;
                serde_json::to_value(snapshot)
            }
            vibex_core::OperatorRemotePairingAction::SetLocalClientsEnabled => {
                let enabled = request.enabled.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`enabled` is required for action `set_local_clients_enabled`",
                    )
                })?;
                let snapshot = connectivity.set_local_clients_enabled(enabled).await?;
                serde_json::to_value(snapshot)
            }
            vibex_core::OperatorRemotePairingAction::RenameRuntime => {
                let display_name = request.display_name.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`displayName` is required for action `rename_runtime`",
                    )
                })?;
                let updated = remote.rename_runtime(&display_name)?;
                Ok(serde_json::json!({ "runtimeDisplayName": updated }))
            }
        };

        result.map_err(|e| {
            VibexError::process(
                "remote_pairing_serialize_failed",
                format!("failed to serialize remote pairing response: {e}"),
            )
        })
    }

    async fn list_paired_devices(
        &self,
        request: vibex_core::OperatorListPairedDevicesToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let remote = self.runtime()?.remote();
        let mut devices = remote.list_devices()?;
        if let Some(status) = request.status {
            devices.retain(|d| d.status == status);
        }
        let connected_device_ids = remote.connected_device_ids();
        let runtime_display_name = remote.runtime_display_name()?;
        let audit = if request.include_audit {
            Some(remote.list_audit(vibex_core::RemoteAuditListRequest {
                device_id: None,
                limit: Some(request.audit_limit.unwrap_or(50).min(500)),
            })?)
        } else {
            None
        };
        Ok(serde_json::json!({
            "runtimeDisplayName": runtime_display_name,
            "connectedDeviceIds": connected_device_ids,
            "devices": devices,
            "audit": audit,
        }))
    }

    async fn manage_paired_device(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorManagePairedDeviceToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let remote = self.runtime()?.remote();
        let detail = match request.action {
            vibex_core::OperatorPairedDeviceAction::Rename => {
                let display_name = request.display_name.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`displayName` is required for action `rename`",
                    )
                })?;
                remote.rename_device(vibex_core::RemoteRenameDeviceRequest {
                    device_id: request.device_id,
                    display_name,
                })?
            }
            vibex_core::OperatorPairedDeviceAction::Revoke => {
                remote.revoke_device(vibex_core::RemoteRevokeDeviceRequest {
                    device_id: request.device_id,
                    reason: request.reason,
                })?
            }
            vibex_core::OperatorPairedDeviceAction::Restore => {
                remote.restore_device(vibex_core::RemoteRestoreDeviceRequest {
                    device_id: request.device_id,
                    reason: request.reason,
                })?
            }
            vibex_core::OperatorPairedDeviceAction::Delete => {
                remote.delete_device(vibex_core::RemoteDeleteDeviceRequest {
                    device_id: request.device_id,
                    reason: request.reason,
                })?
            }
        };
        serde_json::to_value(detail).map_err(|e| {
            VibexError::process(
                "paired_device_serialize_failed",
                format!("failed to serialize paired device detail: {e}"),
            )
        })
    }

    async fn list_worktrees(&self, workspace_id: WorkspaceId) -> VibexResult<serde_json::Value> {
        let git = self.runtime()?.git();
        let list = git.worktree_list(&workspace_id)?;
        let eligibility = git.project_git_eligibility(&workspace_id)?;
        Ok(serde_json::json!({
            "eligibility": eligibility,
            "worktrees": list,
        }))
    }

    async fn worktree_snapshot(
        &self,
        workspace_id: WorkspaceId,
        include_readiness: bool,
    ) -> VibexResult<serde_json::Value> {
        let git = self.runtime()?.git();
        let snapshot = git.worktree_snapshot(&workspace_id)?;
        let readiness = if include_readiness {
            git.worktree_readiness(&workspace_id)?
        } else {
            None
        };
        Ok(serde_json::json!({
            "snapshot": snapshot,
            "readiness": readiness,
        }))
    }

    async fn create_worktree(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::GitWorktreeCreateRequest,
    ) -> VibexResult<vibex_core::GitWorktreeCreateResult> {
        self.runtime()?.git().worktree_create(&request)
    }

    async fn manage_worktree(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorManageWorktreeToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let git = self.runtime()?.git();
        let result = match request.action {
            vibex_core::OperatorWorktreeAction::RenameBranch => {
                let new_branch = request.new_branch.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`newBranch` is required for action `rename_branch`",
                    )
                })?;
                git.worktree_rename_branch(&request.workspace_id, &new_branch)?;
                Ok(serde_json::json!({
                    "renamed": true,
                    "workspaceId": request.workspace_id,
                    "newBranch": new_branch,
                }))
            }
            vibex_core::OperatorWorktreeAction::SetReadiness => {
                let readiness = request.readiness.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`readiness` is required for action `set_readiness`",
                    )
                })?;
                serde_json::to_value(git.worktree_set_readiness(&readiness)?)
            }
            vibex_core::OperatorWorktreeAction::MergePreflight => {
                let merge = request.merge.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`merge` is required for action `merge_preflight`",
                    )
                })?;
                serde_json::to_value(git.worktree_merge_preflight(&merge)?)
            }
            vibex_core::OperatorWorktreeAction::MergePlan => {
                let merge = request.merge.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`merge` is required for action `merge_plan`",
                    )
                })?;
                serde_json::to_value(git.worktree_merge_plan(&merge)?)
            }
            vibex_core::OperatorWorktreeAction::Merge => {
                let merge = request.merge.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`merge` is required for action `merge`",
                    )
                })?;
                serde_json::to_value(git.worktree_merge(&merge)?)
            }
            vibex_core::OperatorWorktreeAction::ResolveConflict => {
                let resolve = request.resolve_conflict.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`resolveConflict` is required for action `resolve_conflict`",
                    )
                })?;
                serde_json::to_value(git.worktree_resolve_conflict(&resolve)?)
            }
            vibex_core::OperatorWorktreeAction::StageConflicts => {
                let stage = request.stage_conflicts.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`stageConflicts` is required for action `stage_conflicts`",
                    )
                })?;
                serde_json::to_value(git.worktree_stage_conflicts(&stage)?)
            }
            vibex_core::OperatorWorktreeAction::ContinueMerge => {
                let op = request.operation.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`operation` is required for action `continue_merge`",
                    )
                })?;
                serde_json::to_value(git.worktree_continue_merge(&op)?)
            }
            vibex_core::OperatorWorktreeAction::AbortMerge => {
                let op = request.operation.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`operation` is required for action `abort_merge`",
                    )
                })?;
                serde_json::to_value(git.worktree_abort_merge(&op)?)
            }
            vibex_core::OperatorWorktreeAction::ArchivePreflight => {
                let archive = request.archive.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`archive` is required for action `archive_preflight`",
                    )
                })?;
                serde_json::to_value(git.worktree_archive_preflight(&archive)?)
            }
            vibex_core::OperatorWorktreeAction::Archive => {
                let archive = request.archive.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`archive` is required for action `archive`",
                    )
                })?;
                serde_json::to_value(git.worktree_archive(&archive)?)
            }
            vibex_core::OperatorWorktreeAction::RestorePreflight => {
                let restore = request.restore.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`restore` is required for action `restore_preflight`",
                    )
                })?;
                serde_json::to_value(git.worktree_restore_preflight(&restore)?)
            }
            vibex_core::OperatorWorktreeAction::Restore => {
                let restore = request.restore.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`restore` is required for action `restore`",
                    )
                })?;
                serde_json::to_value(git.worktree_restore(&restore)?)
            }
            vibex_core::OperatorWorktreeAction::DiscardPreflight => {
                let discard = request.discard.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`discard` is required for action `discard_preflight`",
                    )
                })?;
                serde_json::to_value(git.worktree_discard_preflight(&discard)?)
            }
            vibex_core::OperatorWorktreeAction::Discard => {
                let discard = request.discard.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`discard` is required for action `discard`",
                    )
                })?;
                serde_json::to_value(git.worktree_discard(&discard)?)
            }
        };
        result.map_err(|e| {
            VibexError::process(
                "worktree_serialize_failed",
                format!("failed to serialize worktree result: {e}"),
            )
        })
    }

    async fn open_project(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OpenWorkspaceRequest,
    ) -> VibexResult<(vibex_core::ProjectRecord, vibex_core::WorkspaceRecord)> {
        self.workspace.open(&request)
    }

    async fn delete_project(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorDeleteProjectToolRequest,
    ) -> VibexResult<serde_json::Value> {
        match (request.project_id, request.workspace_id) {
            (Some(project_id), None) => {
                self.workspace.delete_project(&project_id)?;
                Ok(serde_json::json!({
                    "deleted": true,
                    "projectId": project_id,
                }))
            }
            (None, Some(workspace_id)) => {
                self.workspace.delete_workspace(&workspace_id)?;
                Ok(serde_json::json!({
                    "deleted": true,
                    "workspaceId": workspace_id,
                }))
            }
            _ => Err(VibexError::validation(
                "operator_invalid_arguments",
                "provide exactly one of `projectId` or `workspaceId`",
            )),
        }
    }

    async fn list_mcp_servers(&self) -> VibexResult<Vec<vibex_core::McpServer>> {
        self.runtime()?.providers().management().list_mcp_servers()
    }

    async fn list_skills(&self) -> VibexResult<Vec<vibex_core::Skill>> {
        self.runtime()?.providers().management().list_skills()
    }

    async fn list_prompts(&self) -> VibexResult<Vec<vibex_core::Prompt>> {
        self.runtime()?.providers().management().list_prompts()
    }

    async fn manage_mcp_server(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorManageMcpServerToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let mgmt = self.runtime()?.providers().management();
        match request.action {
            vibex_core::OperatorMcpServerAction::Create => {
                let create = request.create.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`create` payload is required for action `create`",
                    )
                })?;
                let server = mgmt.create_mcp_server(create)?;
                serialize_operator_value(server)
            }
            vibex_core::OperatorMcpServerAction::Update => {
                let update = request.update.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`update` payload is required for action `update`",
                    )
                })?;
                let server = mgmt.update_mcp_server(update)?;
                serialize_operator_value(server)
            }
            vibex_core::OperatorMcpServerAction::Delete => {
                let mcp_server_id = request.mcp_server_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`mcpServerId` is required for action `delete`",
                    )
                })?;
                mgmt.delete_mcp_server(vibex_core::McpServerDeleteRequest {
                    mcp_server_id: mcp_server_id.clone(),
                })?;
                Ok(serde_json::json!({
                    "deleted": true,
                    "mcpServerId": mcp_server_id,
                }))
            }
            vibex_core::OperatorMcpServerAction::SetAgentMatrix => {
                let mcp_server_id = request.mcp_server_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`mcpServerId` is required for action `set_agent_matrix`",
                    )
                })?;
                let agent_matrix = request.agent_matrix.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`agentMatrix` is required for action `set_agent_matrix`",
                    )
                })?;
                let server =
                    mgmt.set_mcp_server_agent_matrix(vibex_core::McpServerSetAgentMatrixRequest {
                        mcp_server_id,
                        agent_matrix,
                    })?;
                serialize_operator_value(server)
            }
            vibex_core::OperatorMcpServerAction::Validate => {
                let validate = request
                    .validate
                    .unwrap_or(vibex_core::McpServerValidateRequest {
                        mcp_server_id: request.mcp_server_id,
                        candidate: None,
                    });
                let result = mgmt.validate_mcp_server(validate)?;
                serialize_operator_value(result)
            }
            vibex_core::OperatorMcpServerAction::Discover => {
                let result = mgmt.discover_mcp_sources(vibex_core::McpServerDiscoverRequest {
                    source_agent_id: request.source_agent_id,
                })?;
                serialize_operator_value(result)
            }
            vibex_core::OperatorMcpServerAction::Import => {
                let import = request.import.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`import` payload is required for action `import`",
                    )
                })?;
                let result = mgmt.import_mcp_servers(import)?;
                serialize_operator_value(result)
            }
        }
    }

    async fn manage_skill(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorManageSkillToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let mgmt = self.runtime()?.providers().management();
        match request.action {
            vibex_core::OperatorSkillAction::Create => {
                let create = request.create.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`create` payload is required for action `create`",
                    )
                })?;
                let skill = mgmt.create_skill(create)?;
                serialize_operator_value(skill)
            }
            vibex_core::OperatorSkillAction::Update => {
                let update = request.update.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`update` payload is required for action `update`",
                    )
                })?;
                let skill = mgmt.update_skill(update)?;
                serialize_operator_value(skill)
            }
            vibex_core::OperatorSkillAction::Delete => {
                let skill_id = request.skill_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`skillId` is required for action `delete`",
                    )
                })?;
                mgmt.delete_skill(vibex_core::SkillDeleteRequest {
                    skill_id: skill_id.clone(),
                })?;
                Ok(serde_json::json!({
                    "deleted": true,
                    "skillId": skill_id,
                }))
            }
            vibex_core::OperatorSkillAction::SetAgentMatrix => {
                let skill_id = request.skill_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`skillId` is required for action `set_agent_matrix`",
                    )
                })?;
                let agent_matrix = request.agent_matrix.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`agentMatrix` is required for action `set_agent_matrix`",
                    )
                })?;
                let skill =
                    mgmt.set_skill_agent_matrix(vibex_core::SkillSetAgentMatrixRequest {
                        skill_id,
                        agent_matrix,
                    })?;
                serialize_operator_value(skill)
            }
            vibex_core::OperatorSkillAction::Validate => {
                let validate = request
                    .validate
                    .unwrap_or(vibex_core::SkillValidateRequest {
                        skill_id: request.skill_id,
                        candidate: None,
                    });
                let result = mgmt.validate_skill(validate)?;
                serialize_operator_value(result)
            }
            vibex_core::OperatorSkillAction::Discover => {
                let result = mgmt.discover_skill_sources(vibex_core::SkillDiscoverRequest {
                    source_agent_id: request.source_agent_id,
                    workspace_id: request.workspace_id,
                })?;
                serialize_operator_value(result)
            }
            vibex_core::OperatorSkillAction::Import => {
                let import = request.import.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`import` payload is required for action `import`",
                    )
                })?;
                let result = mgmt.import_skills(import)?;
                serialize_operator_value(result)
            }
        }
    }

    async fn manage_prompt(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorManagePromptToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let mgmt = self.runtime()?.providers().management();
        match request.action {
            vibex_core::OperatorPromptAction::Create => {
                let create = request.create.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`create` payload is required for action `create`",
                    )
                })?;
                let prompt = mgmt.create_prompt(create)?;
                serialize_operator_value(prompt)
            }
            vibex_core::OperatorPromptAction::Update => {
                let update = request.update.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`update` payload is required for action `update`",
                    )
                })?;
                let prompt = mgmt.update_prompt(update)?;
                serialize_operator_value(prompt)
            }
            vibex_core::OperatorPromptAction::Delete => {
                let prompt_id = request.prompt_id.ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "`promptId` is required for action `delete`",
                    )
                })?;
                mgmt.delete_prompt(vibex_core::PromptDeleteRequest {
                    prompt_id: prompt_id.clone(),
                })?;
                Ok(serde_json::json!({
                    "deleted": true,
                    "promptId": prompt_id,
                }))
            }
            vibex_core::OperatorPromptAction::Validate => {
                let validate = request
                    .validate
                    .unwrap_or(vibex_core::PromptValidateRequest {
                        prompt_id: request.prompt_id,
                        candidate: None,
                    });
                let result = mgmt.validate_prompt(validate)?;
                serialize_operator_value(result)
            }
        }
    }

    async fn get_agent_quota(
        &self,
        agent_id: AgentId,
        force_refresh: bool,
    ) -> VibexResult<vibex_core::AgentSubscriptionQuota> {
        Ok(self
            .runtime()?
            .agent_quota()
            .get_agent_quota(&agent_id, force_refresh)
            .await)
    }

    async fn list_all_agent_quotas(
        &self,
        force_refresh: bool,
    ) -> VibexResult<vibex_core::AgentSubscriptionQuotaList> {
        Ok(self
            .runtime()?
            .agent_quota()
            .list_all_quotas(force_refresh)
            .await)
    }

    async fn manage_app_update(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorManageAppUpdateToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let runtime = self.runtime()?;
        let service = runtime.app_update();
        match request.action {
            vibex_core::OperatorAppUpdateAction::Snapshot => {
                let snapshot = service.snapshot();
                Ok(app_update_snapshot_json(&service, &snapshot))
            }
            vibex_core::OperatorAppUpdateAction::Check => {
                let snapshot = service
                    .check(vibex_app_update::CheckReason::Manual)
                    .await
                    .map_err(map_app_update_error)?;
                Ok(app_update_snapshot_json(&service, &snapshot))
            }
            vibex_core::OperatorAppUpdateAction::Download => {
                let snapshot = service.download().await.map_err(map_app_update_error)?;
                Ok(app_update_snapshot_json(&service, &snapshot))
            }
            vibex_core::OperatorAppUpdateAction::Install => {
                let snapshot = service.install().await.map_err(map_app_update_error)?;
                Ok(app_update_snapshot_json(&service, &snapshot))
            }
            vibex_core::OperatorAppUpdateAction::Restart => {
                service.restart().map_err(map_app_update_error)?;
                let snapshot = app_update_snapshot_json(&service, &service.snapshot());
                schedule_delayed_runtime_shutdown(Arc::clone(&runtime));
                Ok(serde_json::json!({
                    "restarting": true,
                    "mode": "update_restart",
                    "snapshot": snapshot,
                }))
            }
            vibex_core::OperatorAppUpdateAction::RestartRuntime => {
                spawn_runtime_relaunch_helper()?;
                schedule_delayed_runtime_shutdown(Arc::clone(&runtime));
                Ok(serde_json::json!({
                    "restarting": true,
                    "mode": "runtime_restart",
                    "pid": std::process::id(),
                }))
            }
        }
    }

    async fn get_preferences(
        &self,
        request: vibex_core::OperatorGetPreferencesToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let runtime = self.runtime()?;
        let store = vibex_desktop_model::UiStateStore::new(runtime.ui_state_path());
        let loaded = store.load_read_only().map_err(|error| {
            VibexError::storage(
                "operator_ui_state_read_failed",
                format!("failed to read preferences: {}", error.stable_code()),
            )
        })?;
        preferences_snapshot_json(&runtime, &loaded.state, request.section)
    }

    async fn update_preferences(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorUpdatePreferencesToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let runtime = self.runtime()?;
        let store = vibex_desktop_model::UiStateStore::new(runtime.ui_state_path());
        let mut loaded = store
            .load_or_default(unix_timestamp_ms())
            .map_err(|error| {
                VibexError::storage(
                    "operator_ui_state_read_failed",
                    format!("failed to load preferences: {}", error.stable_code()),
                )
            })?;

        if let Some(patch) = request.desktop_behavior {
            loaded.state.desktop_behavior =
                merge_json_patch(&loaded.state.desktop_behavior, patch, "desktopBehavior")?;
        }
        if let Some(patch) = request.session {
            loaded.state.session = merge_json_patch(&loaded.state.session, patch, "session")?;
            runtime.set_timeline_display_settings(timeline_display_from_session_ui(
                &loaded.state.session,
            ));
        }
        if let Some(timeline_display) = request.timeline_display {
            runtime.set_timeline_display_settings(timeline_display);
            apply_timeline_display_to_session_ui(&mut loaded.state.session, timeline_display);
        }
        if let Some(patch) = request.composer {
            loaded.state.composer = merge_json_patch(&loaded.state.composer, patch, "composer")?;
        }
        if let Some(enabled) = request.message_reactions_enabled {
            loaded.state.message_reactions.enabled = enabled;
        }
        if let Some(patch) = request.terminal_preferences {
            loaded.state.terminal_preferences = merge_json_patch(
                &loaded.state.terminal_preferences,
                patch,
                "terminalPreferences",
            )?;
        }
        if let Some(patch) = request.developer {
            loaded.state.developer = merge_json_patch(&loaded.state.developer, patch, "developer")?;
        }

        let mut proxy_test_result = None;
        if let Some(patch) = request.network_proxy {
            let merged: vibex_desktop_model::NetworkProxyUiState =
                merge_json_patch(&loaded.state.network_proxy, patch, "networkProxy")?;
            let configured = crate::network_proxy::configure(&merged)
                .map_err(|message| VibexError::validation("operator_invalid_arguments", message))?;
            loaded.state.network_proxy = configured;
            if request.test_network_proxy {
                let test_outcome =
                    crate::network_proxy::test_connection(&loaded.state.network_proxy).await;
                proxy_test_result = Some(match test_outcome {
                    Ok(latency) => serde_json::json!({
                        "ok": true,
                        "latencyMs": latency.as_millis() as u64,
                    }),
                    Err(error) => serde_json::json!({
                        "ok": false,
                        "error": error,
                    }),
                });
            }
        }

        store.save(&loaded.state).map_err(|error| {
            VibexError::storage(
                "operator_ui_state_save_failed",
                format!("failed to save preferences: {}", error.stable_code()),
            )
        })?;

        let preferences = preferences_snapshot_json(
            &runtime,
            &loaded.state,
            vibex_core::OperatorPreferencesSection::All,
        )?;
        Ok(serde_json::json!({
            "updated": true,
            "preferences": preferences,
            "networkProxyTest": proxy_test_result,
        }))
    }

    async fn export_diagnostics(
        &self,
        _ctx: &OperatorCallContext,
        request: vibex_core::OperatorExportDiagnosticsToolRequest,
    ) -> VibexResult<serde_json::Value> {
        let runtime = self.runtime()?;
        let diag_request = vibex_core::DiagnosticBundleRequest {
            record_limit: request.record_limit,
            include_smoke_references: request.include_smoke_references,
        };
        if request.write_to_disk {
            let destination = request
                .destination_path
                .as_deref()
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| runtime.config.home_dir.join("diagnostics.json"));
            let bundle = runtime
                .diagnostics()
                .export_to_path(diag_request, destination.as_path())?;
            let metadata = serialize_operator_value(&bundle.metadata)?;
            let bundle_json = if request.include_bundle {
                Some(serialize_operator_value(&bundle)?)
            } else {
                None
            };
            Ok(serde_json::json!({
                "destination": destination.display().to_string(),
                "writtenToDisk": true,
                "redactionVerified": true,
                "metadata": metadata,
                "bundle": bundle_json,
            }))
        } else {
            let bundle = runtime.diagnostics().export(diag_request)?;
            let metadata = serialize_operator_value(&bundle.metadata)?;
            let bundle_json = serialize_operator_value(&bundle)?;
            Ok(serde_json::json!({
                "destination": serde_json::Value::Null,
                "writtenToDisk": false,
                "redactionVerified": true,
                "metadata": metadata,
                "bundle": bundle_json,
            }))
        }
    }
}

fn map_app_update_error(error: vibex_app_update::AppUpdateError) -> VibexError {
    VibexError::process(error.code, error.message)
}

fn app_update_release_json(release: &vibex_app_update::UpdateRelease) -> serde_json::Value {
    serde_json::json!({
        "version": release.version.to_string(),
        "tag": release.tag,
        "publishedAt": release.published_at,
        "notesUrl": release.notes_url.as_str(),
        "downloadUrl": release.download_url(),
        "artifact": release.artifact,
        "notes": release.notes,
    })
}

fn app_update_snapshot_json(
    service: &vibex_app_update::AppUpdateService,
    snapshot: &vibex_app_update::UpdateSnapshot,
) -> serde_json::Value {
    let state = match &snapshot.state {
        vibex_app_update::UpdateState::Idle => serde_json::json!({ "kind": "idle" }),
        vibex_app_update::UpdateState::Checking => serde_json::json!({ "kind": "checking" }),
        vibex_app_update::UpdateState::Available { release } => serde_json::json!({
            "kind": "available",
            "release": app_update_release_json(release),
        }),
        vibex_app_update::UpdateState::Downloading {
            release,
            downloaded_bytes,
            total_bytes,
        } => serde_json::json!({
            "kind": "downloading",
            "release": app_update_release_json(release),
            "downloadedBytes": downloaded_bytes,
            "totalBytes": total_bytes,
        }),
        vibex_app_update::UpdateState::Verifying { release } => serde_json::json!({
            "kind": "verifying",
            "release": app_update_release_json(release),
        }),
        vibex_app_update::UpdateState::Staged { release, path } => serde_json::json!({
            "kind": "staged",
            "release": app_update_release_json(release),
            "path": path.display().to_string(),
        }),
        vibex_app_update::UpdateState::Installing { release } => serde_json::json!({
            "kind": "installing",
            "release": app_update_release_json(release),
        }),
        vibex_app_update::UpdateState::RestartRequired { release } => serde_json::json!({
            "kind": "restart_required",
            "release": app_update_release_json(release),
        }),
        vibex_app_update::UpdateState::Unsupported { release, reason } => serde_json::json!({
            "kind": "unsupported",
            "release": app_update_release_json(release),
            "reason": reason,
        }),
        vibex_app_update::UpdateState::Error { failure, release } => serde_json::json!({
            "kind": "error",
            "failure": failure,
            "release": release.as_ref().map(app_update_release_json),
        }),
    };
    serde_json::json!({
        "seq": snapshot.seq,
        "automaticChecksEnabled": service.automatic_checks_enabled(),
        "state": state,
        "lastSuccessfulCheckMs": snapshot.last_successful_check_ms,
        "lastAutomaticFailure": snapshot.last_automatic_failure,
        "currentNotes": snapshot.current_notes,
    })
}

fn schedule_delayed_runtime_shutdown(runtime: Arc<crate::DesktopRuntime>) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let _ = crate::DesktopRuntimeFacade::shutdown(runtime.as_ref()).await;
        std::process::exit(0);
    });
}

#[cfg(any(unix, test))]
const RELAUNCH_PARENT_EXIT_TIMEOUT_TICKS: u32 = 300;
#[cfg(any(windows, test))]
const RELAUNCH_PARENT_EXIT_TIMEOUT_MS: u32 = 30_000;

fn resolve_relaunch_executable(
    appimage_env: Option<std::ffi::OsString>,
    current_exe: PathBuf,
) -> PathBuf {
    if let Some(raw) = appimage_env
        && !raw.is_empty()
    {
        let candidate = PathBuf::from(raw);
        if candidate.is_absolute() && candidate.is_file() {
            return candidate;
        }
    }
    current_exe
}

#[cfg(any(unix, test))]
fn unix_relaunch_shell_script(max_ticks: u32) -> String {
    format!(
        r#"pid="$1"; shift; ticks=0; while kill -0 "$pid" 2>/dev/null; do ticks=$((ticks + 1)); if [ "$ticks" -ge {max_ticks} ]; then exit 1; fi; sleep 0.1; done; exec "$@""#
    )
}

#[cfg(unix)]
fn build_unix_relaunch_command(
    pid: u32,
    exe: &Path,
    args: &[std::ffi::OsString],
    max_ticks: u32,
) -> std::process::Command {
    use std::os::unix::process::CommandExt as _;

    let mut cmd = std::process::Command::new("/bin/sh");
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut cmd);
    cmd.process_group(0);
    cmd.arg("-c")
        .arg(unix_relaunch_shell_script(max_ticks))
        .arg("vibex-operator-relaunch")
        .arg(pid.to_string())
        .arg(exe)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd
}

#[cfg(any(windows, test))]
fn windows_relaunch_powershell_script(
    pid: u32,
    exe: &Path,
    args: &[std::ffi::OsString],
    timeout_ms: u32,
) -> String {
    let exe_str = exe.to_string_lossy().replace('\'', "''");
    let args_list = args
        .iter()
        .map(|a| format!("'{}'", a.to_string_lossy().replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(", ");
    if args_list.is_empty() {
        format!(
            "$proc = Get-Process -Id {pid} -ErrorAction SilentlyContinue; if ($null -ne $proc -and -not $proc.WaitForExit({timeout_ms})) {{ exit 1 }}; Start-Process -FilePath '{exe_str}'"
        )
    } else {
        format!(
            "$proc = Get-Process -Id {pid} -ErrorAction SilentlyContinue; if ($null -ne $proc -and -not $proc.WaitForExit({timeout_ms})) {{ exit 1 }}; Start-Process -FilePath '{exe_str}' -ArgumentList @({args_list})"
        )
    }
}

fn spawn_runtime_relaunch_helper() -> VibexResult<()> {
    let current_exe = std::env::current_exe().map_err(|error| {
        VibexError::process(
            "runtime_restart_exe_unavailable",
            format!("failed to resolve current executable: {error}"),
        )
    })?;
    let exe = resolve_relaunch_executable(std::env::var_os("APPIMAGE"), current_exe);
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let pid = std::process::id();

    #[cfg(unix)]
    {
        let mut cmd =
            build_unix_relaunch_command(pid, &exe, &args, RELAUNCH_PARENT_EXIT_TIMEOUT_TICKS);
        let mut child = cmd.spawn().map_err(|error| {
            VibexError::process(
                "runtime_restart_spawn_failed",
                format!("failed to spawn runtime relaunch helper: {error}"),
            )
        })?;
        let _ = std::thread::Builder::new()
            .name("vibex-relaunch-reaper".to_string())
            .spawn(move || {
                let _ = child.wait();
            });
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script =
            windows_relaunch_powershell_script(pid, &exe, &args, RELAUNCH_PARENT_EXIT_TIMEOUT_MS);
        let mut cmd = std::process::Command::new("powershell.exe");
        vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut cmd);
        let mut child = cmd
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|error| {
                VibexError::process(
                    "runtime_restart_spawn_failed",
                    format!("failed to spawn runtime relaunch helper: {error}"),
                )
            })?;
        let _ = std::thread::Builder::new()
            .name("vibex-relaunch-reaper".to_string())
            .spawn(move || {
                let _ = child.wait();
            });
    }

    Ok(())
}

fn timeline_display_from_session_ui(
    session: &vibex_desktop_model::SessionUiState,
) -> vibex_core::AgentTimelineDisplaySettings {
    vibex_core::AgentTimelineDisplaySettings {
        show_agent_generation_status: session.show_agent_generation_status,
        reasoning_display_mode: match session.reasoning_display_mode {
            vibex_desktop_model::ReasoningDisplayMode::LatestAtBottom => {
                vibex_core::AgentTimelineReasoningDisplayMode::LatestAtBottom
            }
            vibex_desktop_model::ReasoningDisplayMode::Timeline => {
                vibex_core::AgentTimelineReasoningDisplayMode::Timeline
            }
        },
        reasoning_expanded_by_default: session.reasoning_expanded_by_default,
        enhanced_command_execution_display: session.enhanced_command_execution_display,
        enhanced_file_operation_display: session.enhanced_file_operation_display,
        auto_collapse_tool_calls: session.auto_collapse_tool_calls,
    }
}

fn apply_timeline_display_to_session_ui(
    session: &mut vibex_desktop_model::SessionUiState,
    settings: vibex_core::AgentTimelineDisplaySettings,
) {
    session.show_agent_generation_status = settings.show_agent_generation_status;
    session.reasoning_display_mode = match settings.reasoning_display_mode {
        vibex_core::AgentTimelineReasoningDisplayMode::LatestAtBottom => {
            vibex_desktop_model::ReasoningDisplayMode::LatestAtBottom
        }
        vibex_core::AgentTimelineReasoningDisplayMode::Timeline => {
            vibex_desktop_model::ReasoningDisplayMode::Timeline
        }
    };
    session.reasoning_expanded_by_default = settings.reasoning_expanded_by_default;
    session.enhanced_command_execution_display = settings.enhanced_command_execution_display;
    session.enhanced_file_operation_display = settings.enhanced_file_operation_display;
    session.auto_collapse_tool_calls = settings.auto_collapse_tool_calls;
}

fn redact_proxy_url(raw: &str) -> (String, bool) {
    let trimmed = raw.trim();
    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let Ok(mut parsed) = url::Url::parse(&candidate) else {
        return (trimmed.to_string(), false);
    };
    let has_credentials = !parsed.username().is_empty() || parsed.password().is_some();
    if has_credentials {
        let _ = parsed.set_username("");
        let _ = parsed.set_password(None);
        (parsed.to_string(), true)
    } else {
        (trimmed.to_string(), false)
    }
}

fn network_proxy_json(settings: &vibex_desktop_model::NetworkProxyUiState) -> serde_json::Value {
    let (proxy_url, has_credentials) = match settings.proxy_url.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let (redacted, had_creds) = redact_proxy_url(raw);
            (Some(redacted), had_creds)
        }
        _ => (None, false),
    };
    serde_json::json!({
        "mode": settings.mode,
        "proxyUrl": proxy_url,
        "hasCredentials": has_credentials,
        "bypass": settings.bypass,
    })
}

fn merge_json_patch<T>(current: &T, patch: serde_json::Value, field_name: &str) -> VibexResult<T>
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    let serde_json::Value::Object(patch_map) = patch else {
        return Err(VibexError::validation(
            "operator_invalid_arguments",
            format!("`{field_name}` must be a JSON object"),
        ));
    };
    let mut base_value = serialize_operator_value(current)?;
    let serde_json::Value::Object(ref mut base_map) = base_value else {
        return Err(VibexError::storage(
            "operator_serialize_failed",
            format!("preference `{field_name}` did not serialize to a JSON object"),
        ));
    };
    for (key, value) in patch_map {
        base_map.insert(key, value);
    }
    serde_json::from_value(base_value).map_err(|error| {
        VibexError::validation(
            "operator_invalid_arguments",
            format!("invalid `{field_name}` preference patch: {error}"),
        )
    })
}

fn preferences_snapshot_json(
    runtime: &crate::DesktopRuntime,
    state: &vibex_desktop_model::DesktopUiStateV1,
    section: vibex_core::OperatorPreferencesSection,
) -> VibexResult<serde_json::Value> {
    use vibex_core::OperatorPreferencesSection::*;
    let mut out = serde_json::Map::new();
    if matches!(section, All | Behavior) {
        out.insert(
            "desktopBehavior".to_string(),
            serialize_operator_value(&state.desktop_behavior)?,
        );
    }
    if matches!(section, All | Timeline) {
        out.insert(
            "timelineDisplay".to_string(),
            serialize_operator_value(runtime.timeline_display_settings())?,
        );
    }
    if matches!(section, All | Session) {
        out.insert(
            "session".to_string(),
            serialize_operator_value(&state.session)?,
        );
    }
    if matches!(section, All | Composer) {
        out.insert(
            "composer".to_string(),
            serialize_operator_value(&state.composer)?,
        );
    }
    if matches!(section, All | Reactions) {
        out.insert(
            "messageReactions".to_string(),
            serialize_operator_value(state.message_reactions)?,
        );
    }
    if matches!(section, All | Terminal) {
        out.insert(
            "terminalPreferences".to_string(),
            serialize_operator_value(&state.terminal_preferences)?,
        );
    }
    if matches!(section, All | Developer) {
        out.insert(
            "developer".to_string(),
            serialize_operator_value(&state.developer)?,
        );
    }
    if matches!(section, All | NetworkProxy) {
        out.insert(
            "networkProxy".to_string(),
            network_proxy_json(&state.network_proxy),
        );
    }
    Ok(serde_json::Value::Object(out))
}

fn serialize_operator_value<T: serde::Serialize>(value: T) -> VibexResult<serde_json::Value> {
    serde_json::to_value(value).map_err(|error| {
        VibexError::storage(
            "operator_serialize_failed",
            format!("failed to serialize operator response: {error}"),
        )
    })
}

impl RuntimeOperatorPort {
    async fn resolve_clone_scope_session_ids(
        &self,
        request: &OperatorCloneSessionsToolRequest,
    ) -> VibexResult<Vec<VibexSessionId>> {
        match request.scope {
            OperatorSessionCloneScope::Single | OperatorSessionCloneScope::Batch => {
                Ok(request.session_ids.clone())
            }
            OperatorSessionCloneScope::Group => {
                let group_id = request.group_id.as_deref().unwrap_or("").trim();
                let snapshot = self.sidebar_organization.sidebar_organization().await?;
                let group = snapshot
                    .groups
                    .iter()
                    .find(|g| g.id == group_id)
                    .ok_or_else(|| {
                        VibexError::validation(
                            "session_group_not_found",
                            format!("session group `{group_id}` was not found"),
                        )
                    })?;
                let mut ids = Vec::new();
                for raw in &group.member_session_ids {
                    if let Ok(sid) = VibexSessionId::parse(raw) {
                        ids.push(sid);
                    }
                }
                Ok(ids)
            }
            OperatorSessionCloneScope::Folder => {
                let folder_id = request.folder_id.as_deref().unwrap_or("").trim();
                let snapshot = self.sidebar_organization.sidebar_organization().await?;
                if !snapshot.folders.iter().any(|f| f.id == folder_id) {
                    return Err(VibexError::validation(
                        "sidebar_folder_not_found",
                        format!("sidebar folder `{folder_id}` was not found"),
                    ));
                }
                let mut folder_set: HashSet<String> = HashSet::new();
                folder_set.insert(folder_id.to_string());
                loop {
                    let before = folder_set.len();
                    for placement in &snapshot.placements {
                        if placement.item.kind == RemoteSidebarItemKind::Folder
                            && placement
                                .parent_folder_id
                                .as_deref()
                                .is_some_and(|parent| folder_set.contains(parent))
                        {
                            folder_set.insert(placement.item.id.clone());
                        }
                    }
                    if folder_set.len() == before {
                        break;
                    }
                }
                let mut group_ids: HashSet<String> = HashSet::new();
                let mut seen: HashSet<VibexSessionId> = HashSet::new();
                let mut result = Vec::new();
                for placement in &snapshot.placements {
                    if !placement
                        .parent_folder_id
                        .as_deref()
                        .is_some_and(|parent| folder_set.contains(parent))
                    {
                        continue;
                    }
                    match placement.item.kind {
                        RemoteSidebarItemKind::Session => {
                            if let Ok(sid) = VibexSessionId::parse(&placement.item.id)
                                && seen.insert(sid.clone())
                            {
                                result.push(sid);
                            }
                        }
                        RemoteSidebarItemKind::Group => {
                            group_ids.insert(placement.item.id.clone());
                        }
                        RemoteSidebarItemKind::Folder | RemoteSidebarItemKind::Project => {}
                    }
                }
                for group in &snapshot.groups {
                    if group_ids.contains(&group.id) {
                        for raw in &group.member_session_ids {
                            if let Ok(sid) = VibexSessionId::parse(raw)
                                && seen.insert(sid.clone())
                            {
                                result.push(sid);
                            }
                        }
                    }
                }
                Ok(result)
            }
            OperatorSessionCloneScope::Project => {
                let project_id = if let Some(pid) = request.project_id.clone() {
                    pid
                } else if let Some(ws_id) = request.source_workspace_id.as_ref() {
                    self.workspace.get(ws_id)?.0.id
                } else {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "projectId or sourceWorkspaceId is required for scope=project",
                    ));
                };
                let all_sessions = self.manager.list_sessions(true).await?;
                Ok(all_sessions
                    .into_iter()
                    .filter(|s| {
                        s.project_id == project_id
                            && s.deleted_at_ms.is_none()
                            && s.transport == vibex_core::SessionTransport::Acp
                    })
                    .map(|s| s.id)
                    .collect())
            }
        }
    }
}

const MAX_OPERATOR_STORE_FILE_BYTES: usize = 4 * 1024 * 1024;
const MAX_SSH_CONFIG_BYTES: usize = 1024 * 1024;

fn load_remote_runtimes_json(home_dir: &Path) -> VibexResult<serde_json::Value> {
    let path = home_dir.join("remote-runtimes.json");
    match crate::bounded_fs::read_regular_file_nofollow_bounded(
        &path,
        MAX_OPERATOR_STORE_FILE_BYTES,
    ) {
        Ok(raw) => serde_json::from_slice(&raw).map_err(|error| {
            VibexError::storage(
                "remote_runtimes_invalid",
                format!("failed to parse remote-runtimes.json: {error}"),
            )
        }),
        Err(crate::bounded_fs::BoundedReadError::NotFound(_)) => Ok(serde_json::json!({
            "schemaVersion": "vibex-native-desktop-runtimes.v2",
            "activeRuntimeId": "local",
            "runtimes": [],
        })),
        Err(error) => Err(VibexError::storage(
            "remote_runtimes_read_failed",
            format!("failed to read remote-runtimes.json: {error}"),
        )),
    }
}

fn redact_remote_runtime_entry(entry: &serde_json::Value) -> serde_json::Value {
    let mut copy = entry.clone();
    if let Some(cred) = copy
        .get_mut("credential")
        .and_then(|value| value.as_object_mut())
    {
        cred.remove("identityPrivateKey");
        if let Some(record) = cred.get_mut("record").and_then(|v| v.as_object_mut())
            && let Some(auth) = record.get_mut("auth").and_then(|v| v.as_object_mut())
        {
            auth.remove("authToken");
        }
    }
    copy
}

fn load_json_profile_list(path: &Path) -> VibexResult<Vec<serde_json::Value>> {
    match crate::bounded_fs::read_regular_file_nofollow_bounded(path, MAX_OPERATOR_STORE_FILE_BYTES)
    {
        Ok(raw) => {
            let value: serde_json::Value = serde_json::from_slice(&raw).map_err(|error| {
                VibexError::storage(
                    "profile_store_invalid",
                    format!("failed to parse {}: {error}", path.display()),
                )
            })?;
            Ok(value
                .get("profiles")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default())
        }
        Err(crate::bounded_fs::BoundedReadError::NotFound(_)) => Ok(Vec::new()),
        Err(error) => Err(VibexError::storage(
            "profile_store_read_failed",
            format!("failed to read {}: {error}", path.display()),
        )),
    }
}

fn write_json_profile_list(path: &Path, profiles: &[serde_json::Value]) -> VibexResult<()> {
    let payload = serde_json::json!({
        "schemaVersion": 1,
        "profiles": profiles,
    });
    write_json_atomic_0600(path, &payload)
}

static OPERATOR_STORE_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn create_unique_private_store_temp(
    path: &Path,
    file_name: &str,
) -> std::io::Result<(PathBuf, File)> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = OPERATOR_STORE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&candidate);
                        return Err(error);
                    }
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temporary store file for {}",
            path.display()
        ),
    ))
}

fn rename_store_file_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_json_atomic_0600(path: &Path, value: &serde_json::Value) -> VibexResult<()> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            VibexError::storage(
                "store_write_failed",
                format!("store path must include a file name: {}", path.display()),
            )
        })?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| {
            VibexError::storage(
                "store_mkdir_failed",
                format!("failed to create directory {}: {error}", parent.display()),
            )
        })?;
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        VibexError::storage(
            "store_serialize_failed",
            format!("failed to serialize store JSON: {error}"),
        )
    })?;
    let (tmp, mut file) = create_unique_private_store_temp(path, &file_name).map_err(|error| {
        VibexError::storage(
            "store_write_failed",
            format!(
                "failed to create temporary store for {}: {error}",
                path.display()
            ),
        )
    })?;
    let write_result = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(VibexError::storage(
            "store_write_failed",
            format!("failed to write temporary store {}: {error}", tmp.display()),
        ));
    }
    if let Err(error) = rename_store_file_replacing(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(VibexError::storage(
            "store_rename_failed",
            format!("failed to replace store {}: {error}", path.display()),
        ));
    }
    Ok(())
}

fn default_ssh_config_path() -> VibexResult<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            VibexError::validation(
                "ssh_config_home_unavailable",
                "could not resolve HOME directory for ~/.ssh/config; pass sshConfigPath explicitly",
            )
        })?;
    Ok(home.join(".ssh").join("config"))
}

fn parse_ssh_config_hosts(path: &Path) -> VibexResult<Vec<serde_json::Value>> {
    let content =
        match crate::bounded_fs::read_regular_file_to_string_bounded(path, MAX_SSH_CONFIG_BYTES) {
            Ok(content) => content,
            Err(crate::bounded_fs::BoundedReadError::NotFound(_)) => return Ok(Vec::new()),
            Err(error) => {
                return Err(VibexError::storage(
                    "ssh_config_read_failed",
                    format!("failed to read SSH config {}: {error}", path.display()),
                ));
            }
        };

    struct HostBuilder {
        alias: String,
        host_name: Option<String>,
        user: Option<String>,
        port: Option<u16>,
        identity_file: Option<String>,
        proxy_jump: Option<String>,
    }

    let mut builders: Vec<HostBuilder> = Vec::new();
    let mut active_indices: Vec<usize> = Vec::new();

    for raw_line in content.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        let rest: Vec<&str> = parts.collect();
        if rest.is_empty() {
            continue;
        }
        let lower = key.to_ascii_lowercase();
        if lower == "host" {
            active_indices.clear();
            for pattern in rest {
                if pattern.contains('*') || pattern.contains('?') || pattern.starts_with('!') {
                    continue;
                }
                let idx = builders.len();
                builders.push(HostBuilder {
                    alias: pattern.to_string(),
                    host_name: None,
                    user: None,
                    port: None,
                    identity_file: None,
                    proxy_jump: None,
                });
                active_indices.push(idx);
            }
            continue;
        }
        if lower == "match" {
            active_indices.clear();
            continue;
        }
        let val = rest.join(" ");
        for &idx in &active_indices {
            if let Some(entry) = builders.get_mut(idx) {
                match lower.as_str() {
                    "hostname" if entry.host_name.is_none() => entry.host_name = Some(val.clone()),
                    "user" if entry.user.is_none() => entry.user = Some(val.clone()),
                    "port" if entry.port.is_none() => entry.port = val.parse::<u16>().ok(),
                    "identityfile" if entry.identity_file.is_none() => {
                        entry.identity_file = Some(val.clone());
                    }
                    "proxyjump" if entry.proxy_jump.is_none() => {
                        entry.proxy_jump = Some(val.clone());
                    }
                    _ => {}
                }
            }
        }
    }

    Ok(builders
        .into_iter()
        .map(|entry| {
            serde_json::json!({
                "alias": entry.alias,
                "host": entry.host_name.unwrap_or_else(|| entry.alias.clone()),
                "user": entry.user,
                "port": entry.port.unwrap_or(22),
                "identityFile": entry.identity_file,
                "proxyJump": entry.proxy_jump,
            })
        })
        .collect())
}

struct OperatorBackgroundWorkers {
    shutdown_tx: watch::Sender<bool>,
    handles: Vec<JoinHandle<()>>,
}

/// Lifecycle controller owned by `DesktopRuntime` and exposed through
/// `DesktopRuntime::operator()` and `ManagementHandle::operator()`.
pub struct OperatorRuntimeController {
    home_dir: PathBuf,
    db_path: PathBuf,
    manager: Arc<AgentManager>,
    message_submission: Arc<MessageSubmissionCoordinator>,
    service: Arc<OperatorService>,
    runtime_slot: Arc<OnceLock<Weak<DesktopRuntime>>>,
    applied_config: AsyncMutex<Option<OperatorConfig>>,
    http_handle: AsyncMutex<Option<OperatorHttpServerHandle>>,
    workers: AsyncMutex<Option<OperatorBackgroundWorkers>>,
}

impl OperatorRuntimeController {
    pub fn new(
        home_dir: PathBuf,
        db_path: PathBuf,
        manager: Arc<AgentManager>,
        port: RuntimeOperatorPort,
    ) -> VibexResult<Arc<Self>> {
        let db = OperatorDb::open(&db_path)?;
        let runtime_slot = port.runtime_slot();
        let message_submission = Arc::clone(&port.message_submission);
        let service = OperatorService::new(db, Arc::new(port));
        Ok(Arc::new(Self {
            home_dir,
            db_path,
            manager,
            message_submission,
            service,
            runtime_slot,
            applied_config: AsyncMutex::new(None),
            http_handle: AsyncMutex::new(None),
            workers: AsyncMutex::new(None),
        }))
    }

    pub fn attach_runtime(&self, runtime: Weak<DesktopRuntime>) {
        let _ = self.runtime_slot.set(runtime);
    }

    pub fn service(&self) -> Arc<OperatorService> {
        Arc::clone(&self.service)
    }

    pub fn home_dir(&self) -> &Path {
        &self.home_dir
    }

    /// Starts background event bridging, webhook delivery, periodic pruning,
    /// and — only when enabled by config or `VIBEX_OPERATOR_*` — the HTTP/MCP listener.
    pub async fn start(self: &Arc<Self>) -> VibexResult<()> {
        let mut config = self.service.db().load_config()?;
        if apply_operator_env_overrides(&mut config)? {
            config = self.service.update_config(&config)?;
        }

        self.ensure_workers_started().await;
        self.rebind_http_listener(&config).await
    }

    async fn ensure_workers_started(self: &Arc<Self>) {
        let mut guard = self.workers.lock().await;
        if guard.is_some() {
            return;
        }
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let bridge_handle = spawn_runtime_event_bridge(
            Arc::clone(&self.service),
            Arc::clone(&self.manager),
            Arc::clone(&self.message_submission),
            self.db_path.clone(),
            shutdown_rx.clone(),
        );
        let webhook_handle =
            spawn_operator_webhook_worker(Arc::clone(&self.service), shutdown_rx.clone());
        let prune_handle =
            spawn_retention_prune_worker(Arc::clone(&self.service), shutdown_rx.clone());
        let sync_handle = spawn_db_state_sync_worker(Arc::downgrade(self), shutdown_rx);
        *guard = Some(OperatorBackgroundWorkers {
            shutdown_tx,
            handles: vec![bridge_handle, webhook_handle, prune_handle, sync_handle],
        });
    }

    async fn rebind_http_listener(&self, config: &OperatorConfig) -> VibexResult<()> {
        let mut guard = self.http_handle.lock().await;
        if let Some(existing) = guard.take() {
            existing.shutdown().await;
        }
        self.service.set_bound_endpoint(None);
        remove_operator_endpoint_file(&self.home_dir);
        *self.applied_config.lock().await = Some(config.clone());

        if !config.enabled {
            return Ok(());
        }

        let started = start_operator_http_server(Arc::clone(&self.service), config).await?;
        if let Some(handle) = started {
            let endpoint = handle.endpoint_base_url();
            if let Err(error) = write_operator_endpoint_file(&self.home_dir, &endpoint) {
                tracing::warn!(
                    target: "vibex_operator",
                    error_code = %error.code,
                    "failed to write operator-endpoint.json discovery file"
                );
            }
            *guard = Some(handle);
        }
        Ok(())
    }

    pub fn status(&self) -> VibexResult<OperatorStatusSnapshot> {
        self.service.status()
    }

    pub async fn update_config(
        self: &Arc<Self>,
        config: OperatorConfig,
    ) -> VibexResult<OperatorStatusSnapshot> {
        config.validate()?;
        let saved = self.service.update_config(&config)?;
        self.ensure_workers_started().await;
        self.rebind_http_listener(&saved).await?;
        self.service.status()
    }

    pub fn list_principals(&self) -> VibexResult<Vec<OperatorPrincipal>> {
        self.service.list_principals()
    }

    pub fn issue_token(
        &self,
        request: &OperatorIssueTokenRequest,
    ) -> VibexResult<OperatorIssuedToken> {
        self.service.issue_token(request)
    }

    pub fn rotate_token(
        &self,
        request: &OperatorRotateTokenRequest,
    ) -> VibexResult<OperatorIssuedToken> {
        self.service.rotate_token(request)
    }

    pub fn update_principal(
        &self,
        request: &OperatorUpdatePrincipalRequest,
    ) -> VibexResult<OperatorPrincipal> {
        self.service.update_principal(request)
    }

    pub fn revoke_principal(
        &self,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<OperatorPrincipal> {
        self.service.revoke_principal(principal_id)
    }

    pub fn delete_principal(
        &self,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<OperatorPrincipal> {
        self.service.delete_principal(principal_id)
    }

    pub fn reveal_token_secret(
        &self,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<OperatorTokenSecret> {
        self.service.reveal_token_secret(principal_id)
    }

    pub fn list_audit(
        &self,
        request: &OperatorAuditListRequest,
    ) -> VibexResult<Vec<OperatorAuditRecord>> {
        self.service.list_audit(request)
    }

    pub async fn stop(&self) {
        if let Some(existing) = self.http_handle.lock().await.take() {
            existing.shutdown().await;
        }
        self.service.set_bound_endpoint(None);
        remove_operator_endpoint_file(&self.home_dir);

        if let Some(workers) = self.workers.lock().await.take() {
            let _ = workers.shutdown_tx.send(true);
            for handle in workers.handles {
                handle.abort();
                let _ = handle.await;
            }
        }
    }
}

fn spawn_retention_prune_worker(
    service: Arc<OperatorService>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        run_prune_once(&service);
        let mut interval = tokio::time::interval(RETENTION_PRUNE_INTERVAL);
        interval.tick().await;
        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {
                    run_prune_once(&service);
                }
            }
        }
    })
}

fn spawn_db_state_sync_worker(
    controller: std::sync::Weak<OperatorRuntimeController>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut known_revoked: HashSet<OperatorPrincipalId> = HashSet::new();
        if let Some(ctrl) = controller.upgrade()
            && let Ok(principals) = ctrl.service.db().list_principals()
        {
            for p in principals {
                if p.status == vibex_core::OperatorPrincipalStatus::Revoked {
                    known_revoked.insert(p.principal_id);
                }
            }
        }
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        interval.tick().await;
        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {
                    let Some(ctrl) = controller.upgrade() else {
                        break;
                    };
                    if let Ok(db_cfg) = ctrl.service.db().load_config() {
                        let needs_rebind = {
                            let guard = ctrl.applied_config.lock().await;
                            guard.as_ref() != Some(&db_cfg)
                        };
                        if needs_rebind
                            && let Err(error) = ctrl.rebind_http_listener(&db_cfg).await
                        {
                            tracing::warn!(
                                target: "vibex_operator",
                                error_code = %error.code,
                                "dynamic operator listener rebind from database config failed"
                            );
                        }
                    }
                    if let Ok(principals) = ctrl.service.db().list_principals() {
                        for p in principals {
                            if p.status == vibex_core::OperatorPrincipalStatus::Revoked
                                && known_revoked.insert(p.principal_id.clone())
                            {
                                ctrl.service.notify_external_revocation(&p.principal_id);
                            }
                        }
                    }
                }
            }
        }
    })
}

fn run_prune_once(service: &OperatorService) {
    let Ok(cfg) = service.db().load_config() else {
        return;
    };
    if let Err(error) = service.db().prune_expired(
        unix_timestamp_ms(),
        cfg.event_retention_days,
        cfg.audit_retention_days,
    ) {
        tracing::warn!(
            target: "vibex_operator",
            error_code = %error.code,
            "periodic operator retention prune failed"
        );
    }
}

const OPERATOR_SEEN_DEDUP_CAPACITY: usize = 4_096;

/// Bounded FIFO deduplication ring.
///
/// Evicts only the single oldest entry once capacity is reached rather than
/// clearing the entire set at once, so recent IDs remain deduplicated across
/// the capacity boundary.
struct BoundedSeenSet<T> {
    entries: HashSet<T>,
    order: VecDeque<T>,
    capacity: usize,
}

impl<T: Eq + std::hash::Hash + Clone> BoundedSeenSet<T> {
    fn new(capacity: usize) -> Self {
        Self {
            entries: HashSet::with_capacity(capacity.min(OPERATOR_SEEN_DEDUP_CAPACITY)),
            order: VecDeque::with_capacity(capacity.min(OPERATOR_SEEN_DEDUP_CAPACITY)),
            capacity,
        }
    }

    fn insert(&mut self, value: T) -> bool {
        if self.capacity == 0 {
            return true;
        }
        if self.entries.contains(&value) {
            return false;
        }
        while self.entries.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(value.clone());
        self.entries.insert(value)
    }

    #[cfg(test)]
    fn contains(&self, value: &T) -> bool {
        self.entries.contains(value)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Bounded FIFO deduplication ring keyed by session/entity ID with an
/// associated revision value.
struct BoundedSeenMap<K, V> {
    entries: HashMap<K, V>,
    order: VecDeque<K>,
    capacity: usize,
}

impl<K: Eq + std::hash::Hash + Clone, V> BoundedSeenMap<K, V> {
    fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::with_capacity(capacity.min(OPERATOR_SEEN_DEDUP_CAPACITY)),
            order: VecDeque::with_capacity(capacity.min(OPERATOR_SEEN_DEDUP_CAPACITY)),
            capacity,
        }
    }

    fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key)
    }

    fn insert(&mut self, key: K, value: V) -> Option<V> {
        if self.capacity == 0 {
            return None;
        }
        if let Some(existing) = self.entries.get_mut(&key) {
            if let Some(pos) = self.order.iter().position(|queued| queued == &key) {
                self.order.remove(pos);
            }
            self.order.push_back(key);
            return Some(std::mem::replace(existing, value));
        }
        while self.entries.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, value)
    }

    fn remove(&mut self, key: &K) -> Option<V> {
        let removed = self.entries.remove(key);
        if removed.is_some()
            && let Some(pos) = self.order.iter().position(|existing| existing == key)
        {
            self.order.remove(pos);
        }
        removed
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

fn spawn_runtime_event_bridge(
    service: Arc<OperatorService>,
    manager: Arc<AgentManager>,
    message_submission: Arc<MessageSubmissionCoordinator>,
    db_path: PathBuf,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    let mut session_rx = manager.subscribe_session_updates();
    let mut notif_rx = manager.subscribe_notifications();
    let mut timeline_rx = manager.subscribe();
    let mut submission_rx = message_submission.subscribe_events();

    tokio::spawn(async move {
        let mut known_states: HashMap<VibexSessionId, AgentSessionState> = HashMap::new();
        let mut seen_notifications: BoundedSeenSet<String> =
            BoundedSeenSet::new(OPERATOR_SEEN_DEDUP_CAPACITY);
        let mut seen_blocked_goals: BoundedSeenMap<VibexSessionId, Option<u64>> =
            BoundedSeenMap::new(OPERATOR_SEEN_DEDUP_CAPACITY);

        if let Ok(existing_sessions) = manager.list_sessions(true).await {
            for session in existing_sessions {
                known_states.insert(session.id, session.state);
            }
        }

        let mut task_poll = tokio::time::interval(BRIDGE_TASK_POLL_INTERVAL);
        task_poll.tick().await;
        let mut bridge_events_conn: Option<CachedOperatorBridgeConnection> = None;

        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                session_ev = session_rx.recv() => {
                    match session_ev {
                        Ok(session) => {
                            let prev = known_states.insert(session.id.clone(), session.state);
                            match prev {
                                None => {
                                    let _ = service.emit_event(
                                        OperatorEventKind::SessionCreated,
                                        Some(session.id.clone()),
                                        Some(session.workspace_root.clone()),
                                        Some(session.agent_id.as_str().to_string()),
                                        serde_json::json!({
                                            "title": session.title,
                                            "state": session.state,
                                        }),
                                    );
                                }
                                Some(old_state) if old_state != session.state => {
                                    let _ = service.emit_event(
                                        OperatorEventKind::SessionStateChanged,
                                        Some(session.id.clone()),
                                        Some(session.workspace_root.clone()),
                                        Some(session.agent_id.as_str().to_string()),
                                        serde_json::json!({
                                            "previousState": old_state,
                                            "state": session.state,
                                        }),
                                    );
                                }
                                Some(_) => {}
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                notif_ev = notif_rx.recv() => {
                    match notif_ev {
                        Ok(intent) => {
                            if !seen_notifications.insert(intent.notification_id.clone()) {
                                continue;
                            }
                            bridge_notification_intent(&service, &manager, intent).await;
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                tl_ev = timeline_rx.recv() => {
                    match tl_ev {
                        Ok(live) => {
                            bridge_timeline_goal_event(
                                &service,
                                &manager,
                                &mut seen_blocked_goals,
                                live,
                            ).await;
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                sub_ev = submission_rx.recv() => {
                    match sub_ev {
                        Ok(live) => {
                            bridge_queued_submission_event(&service, &manager, live).await;
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = task_poll.tick() => {
                    bridge_task_events_once(
                        &service,
                        &manager,
                        &db_path,
                        &mut bridge_events_conn,
                    )
                    .await;
                }
            }
        }
    })
}

fn is_queued_dispatch_key(key: &str) -> bool {
    key.starts_with("gpui:queued:") || key.starts_with("queued:")
}

async fn bridge_queued_submission_event(
    service: &OperatorService,
    manager: &AgentManager,
    event: MessageSubmissionLiveEvent,
) {
    match event {
        MessageSubmissionLiveEvent::Queued(pending) => {
            if !is_queued_dispatch_key(&pending.message_idempotency_key) {
                return;
            }
            let (workspace_root, agent_id) = match manager.get_session(&pending.session_id).await {
                Ok(session) => (
                    Some(session.workspace_root),
                    Some(session.agent_id.as_str().to_string()),
                ),
                Err(_) => (None, None),
            };
            let _ = service.emit_event(
                OperatorEventKind::MessageQueueChanged,
                Some(pending.session_id),
                workspace_root,
                agent_id,
                serde_json::json!({
                    "action": "dispatched",
                    "submissionId": pending.submission_id,
                    "dispatchKey": pending.message_idempotency_key,
                    "text": pending.text,
                }),
            );
        }
        MessageSubmissionLiveEvent::Settled {
            submission_id,
            session_id,
            message_idempotency_key,
            status,
        } => {
            if !is_queued_dispatch_key(&message_idempotency_key) {
                return;
            }
            let action = match status {
                MessageSubmissionStatus::Failed => "dispatch_failed",
                MessageSubmissionStatus::Cancelled => "dispatch_cancelled",
                _ => return,
            };
            let (workspace_root, agent_id) = match manager.get_session(&session_id).await {
                Ok(session) => (
                    Some(session.workspace_root),
                    Some(session.agent_id.as_str().to_string()),
                ),
                Err(_) => (None, None),
            };
            let _ = service.emit_event(
                OperatorEventKind::MessageQueueChanged,
                Some(session_id),
                workspace_root,
                agent_id,
                serde_json::json!({
                    "action": action,
                    "submissionId": submission_id,
                    "dispatchKey": message_idempotency_key,
                    "status": status,
                }),
            );
        }
    }
}

async fn bridge_notification_intent(
    service: &OperatorService,
    manager: &AgentManager,
    intent: AgentNotificationIntent,
) {
    let (workspace_root, agent_id) = match manager.get_session(&intent.session_id).await {
        Ok(session) => (
            Some(session.workspace_root),
            Some(session.agent_id.as_str().to_string()),
        ),
        Err(_) => (None, None),
    };
    let (kind, payload) = match intent.kind {
        AgentNotificationKind::ApprovalRequired { request_id } => (
            OperatorEventKind::PermissionRequested,
            serde_json::json!({
                "requestId": request_id,
                "sourceEventId": intent.source_event_id,
                "notificationId": intent.notification_id,
            }),
        ),
        AgentNotificationKind::InputRequired { request_id } => (
            OperatorEventKind::ElicitationRequested,
            serde_json::json!({
                "requestId": request_id,
                "sourceEventId": intent.source_event_id,
                "notificationId": intent.notification_id,
            }),
        ),
        AgentNotificationKind::TurnCompleted => (
            OperatorEventKind::TurnCompleted,
            serde_json::json!({
                "sourceEventId": intent.source_event_id,
                "notificationId": intent.notification_id,
            }),
        ),
        AgentNotificationKind::TurnFailed => (
            OperatorEventKind::TurnFailed,
            serde_json::json!({
                "sourceEventId": intent.source_event_id,
                "notificationId": intent.notification_id,
            }),
        ),
    };
    let _ = service.emit_event(
        kind,
        Some(intent.session_id),
        workspace_root,
        agent_id,
        payload,
    );
}

async fn bridge_timeline_goal_event(
    service: &OperatorService,
    manager: &AgentManager,
    seen_blocked_goals: &mut BoundedSeenMap<VibexSessionId, Option<u64>>,
    live: TimelineLiveEvent,
) {
    let TimelinePayload::Goal(ref goal_payload) = live.item.payload else {
        return;
    };
    if goal_payload.change != GoalChangeKind::Snapshot {
        if goal_payload.change == GoalChangeKind::Cleared {
            seen_blocked_goals.remove(&live.session_id);
        }
        return;
    }
    let Some(ref snapshot) = goal_payload.goal else {
        return;
    };
    let is_blocked = matches!(
        snapshot.phase,
        GoalPhase::Blocked | GoalPhase::UsageLimited | GoalPhase::BudgetLimited
    );
    if !is_blocked {
        seen_blocked_goals.remove(&live.session_id);
        return;
    }
    if seen_blocked_goals.get(&live.session_id) == Some(&snapshot.revision) {
        return;
    }
    seen_blocked_goals.insert(live.session_id.clone(), snapshot.revision);

    let (workspace_root, agent_id) = match manager.get_session(&live.session_id).await {
        Ok(session) => (
            Some(session.workspace_root),
            Some(session.agent_id.as_str().to_string()),
        ),
        Err(_) => (None, None),
    };
    let _ = service.emit_event(
        OperatorEventKind::GoalBlocked,
        Some(live.session_id),
        workspace_root,
        agent_id,
        serde_json::json!({
            "phase": snapshot.phase,
            "objective": snapshot.objective,
            "revision": snapshot.revision,
            "blockedReason": snapshot.blocked_reason,
        }),
    );
}

#[cfg(unix)]
type OperatorBridgeDbFileIdentity = (u64, u64);

#[cfg(not(unix))]
type OperatorBridgeDbFileIdentity = ();

fn operator_bridge_db_file_identity(path: &Path) -> Option<OperatorBridgeDbFileIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;

        let metadata = std::fs::metadata(path).ok()?;
        Some((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Some(())
    }
}

struct CachedOperatorBridgeConnection {
    conn: rusqlite::Connection,
    file_identity: Option<OperatorBridgeDbFileIdentity>,
}

async fn bridge_task_events_once(
    service: &OperatorService,
    manager: &AgentManager,
    db_path: &Path,
    cached_conn: &mut Option<CachedOperatorBridgeConnection>,
) {
    let Ok(after_cursor) = service.db().get_bridge_task_event_cursor() else {
        return;
    };
    let events = {
        let current_identity = operator_bridge_db_file_identity(db_path);
        if cached_conn
            .as_ref()
            .is_some_and(|cached| cached.file_identity != current_identity)
        {
            *cached_conn = None;
        }
        if cached_conn.is_none() {
            let Ok(conn) = open_migrated_db(db_path) else {
                return;
            };
            conn.set_prepared_statement_cache_capacity(16);
            *cached_conn = Some(CachedOperatorBridgeConnection {
                conn,
                file_identity: operator_bridge_db_file_identity(db_path),
            });
        }
        let conn = &cached_conn
            .as_ref()
            .expect("the operator bridge events connection was opened just above")
            .conn;
        match VibexUseEventRepository::list_all_after(conn, after_cursor, 100) {
            Ok(rows) => rows,
            Err(_) => {
                *cached_conn = None;
                return;
            }
        }
    };
    if events.is_empty() {
        return;
    }

    let mut max_cursor = after_cursor;
    for ev in events {
        if ev.cursor > max_cursor {
            max_cursor = ev.cursor;
        }
        let mapped_kind = match ev.kind {
            DelegationTaskEventKind::TaskFinished
            | DelegationTaskEventKind::TaskResultAvailable => {
                Some(OperatorEventKind::DelegationCompleted)
            }
            DelegationTaskEventKind::TaskAccepted
            | DelegationTaskEventKind::TaskStarted
            | DelegationTaskEventKind::TaskBlocked
            | DelegationTaskEventKind::TaskUnblocked
            | DelegationTaskEventKind::TaskCancelRequested
            | DelegationTaskEventKind::TaskCancelled => Some(OperatorEventKind::TeamTaskChanged),
            _ => None,
        };
        let Some(op_kind) = mapped_kind else {
            continue;
        };
        let target_sid = ev
            .session_ref
            .as_ref()
            .and_then(|r| VibexSessionId::parse(r.id.clone()).ok())
            .or_else(|| {
                ev.root_session_ref
                    .as_ref()
                    .and_then(|r| VibexSessionId::parse(r.id.clone()).ok())
            });
        let (workspace_root, agent_id) = match target_sid.as_ref() {
            Some(sid) => match manager.get_session(sid).await {
                Ok(s) => (
                    Some(s.workspace_root),
                    Some(s.agent_id.as_str().to_string()),
                ),
                Err(_) => (None, None),
            },
            None => (None, None),
        };
        let _ = service.emit_event(
            op_kind,
            target_sid,
            workspace_root,
            agent_id,
            serde_json::json!({
                "taskEventKind": ev.kind,
                "taskRef": ev.task_ref,
                "rootSessionRef": ev.root_session_ref,
                "revision": ev.revision,
                "payload": ev.payload,
            }),
        );
    }

    let _ = service.db().set_bridge_task_event_cursor(max_cursor);
}

#[cfg(any(target_os = "windows", test))]
const WSL_DISCOVER_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(any(target_os = "windows", test))]
const WSL_DISCOVER_PROBE_MAX_BYTES: usize = 256 * 1024;

#[cfg(any(target_os = "windows", test))]
async fn drain_pipe_bounded<R>(mut reader: R, max_bytes: usize) -> std::io::Result<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt as _;

    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        if out.len() < max_bytes {
            let take = (max_bytes - out.len()).min(n);
            out.extend_from_slice(&buf[..take]);
        }
    }
    Ok(out)
}

#[cfg(any(target_os = "windows", test))]
async fn run_bounded_async_probe(
    command: &mut tokio::process::Command,
    timeout: Duration,
    max_bytes: usize,
) -> std::io::Result<std::process::Output> {
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    let mut child = command.spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("failed to capture probe stdout pipe"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("failed to capture probe stderr pipe"))?;

    let wait_result = tokio::time::timeout(timeout, async {
        let (status, stdout_bytes, stderr_bytes) = tokio::try_join!(
            child.wait(),
            drain_pipe_bounded(stdout, max_bytes),
            drain_pipe_bounded(stderr, max_bytes),
        )?;
        Ok::<std::process::Output, std::io::Error>(std::process::Output {
            status,
            stdout: stdout_bytes,
            stderr: stderr_bytes,
        })
    })
    .await;

    match wait_result {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            Err(error)
        }
        Err(_) => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("probe command timed out after {}ms", timeout.as_millis()),
            ))
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn parse_wsl_distro_list(raw_stdout: &[u8]) -> Vec<String> {
    let decoded = if let Some(rest) = raw_stdout.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    } else if let Some(rest) = raw_stdout.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    } else if let Some(rest) = raw_stdout.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(rest).into_owned()
    } else if raw_stdout.len() >= 2
        && raw_stdout.len().is_multiple_of(2)
        && raw_stdout
            .as_chunks::<2>()
            .0
            .iter()
            .all(|pair| pair[1] == 0)
    {
        let units: Vec<u16> = raw_stdout
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(raw_stdout).into_owned()
    };

    decoded
        .trim_start_matches('\u{feff}')
        .replace('\0', "")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentId, AgentSessionSafety, ProjectId, ProviderProfileId, RuntimeSelectionActionableError,
        RuntimeSwitchId, SessionRuntimeSelection, SessionToolSettings, SessionTransport,
        WorkspaceMode,
    };
    use vibex_db::WorkspaceRepository;

    fn sample_runtime_selection() -> SessionRuntimeSelection {
        SessionRuntimeSelection::provider(
            AgentId::parse("gemini-cli").unwrap(),
            ProviderProfileId::new(),
            "gemini-2.5-pro",
        )
    }

    fn sample_session(
        project_id: ProjectId,
        workspace_id: WorkspaceId,
        state: AgentSessionState,
        archived_at_ms: Option<i64>,
        deleted_at_ms: Option<i64>,
    ) -> AgentSession {
        AgentSession {
            id: VibexSessionId::new(),
            title: "Test Session".to_string(),
            project_id,
            workspace_id,
            workspace_root: "/srv/test/workspace".to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("gemini-cli").unwrap(),
            state,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 100,
            updated_at_ms: 100,
            last_message_at_ms: 100,
            archived_at_ms,
            deleted_at_ms,
            tools: SessionToolSettings::default(),
            transport: SessionTransport::default(),
            terminal: None,
        }
    }

    #[test]
    fn check_runtime_selection_rejects_failed_using_previous_without_pending_switch() {
        let mut state = AgentSessionRuntimeSelectionState {
            desired: sample_runtime_selection(),
            effective: sample_runtime_selection(),
            status: SessionRuntimeSelectionStatus::FailedUsingPrevious,
            session_revision: 1,
            selection_revision: 2,
            current_binding_id: None,
            activation_generation: 1,
            pending_switch_id: None,
            actionable_error: Some(
                RuntimeSelectionActionableError::new(
                    "runtime_model_unavailable",
                    "Requested model failed to materialize",
                    Some("Select a supported model via vibex_set_runtime".to_string()),
                )
                .unwrap()
                .with_detail(Some("unknown model: gemini-3.8-flash")),
            ),
        };

        let err = check_runtime_selection_ready_for_send(&state)
            .expect_err("failed_using_previous without pending switch must reject sends");
        assert_eq!(err.code, "runtime_model_unavailable");
        assert!(
            err.message
                .contains("Requested model failed to materialize")
        );
        assert!(err.message.contains("unknown model: gemini-3.8-flash"));
        assert!(
            err.recovery_hint
                .as_deref()
                .is_some_and(|hint| hint.contains("vibex_set_runtime"))
        );

        state.pending_switch_id = Some(RuntimeSwitchId::new());
        check_runtime_selection_ready_for_send(&state)
            .expect("in-flight switch should allow queueing");

        state.pending_switch_id = None;
        state.status = SessionRuntimeSelectionStatus::Ready;
        check_runtime_selection_ready_for_send(&state).expect("ready runtime should allow sends");
    }

    #[test]
    fn finalize_submission_outcome_errors_on_failed_or_cancelled_submissions() {
        let session = sample_session(
            ProjectId::new(),
            WorkspaceId::new(),
            AgentSessionState::Idle,
            None,
            None,
        );
        let base_sub = MessageSubmissionState {
            submission_id: MessageSubmissionId::new(),
            session_id: session.id.clone(),
            message_idempotency_key: "idem-1".to_string(),
            submission_sequence: 1,
            desired_runtime: sample_runtime_selection(),
            required_switch_id: None,
            status: MessageSubmissionStatus::Failed,
            user_message_timeline_item_id: None,
            error_code: Some("runtime_model_unavailable".to_string()),
            error_detail_redacted: Some("unknown model: gemini-3.8-flash".to_string()),
            created_at_ms: 100,
            updated_at_ms: 101,
            dispatched_at_ms: None,
        };

        let failed_err = finalize_submission_outcome(base_sub.clone(), session.clone())
            .expect_err("failed submission must not return Ok");
        assert_eq!(failed_err.code, "runtime_model_unavailable");
        assert!(failed_err.message.contains("gemini-3.8-flash"));

        let mut cancelled_sub = base_sub.clone();
        cancelled_sub.status = MessageSubmissionStatus::Cancelled;
        cancelled_sub.error_code = None;
        cancelled_sub.error_detail_redacted = None;
        let cancelled_err = finalize_submission_outcome(cancelled_sub, session.clone())
            .expect_err("cancelled submission must not return Ok");
        assert_eq!(cancelled_err.code, "message_submission_cancelled");

        let mut ok_sub = base_sub;
        ok_sub.status = MessageSubmissionStatus::Dispatched;
        let (returned_sub, _) = finalize_submission_outcome(ok_sub, session)
            .expect("dispatched submission should return Ok");
        assert_eq!(returned_sub.status, MessageSubmissionStatus::Dispatched);
    }

    #[test]
    fn session_is_active_for_approvals_excludes_archived_deleted_and_closed() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();

        let (project, workspace) = WorkspaceRepository::ensure(
            &conn,
            "/srv/test/workspace",
            WorkspaceMode::CurrentCheckout,
        )
        .unwrap();

        let active = sample_session(
            project.id.clone(),
            workspace.id.clone(),
            AgentSessionState::NeedsInput,
            None,
            None,
        );
        let archived = sample_session(
            project.id.clone(),
            workspace.id.clone(),
            AgentSessionState::Archived,
            Some(200),
            None,
        );
        let closed = sample_session(
            project.id.clone(),
            workspace.id.clone(),
            AgentSessionState::Closed,
            None,
            None,
        );
        let deleted = sample_session(
            project.id.clone(),
            workspace.id.clone(),
            AgentSessionState::Idle,
            None,
            Some(300),
        );
        for s in [&active, &archived, &closed, &deleted] {
            SessionRepository::insert(&conn, s).unwrap();
        }

        let mut cache = HashMap::new();
        assert!(session_is_active_for_approvals(&conn, &mut cache, &active.id).unwrap());
        assert!(!session_is_active_for_approvals(&conn, &mut cache, &archived.id).unwrap());
        assert!(!session_is_active_for_approvals(&conn, &mut cache, &closed.id).unwrap());
        assert!(!session_is_active_for_approvals(&conn, &mut cache, &deleted.id).unwrap());
        assert!(
            !session_is_active_for_approvals(&conn, &mut cache, &VibexSessionId::new()).unwrap()
        );
    }

    #[test]
    fn redact_proxy_url_strips_credentials() {
        let (redacted, had_creds) =
            redact_proxy_url("http://alice:super-secret@proxy.example.com:8080");
        assert!(had_creds);
        assert!(!redacted.contains("alice"));
        assert!(!redacted.contains("super-secret"));
        assert!(redacted.contains("proxy.example.com:8080"));

        let (plain, had_plain_creds) = redact_proxy_url("socks5://127.0.0.1:1080");
        assert!(!had_plain_creds);
        assert_eq!(plain, "socks5://127.0.0.1:1080");
    }

    #[test]
    fn merge_json_patch_updates_selected_fields() {
        let current = vibex_desktop_model::DesktopBehaviorUiState::default();
        let patched = merge_json_patch(
            &current,
            serde_json::json!({
                "closeBehavior": "quit",
                "autoUpdate": false
            }),
            "desktopBehavior",
        )
        .expect("valid behavior patch");
        assert_eq!(
            patched.close_behavior,
            vibex_desktop_model::CloseBehavior::Quit
        );
        assert!(!patched.auto_update);
        assert_eq!(patched.notifications_enabled, current.notifications_enabled);

        let err = merge_json_patch(
            &current,
            serde_json::json!("not-an-object"),
            "desktopBehavior",
        )
        .expect_err("non-object patch rejected");
        assert_eq!(err.code, "operator_invalid_arguments");
    }

    #[test]
    fn is_queued_dispatch_key_recognizes_desktop_and_headless_prefixes() {
        assert!(is_queued_dispatch_key("gpui:queued:req_123"));
        assert!(is_queued_dispatch_key("queued:req_456"));
        assert!(!is_queued_dispatch_key("op:idem_789"));
        assert!(!is_queued_dispatch_key(""));
    }

    #[test]
    fn bounded_seen_set_preserves_recent_ids_across_capacity_boundary() {
        let mut seen = BoundedSeenSet::new(OPERATOR_SEEN_DEDUP_CAPACITY);
        for index in 0..OPERATOR_SEEN_DEDUP_CAPACITY {
            assert!(seen.insert(format!("notif-{index}")));
        }
        assert_eq!(seen.len(), OPERATOR_SEEN_DEDUP_CAPACITY);

        // Inserting 100 more IDs must evict only the oldest 100 entries, keeping
        // the most recent 4,096 IDs deduplicated across the boundary.
        let overflow = 100;
        for index in OPERATOR_SEEN_DEDUP_CAPACITY..OPERATOR_SEEN_DEDUP_CAPACITY + overflow {
            assert!(seen.insert(format!("notif-{index}")));
        }
        assert_eq!(seen.len(), OPERATOR_SEEN_DEDUP_CAPACITY);

        for evicted in 0..overflow {
            assert!(!seen.contains(&format!("notif-{evicted}")));
        }
        for retained in overflow..OPERATOR_SEEN_DEDUP_CAPACITY + overflow {
            assert!(
                !seen.insert(format!("notif-{retained}")),
                "recent id notif-{retained} should still be deduplicated"
            );
        }

        // Re-inserting an evicted ID succeeds and evicts the next oldest entry.
        assert!(seen.insert("notif-0".to_string()));
        assert!(!seen.contains(&format!("notif-{overflow}")));
        assert!(seen.contains(&format!("notif-{}", overflow + 1)));
        assert_eq!(seen.len(), OPERATOR_SEEN_DEDUP_CAPACITY);
    }

    #[test]
    fn bounded_seen_map_evicts_only_oldest_and_handles_updates_and_removals() {
        let mut seen = BoundedSeenMap::new(3);
        let s1 = VibexSessionId::new();
        let s2 = VibexSessionId::new();
        let s3 = VibexSessionId::new();
        let s4 = VibexSessionId::new();

        seen.insert(s1.clone(), Some(1));
        seen.insert(s2.clone(), Some(1));
        seen.insert(s3.clone(), Some(1));
        assert_eq!(seen.len(), 3);

        // Updating s1 refreshes its recency without growing the ring.
        seen.insert(s1.clone(), Some(2));
        assert_eq!(seen.len(), 3);
        assert_eq!(seen.get(&s1), Some(&Some(2)));

        // Inserting s4 evicts s2 (oldest remaining), keeping s3 and refreshed s1.
        seen.insert(s4.clone(), Some(1));
        assert_eq!(seen.len(), 3);
        assert_eq!(seen.get(&s2), None);
        assert_eq!(seen.get(&s3), Some(&Some(1)));
        assert_eq!(seen.get(&s1), Some(&Some(2)));
        assert_eq!(seen.get(&s4), Some(&Some(1)));

        // Removing an unblocked session frees its slot cleanly.
        assert_eq!(seen.remove(&s3), Some(Some(1)));
        assert_eq!(seen.len(), 2);
        assert_eq!(seen.order.len(), 2);
    }

    fn store_tmp_entries(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .expect("read store dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.contains(".tmp."))
            })
            .collect()
    }

    #[test]
    fn write_json_atomic_0600_enforces_0600_symlink_safety_and_cleanup() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let store_path = temp_dir.path().join("profiles.json");

        // Verify newly created temp file is immediately 0600 on Unix.
        let (probe_tmp, probe_file) =
            create_unique_private_store_temp(&store_path, "profiles.json")
                .expect("create unique private store temp");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = probe_file
                .metadata()
                .expect("probe temp metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "temp file must be created with 0600 mode");
        }
        drop(probe_file);
        fs::remove_file(&probe_tmp).expect("remove probe temp");

        let payload = serde_json::json!({ "schemaVersion": 1, "profiles": ["alpha"] });
        write_json_atomic_0600(&store_path, &payload).expect("initial store write");
        let parsed: serde_json::Value =
            serde_json::from_slice(&fs::read(&store_path).expect("read store"))
                .expect("parse store json");
        assert_eq!(parsed, payload);
        assert!(
            store_tmp_entries(temp_dir.path()).is_empty(),
            "successful write must leave no sibling .tmp. files"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&store_path)
                .expect("store metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "written store file must be 0600");
        }

        // Symlink non-traversal on both colliding temp candidates and destination path.
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};

            let sentinel = temp_dir.path().join("sentinel.txt");
            fs::write(&sentinel, b"do-not-overwrite").expect("write sentinel");

            let symlink_dir = temp_dir.path().join("symlink-case");
            fs::create_dir_all(&symlink_dir).expect("create symlink case dir");
            let dest_link = symlink_dir.join("profiles.json");
            symlink(&sentinel, &dest_link).expect("create destination symlink");

            let pid = std::process::id();
            let base_seq = OPERATOR_STORE_TEMP_SEQ.load(Ordering::Relaxed);
            for seq in base_seq..base_seq + 8 {
                let colliding_tmp = symlink_dir.join(format!(".profiles.json.tmp.{pid}.{seq}"));
                symlink(&sentinel, &colliding_tmp).expect("seed colliding temp symlink");
            }

            let updated = serde_json::json!({ "schemaVersion": 1, "profiles": ["beta"] });
            write_json_atomic_0600(&dest_link, &updated)
                .expect("write must skip temp symlinks and replace destination symlink");

            assert_eq!(
                fs::read(&sentinel).expect("read sentinel"),
                b"do-not-overwrite",
                "symlink target must never be modified"
            );
            let meta = fs::symlink_metadata(&dest_link).expect("dest symlink metadata");
            assert!(
                meta.file_type().is_file() && !meta.file_type().is_symlink(),
                "destination symlink must be replaced with a regular file"
            );
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            let parsed_updated: serde_json::Value =
                serde_json::from_slice(&fs::read(&dest_link).expect("read replaced store"))
                    .expect("parse updated store");
            assert_eq!(parsed_updated, updated);
        }

        // Rename over existing directory must fail with store_rename_failed and clean up temp.
        let blocked_dir = temp_dir.path().join("blocked.json");
        fs::create_dir_all(&blocked_dir).expect("create blocking dir");
        let rename_err = write_json_atomic_0600(&blocked_dir, &payload)
            .expect_err("rename over directory must fail");
        assert_eq!(rename_err.code, "store_rename_failed");
        assert!(
            store_tmp_entries(temp_dir.path()).is_empty(),
            "failed rename must clean up sibling .tmp. file"
        );

        // Empty path / missing file name must fail with store_write_failed.
        let empty_err = write_json_atomic_0600(Path::new(""), &payload)
            .expect_err("empty path must be rejected");
        assert_eq!(empty_err.code, "store_write_failed");
    }

    #[test]
    #[ignore = "invoked as an isolated subprocess by write_json_atomic_0600_supports_bare_relative_filename"]
    fn write_json_atomic_0600_bare_relative_helper() {
        if std::env::var_os("VIBEX_OPERATOR_STORE_BARE_RELATIVE_TEST").is_none() {
            return;
        }
        let path = Path::new("profiles.json");
        assert_eq!(path.parent(), Some(Path::new("")));
        let payload = serde_json::json!({ "schemaVersion": 1, "profiles": ["relative"] });
        write_json_atomic_0600(path, &payload).expect("bare relative store write must succeed");
    }

    #[test]
    fn write_json_atomic_0600_supports_bare_relative_filename() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let output = std::process::Command::new(std::env::current_exe().expect("current_exe"))
            .current_dir(temp_dir.path())
            .args([
                "--exact",
                "operator::tests::write_json_atomic_0600_bare_relative_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_OPERATOR_STORE_BARE_RELATIVE_TEST", "1")
            .output()
            .expect("run bare relative helper");
        assert!(
            output.status.success(),
            "bare relative helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let written = temp_dir.path().join("profiles.json");
        let parsed: serde_json::Value =
            serde_json::from_slice(&fs::read(&written).expect("read bare relative store"))
                .expect("parse bare relative store");
        assert_eq!(
            parsed,
            serde_json::json!({ "schemaVersion": 1, "profiles": ["relative"] })
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&written)
                .expect("bare relative store metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "bare relative store file must be 0600");
        }
        assert!(
            store_tmp_entries(temp_dir.path()).is_empty(),
            "bare relative write must leave no sibling .tmp. files"
        );
    }

    #[test]
    fn resolve_relaunch_executable_prefers_existing_absolute_appimage_file() {
        let temp_dir = tempfile::tempdir().expect("tempdir");
        let current_exe = temp_dir.path().join("current-exe");
        let appimage = temp_dir.path().join("Vibex.AppImage");
        fs::write(&appimage, b"appimage-binary").expect("write appimage");
        let dir_candidate = temp_dir.path().join("appimage-dir");
        fs::create_dir(&dir_candidate).expect("mkdir");

        assert_eq!(
            resolve_relaunch_executable(
                Some(appimage.as_os_str().to_os_string()),
                current_exe.clone()
            ),
            appimage
        );
        assert_eq!(
            resolve_relaunch_executable(None, current_exe.clone()),
            current_exe
        );
        assert_eq!(
            resolve_relaunch_executable(Some(std::ffi::OsString::new()), current_exe.clone()),
            current_exe
        );
        assert_eq!(
            resolve_relaunch_executable(
                Some(std::ffi::OsString::from("relative/Vibex.AppImage")),
                current_exe.clone()
            ),
            current_exe
        );
        assert_eq!(
            resolve_relaunch_executable(
                Some(temp_dir.path().join("missing.AppImage").into_os_string()),
                current_exe.clone()
            ),
            current_exe
        );
        assert_eq!(
            resolve_relaunch_executable(Some(dir_candidate.into_os_string()), current_exe.clone()),
            current_exe
        );
    }

    #[test]
    fn relaunch_helper_scripts_bound_parent_exit_wait_to_30_seconds() {
        let unix_script = unix_relaunch_shell_script(RELAUNCH_PARENT_EXIT_TIMEOUT_TICKS);
        assert_eq!(
            unix_script,
            r#"pid="$1"; shift; ticks=0; while kill -0 "$pid" 2>/dev/null; do ticks=$((ticks + 1)); if [ "$ticks" -ge 300 ]; then exit 1; fi; sleep 0.1; done; exec "$@""#
        );

        let win_no_args = windows_relaunch_powershell_script(
            4242,
            Path::new(r"C:\Program Files\O'Brien\vibex.exe"),
            &[],
            RELAUNCH_PARENT_EXIT_TIMEOUT_MS,
        );
        assert_eq!(
            win_no_args,
            "$proc = Get-Process -Id 4242 -ErrorAction SilentlyContinue; if ($null -ne $proc -and -not $proc.WaitForExit(30000)) { exit 1 }; Start-Process -FilePath 'C:\\Program Files\\O''Brien\\vibex.exe'"
        );

        let win_with_args = windows_relaunch_powershell_script(
            4242,
            Path::new(r"C:\vibex.exe"),
            &[
                std::ffi::OsString::from("--flag"),
                std::ffi::OsString::from("it's"),
            ],
            RELAUNCH_PARENT_EXIT_TIMEOUT_MS,
        );
        assert_eq!(
            win_with_args,
            "$proc = Get-Process -Id 4242 -ErrorAction SilentlyContinue; if ($null -ne $proc -and -not $proc.WaitForExit(30000)) { exit 1 }; Start-Process -FilePath 'C:\\vibex.exe' -ArgumentList @('--flag', 'it''s')"
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_relaunch_helper_bounds_live_parent_wait_and_detaches_process_group() {
        let temp_dir = tempfile::tempdir().expect("tempdir");

        // 1. When the parent PID stays alive past the tick bound, the helper exits
        // non-zero without executing the relaunch target.
        let blocked_marker = temp_dir.path().join("must-not-exist");
        let blocked_args = vec![
            std::ffi::OsString::from("-c"),
            std::ffi::OsString::from(r#"printf launched > "$1""#),
            std::ffi::OsString::from("relaunch-target"),
            blocked_marker.as_os_str().to_os_string(),
        ];
        let mut timeout_cmd =
            build_unix_relaunch_command(std::process::id(), Path::new("/bin/sh"), &blocked_args, 2);
        let timeout_status = timeout_cmd.status().expect("run bounded relaunch helper");
        assert!(
            !timeout_status.success(),
            "helper must exit non-zero when parent stays alive past timeout"
        );
        assert!(
            !blocked_marker.exists(),
            "helper must not exec relaunch target after parent-exit timeout"
        );

        // 2. When the parent PID has exited, the helper executes the target in a
        // detached process group (pgid == child pid).
        let mut exited_child = std::process::Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .expect("spawn short-lived parent");
        let dead_pid = exited_child.id();
        let _ = exited_child.wait().expect("reap short-lived parent");

        let launched_marker = temp_dir.path().join("launched.txt");
        let launch_script = if cfg!(target_os = "linux") {
            r#"cat /proc/self/stat > "$1""#
        } else {
            r#"printf ok > "$1""#
        };
        let launch_args = vec![
            std::ffi::OsString::from("-c"),
            std::ffi::OsString::from(launch_script),
            std::ffi::OsString::from("relaunch-target"),
            launched_marker.as_os_str().to_os_string(),
        ];
        let mut launch_cmd =
            build_unix_relaunch_command(dead_pid, Path::new("/bin/sh"), &launch_args, 20);
        let mut child = launch_cmd.spawn().expect("spawn relaunch helper");
        let helper_pid = child.id();
        let launch_status = child.wait().expect("wait relaunch helper");
        assert!(
            launch_status.success(),
            "helper should exec after parent exits"
        );
        let contents = fs::read_to_string(&launched_marker).expect("read launched marker");
        #[cfg(target_os = "linux")]
        {
            let rest = contents
                .rsplit_once(") ")
                .map(|(_, rest)| rest)
                .expect("parse /proc/self/stat");
            let fields: Vec<&str> = rest.split_whitespace().collect();
            // After ") ", fields are: state(0), ppid(1), pgrp(2)
            assert_eq!(
                fields.get(2).copied(),
                Some(helper_pid.to_string().as_str()),
                "relaunch helper must run in its own detached process group"
            );
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = helper_pid;
            assert_eq!(contents, "ok");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unix_relaunch_helper_sanitizes_inherited_appimage_environment() {
        if std::env::var_os("VIBEX_OPERATOR_RELAUNCH_SANITIZE_TEST").is_some() {
            let output_path = PathBuf::from(
                std::env::var_os("VIBEX_OPERATOR_RELAUNCH_SANITIZE_OUT")
                    .expect("sanitize output path"),
            );
            let mut exited_child = std::process::Command::new("/bin/sh")
                .args(["-c", "exit 0"])
                .spawn()
                .expect("spawn short-lived parent");
            let dead_pid = exited_child.id();
            let _ = exited_child.wait().expect("reap short-lived parent");

            let args = vec![
                std::ffi::OsString::from("-c"),
                std::ffi::OsString::from(
                    r#"printf 'APPDIR=%s\nAPPIMAGE=%s\nLD_LIBRARY_PATH=%s\n' "${APPDIR-}" "${APPIMAGE-}" "${LD_LIBRARY_PATH-}" > "$1""#,
                ),
                std::ffi::OsString::from("relaunch-env-probe"),
                output_path.into_os_string(),
            ];
            let status = build_unix_relaunch_command(dead_pid, Path::new("/bin/sh"), &args, 20)
                .status()
                .expect("run relaunch env probe");
            assert!(status.success());
            return;
        }

        let temp_dir = tempfile::tempdir().expect("tempdir");
        let output_path = temp_dir.path().join("env.txt");
        let output = std::process::Command::new(std::env::current_exe().expect("current_exe"))
            .args([
                "--exact",
                "operator::tests::unix_relaunch_helper_sanitizes_inherited_appimage_environment",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_OPERATOR_RELAUNCH_SANITIZE_TEST", "1")
            .env("VIBEX_OPERATOR_RELAUNCH_SANITIZE_OUT", &output_path)
            .env("APPDIR", "/tmp/.mount_vibex-test")
            .env("APPIMAGE", "/home/test/Vibex.AppImage")
            .env(
                "LD_LIBRARY_PATH",
                "/tmp/.mount_vibex-test/usr/lib:/opt/host/lib",
            )
            .output()
            .expect("run relaunch sanitize subprocess");
        assert!(
            output.status.success(),
            "relaunch sanitize subprocess failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let env_dump = fs::read_to_string(&output_path).expect("read sanitized env dump");
        assert!(
            env_dump.contains("APPDIR=\n"),
            "APPDIR should be stripped: {env_dump}"
        );
        assert!(
            env_dump.contains("APPIMAGE=\n"),
            "APPIMAGE should be stripped: {env_dump}"
        );
        assert!(
            env_dump.contains("LD_LIBRARY_PATH=/opt/host/lib\n"),
            "mount-local LD_LIBRARY_PATH should be stripped while preserving host paths: {env_dump}"
        );
    }

    #[test]
    fn parse_wsl_distro_list_handles_utf8_utf16_bom_and_nul_bytes() {
        // UTF-16LE with BOM, CRLF, surrounding whitespace, blank lines, and non-ASCII text.
        let mut utf16le_bom = vec![0xFF, 0xFE];
        for unit in "  Ubuntu-24.04  \r\n\r\nDebian\r\nUbuntu-测试\r\n".encode_utf16() {
            utf16le_bom.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(
            parse_wsl_distro_list(&utf16le_bom),
            vec!["Ubuntu-24.04", "Debian", "Ubuntu-测试"]
        );

        // UTF-16LE without BOM (typical wsl.exe -l -q ASCII output).
        let mut utf16le_no_bom = Vec::new();
        for unit in "Ubuntu\r\n  Alpine \r\n".encode_utf16() {
            utf16le_no_bom.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(
            parse_wsl_distro_list(&utf16le_no_bom),
            vec!["Ubuntu", "Alpine"]
        );

        // UTF-16BE with BOM.
        let mut utf16be_bom = vec![0xFE, 0xFF];
        for unit in "Fedora\nNixOS\n".encode_utf16() {
            utf16be_bom.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(parse_wsl_distro_list(&utf16be_bom), vec!["Fedora", "NixOS"]);

        // UTF-8 with BOM and embedded NUL bytes.
        let utf8_with_nuls = b"\xEF\xBB\xBFUbuntu\0\r\n\0  Arch\0 \n\n";
        assert_eq!(
            parse_wsl_distro_list(utf8_with_nuls),
            vec!["Ubuntu", "Arch"]
        );

        // Blank / NUL-only input returns empty list.
        assert!(parse_wsl_distro_list(b"\0 \r\n\t\0").is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_bounded_async_probe_kills_timed_out_child_and_drains_large_pipes() {
        // 1. Timeout kills & reaps a hung child promptly.
        let mut hung = tokio::process::Command::new("/bin/sh");
        hung.args(["-c", "sleep 30"]);
        let started = std::time::Instant::now();
        let err = run_bounded_async_probe(
            &mut hung,
            Duration::from_millis(150),
            WSL_DISCOVER_PROBE_MAX_BYTES,
        )
        .await
        .expect_err("hung probe command must time out");
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "timed-out probe took too long to kill and reap: {:?}",
            started.elapsed()
        );

        // 2. Concurrent >256 KiB stdout & stderr output drains to EOF without
        // blocking the child, while capping stored output at WSL_DISCOVER_PROBE_MAX_BYTES.
        let mut noisy = tokio::process::Command::new("/bin/sh");
        noisy.args([
            "-c",
            r#"dd if=/dev/zero bs=4096 count=80 2>/dev/null | tr '\0' 'a' &
dd if=/dev/zero bs=4096 count=80 2>/dev/null | tr '\0' 'b' >&2 &
wait"#,
        ]);
        let output = run_bounded_async_probe(
            &mut noisy,
            WSL_DISCOVER_PROBE_TIMEOUT,
            WSL_DISCOVER_PROBE_MAX_BYTES,
        )
        .await
        .expect("large-output probe must drain to completion without hanging");
        assert!(output.status.success());
        assert_eq!(output.stdout.len(), WSL_DISCOVER_PROBE_MAX_BYTES);
        assert_eq!(output.stderr.len(), WSL_DISCOVER_PROBE_MAX_BYTES);
        assert!(output.stdout.iter().all(|&b| b == b'a'));
        assert!(output.stderr.iter().all(|&b| b == b'b'));
    }

    #[test]
    fn operator_store_and_ssh_config_readers_enforce_bounds_and_file_types() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Missing files return clean defaults.
        let default_runtimes = load_remote_runtimes_json(dir.path()).unwrap();
        assert_eq!(default_runtimes["activeRuntimeId"], "local");
        assert!(
            load_json_profile_list(&dir.path().join("missing-profiles.json"))
                .unwrap()
                .is_empty()
        );
        assert!(
            parse_ssh_config_hosts(&dir.path().join("missing-ssh-config"))
                .unwrap()
                .is_empty()
        );

        // Directories in place of store / SSH config files fail with expected error codes.
        let dir_home = dir.path().join("dir-home");
        fs::create_dir_all(dir_home.join("remote-runtimes.json")).unwrap();
        assert_eq!(
            load_remote_runtimes_json(&dir_home).unwrap_err().code,
            "remote_runtimes_read_failed"
        );
        let dir_profiles = dir.path().join("profiles-dir.json");
        fs::create_dir_all(&dir_profiles).unwrap();
        assert_eq!(
            load_json_profile_list(&dir_profiles).unwrap_err().code,
            "profile_store_read_failed"
        );
        let dir_ssh = dir.path().join("ssh-config-dir");
        fs::create_dir_all(&dir_ssh).unwrap();
        assert_eq!(
            parse_ssh_config_hosts(&dir_ssh).unwrap_err().code,
            "ssh_config_read_failed"
        );

        // Oversized store (> 4 MiB) and SSH config (> 1 MiB) files are rejected.
        let big_home = dir.path().join("big-home");
        fs::create_dir_all(&big_home).unwrap();
        let big_runtimes = File::create(big_home.join("remote-runtimes.json")).unwrap();
        big_runtimes
            .set_len((MAX_OPERATOR_STORE_FILE_BYTES as u64) + 1)
            .unwrap();
        assert_eq!(
            load_remote_runtimes_json(&big_home).unwrap_err().code,
            "remote_runtimes_read_failed"
        );

        let big_profiles = dir.path().join("big-profiles.json");
        let big_profiles_file = File::create(&big_profiles).unwrap();
        big_profiles_file
            .set_len((MAX_OPERATOR_STORE_FILE_BYTES as u64) + 1)
            .unwrap();
        assert_eq!(
            load_json_profile_list(&big_profiles).unwrap_err().code,
            "profile_store_read_failed"
        );

        let big_ssh = dir.path().join("big-ssh-config");
        let big_ssh_file = File::create(&big_ssh).unwrap();
        big_ssh_file
            .set_len((MAX_SSH_CONFIG_BYTES as u64) + 1)
            .unwrap();
        assert_eq!(
            parse_ssh_config_hosts(&big_ssh).unwrap_err().code,
            "ssh_config_read_failed"
        );

        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            use std::os::unix::fs::symlink;

            // Symlinked store files are rejected via O_NOFOLLOW.
            let real_runtimes = dir.path().join("real-runtimes.json");
            fs::write(&real_runtimes, r#"{"runtimes":[]}"#).unwrap();
            let link_home = dir.path().join("link-home");
            fs::create_dir_all(&link_home).unwrap();
            symlink(&real_runtimes, link_home.join("remote-runtimes.json")).unwrap();
            assert_eq!(
                load_remote_runtimes_json(&link_home).unwrap_err().code,
                "remote_runtimes_read_failed"
            );

            let real_profiles = dir.path().join("real-profiles.json");
            fs::write(&real_profiles, r#"{"profiles":[{"id":"p1"}]}"#).unwrap();
            let link_profiles = dir.path().join("link-profiles.json");
            symlink(&real_profiles, &link_profiles).unwrap();
            assert_eq!(
                load_json_profile_list(&link_profiles).unwrap_err().code,
                "profile_store_read_failed"
            );

            // Symlinked SSH config to a regular file is allowed (dotfile managers).
            let real_ssh = dir.path().join("real-ssh-config");
            fs::write(
                &real_ssh,
                "Host buildbox\n  HostName 10.0.0.5\n  User builder\n  Port 2222\n",
            )
            .unwrap();
            let link_ssh = dir.path().join("link-ssh-config");
            symlink(&real_ssh, &link_ssh).unwrap();
            let hosts = parse_ssh_config_hosts(&link_ssh).unwrap();
            assert_eq!(hosts.len(), 1);
            assert_eq!(hosts[0]["alias"], "buildbox");
            assert_eq!(hosts[0]["host"], "10.0.0.5");
            assert_eq!(hosts[0]["port"], 2222);

            // FIFO at SSH config path is rejected without blocking via O_NONBLOCK.
            let fifo_ssh = dir.path().join("fifo-ssh-config");
            let c_fifo = CString::new(fifo_ssh.as_os_str().as_bytes()).unwrap();
            let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
            assert_eq!(rc, 0, "mkfifo should succeed");
            assert_eq!(
                parse_ssh_config_hosts(&fifo_ssh).unwrap_err().code,
                "ssh_config_read_failed"
            );
        }
    }
}
