use std::sync::Arc;

use vibex_core::{
    AcpProviderCatalogListResponse, AcpProviderConfig, AcpProviderProfileUpdateRequest,
    AgentAuthCatalog, AgentAuthContext, AgentCatalogListResponse, AgentCommandExecuteRequest,
    AgentCommandExecuteResult, AgentId, AgentListRequest, AgentListResponse,
    AgentManagedInstallState, AgentModelProviderDisplayOrderListRequest,
    AgentModelProviderDisplayOrderListResponse, AgentModelProviderDisplayOrderSetRequest,
    AgentModelProviderDisplayOrderSetResponse, AgentModelProviderDraftFetchModelsRequest,
    AgentModelProviderDraftFetchModelsResponse, AgentModelProviderProfileCreateRequest,
    AgentModelProviderProfileDeleteRequest, AgentModelProviderProfileFetchModelsRequest,
    AgentModelProviderProfileFetchModelsResponse, AgentModelProviderProfileSecretValueRequest,
    AgentModelProviderProfileSecretValueResponse,
    AgentModelProviderProfileSecretValueUpdateRequest, AgentModelProviderProfileTestRequest,
    AgentModelProviderProfileTestResult, AgentModelProviderProfileUpdateRequest,
    AgentRefreshSnapshotRequest, AgentRefreshSnapshotResponse, AgentRuntimeOptionProbeRequest,
    AgentRuntimeOptionProbeResult, AgentSession, AgentSessionRuntimeSelectionState,
    AgentSnapshotEntry, AgentUpdateConfigRequest, AutomationGraph, AutomationGraphCreateRequest,
    AutomationGraphDefinitionUpdateRequest, AutomationGraphId, AutomationGraphListRequest,
    AutomationGraphStatus, AutomationGraphUpdateRequest, AutomationRun, AutomationRunCancelRequest,
    AutomationRunListRequest, AutomationRunResumeRequest, AutomationRunStartRequest,
    AutomationRunStep, AutomationRunStepListRequest, BackupCreateOutcome, BackupCreatePayload,
    BackupInspectOutcome, BackupInspectPayload, BackupRestoreOutcome, BackupRestorePayload,
    BrowserActionRecord, BrowserAvailability, BrowserSession, BrowserSessionId,
    BrowserSessionSnapshot, BrowserTab, BrowserTabId, CancelAgentSessionRuntimeSwitchRequest,
    ContinueAgentTurnRequest, CreateAgentSessionRequest, DiagnosticExportOutcome,
    DiagnosticExportPayload, DismissUiSurfaceRequest, FetchTimelineRequest, FileHexSliceRequest,
    FileHexSliceResponse, FileLinesWindowRequest, FileLinesWindowResponse, FileMutationRequest,
    FileReadRequest, FileReadResponse, FileSearchRequest, FileSearchResult, FileTreeEntry,
    FileTreeRequest, FileWriteRequest, GitBranchListResponse, GitCommitDetail,
    GitCommitDetailRequest, GitCommitRequest, GitCommitResult, GitDiffRequest, GitDiffResponse,
    GitHistoryRequest, GitHistoryResponse, GitMergeRequest, GitMergeResult, GitProjectEligibility,
    GitRebaseRequest, GitRebaseResult, GitRemoteActionRequest, GitRemoteActionResult,
    GitStageRequest, GitStashDetail, GitStashDetailRequest, GitStashRequest, GitStashResult,
    GitStatusSummary, GitWorktreeArchiveRequest, GitWorktreeAssistanceSessionRequest,
    GitWorktreeConflictResolveRequest, GitWorktreeConflictStageRequest, GitWorktreeCreateRequest,
    GitWorktreeCreateResult, GitWorktreeDestructivePreflight, GitWorktreeDiscardRequest,
    GitWorktreeLifecycleSnapshot, GitWorktreeMergePlan, GitWorktreeMergeRequest,
    GitWorktreeOperationRecord, GitWorktreeOperationRequest, GitWorktreeReadinessRecord,
    GitWorktreeReadinessRequest, GitWorktreeRestoreRequest, Hook, HookCreateRequest,
    HookDeleteRequest, HookInstallPreview, HookInstallPreviewRequest, HookUpdateRequest,
    ManagementSnapshotPayload, MarketIcon, McpAppBridgeRequest, McpAppBridgeResponse,
    McpMarketIcon, McpMarketInstallRequest, McpMarketInstallResult, McpMarketSearchRequest,
    McpMarketSearchResponse, McpServer, McpServerAgentMatrix, McpServerAgentMatrixListRequest,
    McpServerCreateRequest, McpServerDeleteRequest, McpServerDiscoverRequest,
    McpServerDiscoveryResponse, McpServerImportRequest, McpServerImportResult,
    McpServerSetAgentMatrixRequest, McpServerUpdateRequest, McpServerValidateRequest,
    McpServerValidationResult, OpenWorkspaceRequest, ProjectId, Prompt, PromptCreateRequest,
    PromptDeleteRequest, PromptUpdateRequest, PromptUsage, PromptUsageRecordRequest,
    PromptValidateRequest, PromptValidationResult, ProviderCapabilitySummary,
    ProviderHealthSummary, ProviderNativeExportApplyRequest, ProviderNativeExportApplyResult,
    ProviderNativeExportListRequest, ProviderNativeExportPreview,
    ProviderNativeExportPreviewRequest, ProviderNativeExportRecordSummary,
    ProviderNativeExportRollbackRequest, ProviderNativeExportRollbackResult,
    ProviderNativeImportCreateRequest, ProviderNativeImportCreateResult,
    ProviderNativeImportPreview, ProviderNativeImportPreviewRequest, ProviderProfile,
    ProviderProfileId, ProviderProfileSummary, ProviderRunCapabilityProbesRequest,
    ProviderRunCapabilityProbesResult, ProviderRunHealthProbesRequest,
    ProviderRunHealthProbesResult, ProviderUsageListRequest, ProviderUsageSummary, RcImportOutcome,
    RcImportPayload, ReadUiSurfaceHtmlRequest, ReadUiSurfaceHtmlResponse,
    ReadUiSurfaceSnapshotRequest, ReadUiSurfaceSnapshotResponse, RemoteAuditListRequest,
    RemoteAuditRecord, RemoteCancelPairingOfferRequest, RemoteCreatePairingCodeRequest,
    RemoteCreatePairingCodeResponse, RemoteCreatePairingOfferRequest,
    RemoteCreatePairingOfferResponse, RemoteDeviceDetail, RemotePairingOfferSummary,
    RemoteProviderManagementSnapshot, RemoteRenameDeviceRequest, RemoteRevokeDeviceRequest,
    RenameAgentSessionRequest, ReplaceUserMessagePayload, ResolveElicitationRequest,
    ResolvePermissionRequest, ScheduledTaskAttentionListRequest, ScheduledTaskAttentionSummary,
    ScheduledTaskAuditListRequest, ScheduledTaskAuditRecord, ScheduledTaskCreateRequest,
    ScheduledTaskId, ScheduledTaskListRequest, ScheduledTaskRun, ScheduledTaskRunListRequest,
    ScheduledTaskUpdateRequest, SendAgentMessageRequest, SessionRuntimeOptionCatalog,
    SetDesiredAgentSessionRuntimeRequest, SetUiSurfacePinnedRequest, Skill, SkillAgentMatrix,
    SkillAgentMatrixListRequest, SkillCreateRequest, SkillDeleteRequest, SkillDiscoverRequest,
    SkillDiscoveryResponse, SkillImportRequest, SkillImportResult, SkillMarketDocument,
    SkillMarketDocumentRequest, SkillMarketInstallRequest, SkillMarketInstallResult,
    SkillMarketSearchRequest, SkillMarketSearchResponse, SkillMarketSummaryRequest,
    SkillMarketSummaryResponse, SkillSetAgentMatrixRequest, SkillUpdateRequest,
    SkillValidateRequest, SkillValidationResult, SubmitUiSurfaceRequest, TerminalCreateRequest,
    TerminalId, TerminalResizeRequest, TerminalSession, TerminalSnapshot, TerminalWriteRequest,
    TimelineItem, TimelinePage, VibexSessionId, WorkspaceId,
};

use crate::{
    AgentBackend, BackendCapabilitySnapshot, BackendError, BackendEventSubscription, BackendFacade,
    BackendFuture, BackendResult, BrowserBackend, BrowserDialogResolution, BrowserFrameBatch,
    BrowserFrameSubscription, BrowserInputRequest, BrowserSessionOpenRequest,
    BrowserTabOpenRequest, BrowserTabSelection, BrowserViewportRequest, DeviceBackend, FileBackend,
    GitBackend, ManagementBackend, ManagementProfileSelectionRequest, MutationRequest,
    RelayStatusSummary, SidebarBackend, TerminalBackend, TerminalFrameSubscription,
    WorkspaceBackend, WorkspaceSummary,
};

macro_rules! disconnected_future {
    () => {
        Box::pin(async { Err(DisconnectedBackend::error()) })
    };
}

/// Backend used only while a remote Web/mobile client has not established an
/// authoritative desktop connection. It keeps the product shell real while
/// every business operation remains explicitly offline.
#[derive(Debug, Default)]
pub struct DisconnectedBackend;

impl DisconnectedBackend {
    pub fn facade() -> BackendFacade {
        let backend = Arc::new(Self);
        BackendFacade::new(
            BackendCapabilitySnapshot::disconnected_v1(),
            backend.clone(),
            backend.clone(),
            backend.clone(),
            backend.clone(),
            backend.clone(),
            backend.clone(),
            backend.clone(),
            backend.clone(),
            backend,
        )
    }

    fn error() -> BackendError {
        BackendError::offline(
            "remote_runtime_not_configured",
            "pair this device with the desktop runtime to use remote workflows",
        )
        .with_recovery_hint("Open device pairing from the desktop ManagementCenter")
    }
}

impl AgentBackend for DisconnectedBackend {
    fn subscribe(&self) -> BackendResult<Box<dyn BackendEventSubscription>> {
        Err(Self::error())
    }

    fn list_sessions(&self, _include_archived: bool) -> BackendFuture<'_, Vec<AgentSession>> {
        disconnected_future!()
    }

    fn open_session(&self, _session_id: VibexSessionId) -> BackendFuture<'_, AgentSession> {
        disconnected_future!()
    }

    fn create_session(
        &self,
        _request: MutationRequest<CreateAgentSessionRequest>,
    ) -> BackendFuture<'_, AgentSession> {
        disconnected_future!()
    }

    fn fetch_timeline(&self, _request: FetchTimelineRequest) -> BackendFuture<'_, TimelinePage> {
        disconnected_future!()
    }

    fn send_message(
        &self,
        _request: MutationRequest<SendAgentMessageRequest>,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        disconnected_future!()
    }

    fn continue_turn(
        &self,
        _request: MutationRequest<ContinueAgentTurnRequest>,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        disconnected_future!()
    }

    fn interrupt(&self, _request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn resolve_permission(
        &self,
        _request: MutationRequest<ResolvePermissionRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        disconnected_future!()
    }

    fn resolve_elicitation(
        &self,
        _request: MutationRequest<ResolveElicitationRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        disconnected_future!()
    }

    fn submit_ui_surface(
        &self,
        _request: MutationRequest<SubmitUiSurfaceRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        disconnected_future!()
    }

    fn dismiss_ui_surface(
        &self,
        _request: MutationRequest<DismissUiSurfaceRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        disconnected_future!()
    }

    fn read_ui_surface_html(
        &self,
        _request: ReadUiSurfaceHtmlRequest,
    ) -> BackendFuture<'_, ReadUiSurfaceHtmlResponse> {
        disconnected_future!()
    }

    fn read_ui_surface_snapshot(
        &self,
        _request: ReadUiSurfaceSnapshotRequest,
    ) -> BackendFuture<'_, ReadUiSurfaceSnapshotResponse> {
        disconnected_future!()
    }

    fn set_ui_surface_pinned(
        &self,
        _request: MutationRequest<SetUiSurfacePinnedRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        disconnected_future!()
    }

    fn proxy_mcp_app_bridge(
        &self,
        _request: McpAppBridgeRequest,
    ) -> BackendFuture<'_, McpAppBridgeResponse> {
        disconnected_future!()
    }

    fn ensure_default_agent_auth_context(
        &self,
        _request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentAuthContext> {
        disconnected_future!()
    }

    fn refresh_agent_auth_methods(
        &self,
        _request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentAuthCatalog> {
        disconnected_future!()
    }

    fn replace_user_message(
        &self,
        _request: MutationRequest<ReplaceUserMessagePayload>,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        disconnected_future!()
    }

    fn rename_session(
        &self,
        _request: MutationRequest<RenameAgentSessionRequest>,
    ) -> BackendFuture<'_, AgentSession> {
        disconnected_future!()
    }

    fn archive_session(&self, _request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn unarchive_session(
        &self,
        _request: MutationRequest<VibexSessionId>,
    ) -> BackendFuture<'_, AgentSession> {
        disconnected_future!()
    }

    fn delete_session(&self, _request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn list_runtime_options(&self) -> BackendFuture<'_, SessionRuntimeOptionCatalog> {
        disconnected_future!()
    }

    fn probe_agent_runtime_options(
        &self,
        _request: MutationRequest<AgentRuntimeOptionProbeRequest>,
    ) -> BackendFuture<'_, AgentRuntimeOptionProbeResult> {
        disconnected_future!()
    }

    fn runtime_selection(
        &self,
        _session_id: VibexSessionId,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
        disconnected_future!()
    }

    fn set_desired_runtime(
        &self,
        _request: MutationRequest<SetDesiredAgentSessionRuntimeRequest>,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
        disconnected_future!()
    }

    fn cancel_runtime_switch(
        &self,
        _request: MutationRequest<CancelAgentSessionRuntimeSwitchRequest>,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
        disconnected_future!()
    }

    fn session_token_usage(
        &self,
        _session_id: VibexSessionId,
    ) -> BackendFuture<'_, Option<vibex_core::AgentTokenUsage>> {
        disconnected_future!()
    }

    fn execute_agent_command(
        &self,
        _request: MutationRequest<AgentCommandExecuteRequest>,
    ) -> BackendFuture<'_, AgentCommandExecuteResult> {
        disconnected_future!()
    }

    fn export_session_clone_bundle(
        &self,
        _request: vibex_core::SessionCloneExportRequest,
    ) -> BackendFuture<'_, vibex_core::SessionCloneBundle> {
        disconnected_future!()
    }

    fn import_session_clone_bundle(
        &self,
        _request: MutationRequest<vibex_core::SessionCloneImportRequest>,
    ) -> BackendFuture<'_, vibex_core::SessionCloneImportResult> {
        disconnected_future!()
    }
}

impl WorkspaceBackend for DisconnectedBackend {
    fn list_workspaces(&self) -> BackendFuture<'_, Vec<WorkspaceSummary>> {
        disconnected_future!()
    }

    fn open_workspace(
        &self,
        _request: MutationRequest<OpenWorkspaceRequest>,
    ) -> BackendFuture<'_, WorkspaceSummary> {
        disconnected_future!()
    }

    fn get_workspace(&self, _workspace_id: WorkspaceId) -> BackendFuture<'_, WorkspaceSummary> {
        disconnected_future!()
    }

    fn delete_workspace(&self, _request: MutationRequest<WorkspaceId>) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn delete_project(&self, _request: MutationRequest<ProjectId>) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn ensure_temporary_session_root(&self) -> BackendFuture<'_, String> {
        disconnected_future!()
    }
}

impl SidebarBackend for DisconnectedBackend {
    fn sidebar_organization(
        &self,
    ) -> BackendFuture<'_, vibex_core::RemoteSidebarOrganizationSnapshot> {
        disconnected_future!()
    }

    fn mutate_sidebar_organization(
        &self,
        _mutation: vibex_core::RemoteSidebarOrganizationMutation,
        _expected_revision: Option<u64>,
    ) -> BackendFuture<'_, vibex_core::RemoteSidebarOrganizationSnapshot> {
        disconnected_future!()
    }
}

impl FileBackend for DisconnectedBackend {
    fn file_tree(&self, _request: FileTreeRequest) -> BackendFuture<'_, Vec<FileTreeEntry>> {
        disconnected_future!()
    }

    fn search_files(
        &self,
        _request: FileSearchRequest,
    ) -> BackendFuture<'_, Vec<FileSearchResult>> {
        disconnected_future!()
    }

    fn read_file(&self, _request: FileReadRequest) -> BackendFuture<'_, FileReadResponse> {
        disconnected_future!()
    }

    fn read_file_hex_slice(
        &self,
        _request: FileHexSliceRequest,
    ) -> BackendFuture<'_, FileHexSliceResponse> {
        disconnected_future!()
    }

    fn read_file_lines_window(
        &self,
        _request: FileLinesWindowRequest,
    ) -> BackendFuture<'_, FileLinesWindowResponse> {
        disconnected_future!()
    }

    fn read_file_bytes(
        &self,
        _workspace_id: WorkspaceId,
        _path: String,
        _max_bytes: usize,
    ) -> BackendFuture<'_, Vec<u8>> {
        disconnected_future!()
    }

    fn write_file(
        &self,
        _request: MutationRequest<FileWriteRequest>,
    ) -> BackendFuture<'_, FileReadResponse> {
        disconnected_future!()
    }

    fn create_directory(
        &self,
        _request: MutationRequest<FileMutationRequest>,
    ) -> BackendFuture<'_, FileTreeEntry> {
        disconnected_future!()
    }

    fn copy_path(
        &self,
        _request: MutationRequest<FileMutationRequest>,
    ) -> BackendFuture<'_, FileTreeEntry> {
        disconnected_future!()
    }

    fn rename_path(
        &self,
        _request: MutationRequest<FileMutationRequest>,
    ) -> BackendFuture<'_, FileTreeEntry> {
        disconnected_future!()
    }

    fn delete_path(&self, _request: MutationRequest<FileMutationRequest>) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }
}

impl GitBackend for DisconnectedBackend {
    fn git_status(&self, _workspace_id: WorkspaceId) -> BackendFuture<'_, GitStatusSummary> {
        disconnected_future!()
    }

    fn git_diff(&self, _request: GitDiffRequest) -> BackendFuture<'_, GitDiffResponse> {
        disconnected_future!()
    }

    fn git_worktree_eligibility(
        &self,
        _workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitProjectEligibility> {
        disconnected_future!()
    }

    fn git_worktree_snapshot(
        &self,
        _workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitWorktreeLifecycleSnapshot> {
        disconnected_future!()
    }

    fn git_worktree_create(
        &self,
        _request: MutationRequest<GitWorktreeCreateRequest>,
    ) -> BackendFuture<'_, GitWorktreeCreateResult> {
        disconnected_future!()
    }

    fn git_worktree_readiness(
        &self,
        _workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, Option<GitWorktreeReadinessRecord>> {
        disconnected_future!()
    }

    fn git_worktree_set_readiness(
        &self,
        _request: MutationRequest<GitWorktreeReadinessRequest>,
    ) -> BackendFuture<'_, GitWorktreeReadinessRecord> {
        disconnected_future!()
    }

    fn git_worktree_merge_plan(
        &self,
        _request: GitWorktreeMergeRequest,
    ) -> BackendFuture<'_, GitWorktreeMergePlan> {
        disconnected_future!()
    }

    fn git_worktree_merge(
        &self,
        _request: MutationRequest<GitWorktreeMergeRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        disconnected_future!()
    }

    fn git_worktree_resolve_conflict(
        &self,
        _request: MutationRequest<GitWorktreeConflictResolveRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        disconnected_future!()
    }

    fn git_worktree_stage_conflicts(
        &self,
        _request: MutationRequest<GitWorktreeConflictStageRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        disconnected_future!()
    }

    fn git_worktree_bind_assistance_session(
        &self,
        _request: MutationRequest<GitWorktreeAssistanceSessionRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        disconnected_future!()
    }

    fn git_worktree_continue_merge(
        &self,
        _request: MutationRequest<GitWorktreeOperationRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        disconnected_future!()
    }

    fn git_worktree_abort_merge(
        &self,
        _request: MutationRequest<GitWorktreeOperationRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        disconnected_future!()
    }

    fn git_worktree_archive_preflight(
        &self,
        _request: GitWorktreeArchiveRequest,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight> {
        disconnected_future!()
    }

    fn git_worktree_archive(
        &self,
        _request: MutationRequest<GitWorktreeArchiveRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        disconnected_future!()
    }

    fn git_worktree_restore_preflight(
        &self,
        _request: GitWorktreeRestoreRequest,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight> {
        disconnected_future!()
    }

    fn git_worktree_restore(
        &self,
        _request: MutationRequest<GitWorktreeRestoreRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        disconnected_future!()
    }

    fn git_worktree_discard_preflight(
        &self,
        _request: GitWorktreeDiscardRequest,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight> {
        disconnected_future!()
    }

    fn git_worktree_discard(
        &self,
        _request: MutationRequest<GitWorktreeDiscardRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        disconnected_future!()
    }

    fn stage(
        &self,
        _request: MutationRequest<GitStageRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        disconnected_future!()
    }

    fn unstage(
        &self,
        _request: MutationRequest<GitStageRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        disconnected_future!()
    }

    fn commit(
        &self,
        _request: MutationRequest<GitCommitRequest>,
    ) -> BackendFuture<'_, GitCommitResult> {
        disconnected_future!()
    }

    fn git_history(&self, _request: GitHistoryRequest) -> BackendFuture<'_, GitHistoryResponse> {
        disconnected_future!()
    }

    fn git_commit_detail(
        &self,
        _request: GitCommitDetailRequest,
    ) -> BackendFuture<'_, GitCommitDetail> {
        disconnected_future!()
    }

    fn git_branch_list(
        &self,
        _workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitBranchListResponse> {
        disconnected_future!()
    }

    fn git_worktree_rename_branch(
        &self,
        _workspace_id: WorkspaceId,
        _new_branch: String,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn git_revert(
        &self,
        _request: MutationRequest<GitStageRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        disconnected_future!()
    }

    fn git_remote_action(
        &self,
        _request: MutationRequest<GitRemoteActionRequest>,
    ) -> BackendFuture<'_, GitRemoteActionResult> {
        disconnected_future!()
    }

    fn git_merge(
        &self,
        _request: MutationRequest<GitMergeRequest>,
    ) -> BackendFuture<'_, GitMergeResult> {
        disconnected_future!()
    }

    fn git_rebase(
        &self,
        _request: MutationRequest<GitRebaseRequest>,
    ) -> BackendFuture<'_, GitRebaseResult> {
        disconnected_future!()
    }

    fn git_stash(
        &self,
        _request: MutationRequest<GitStashRequest>,
    ) -> BackendFuture<'_, GitStashResult> {
        disconnected_future!()
    }

    fn git_stash_detail(
        &self,
        _request: GitStashDetailRequest,
    ) -> BackendFuture<'_, GitStashDetail> {
        disconnected_future!()
    }
}

impl TerminalBackend for DisconnectedBackend {
    fn list_terminals(
        &self,
        _workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, Vec<TerminalSession>> {
        disconnected_future!()
    }

    fn create_terminal(
        &self,
        _request: MutationRequest<TerminalCreateRequest>,
    ) -> BackendFuture<'_, TerminalSession> {
        disconnected_future!()
    }

    fn terminal_snapshot(&self, _terminal_id: TerminalId) -> BackendFuture<'_, TerminalSnapshot> {
        disconnected_future!()
    }

    fn subscribe_terminal(
        &self,
        _terminal_id: TerminalId,
        _next_sequence: i64,
    ) -> BackendResult<Box<dyn TerminalFrameSubscription>> {
        Err(Self::error())
    }

    fn write_terminal(
        &self,
        _request: MutationRequest<TerminalWriteRequest>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn resize_terminal(
        &self,
        _request: MutationRequest<TerminalResizeRequest>,
    ) -> BackendFuture<'_, TerminalSession> {
        disconnected_future!()
    }

    fn close_terminal(
        &self,
        _request: MutationRequest<TerminalId>,
    ) -> BackendFuture<'_, TerminalSession> {
        disconnected_future!()
    }
}

/// Frame subscription for a disconnected client.
///
/// `subscribe_browser_frames` reports the shared offline error instead of
/// handing one out, exactly like the terminal seam, so this type exists for the
/// wiring that will stream frames once a connection is established. It ends
/// immediately rather than blocking because there is nothing to wait for.
pub struct DisconnectedBrowserSubscription {
    tab_id: BrowserTabId,
}

impl DisconnectedBrowserSubscription {
    /// The tab this subscription streams frames for.
    pub fn tab_id(&self) -> &BrowserTabId {
        &self.tab_id
    }
}

impl BrowserFrameSubscription for DisconnectedBrowserSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<BrowserFrameBatch>> {
        Box::pin(async { Ok(None) })
    }
}

impl BrowserBackend for DisconnectedBackend {
    fn browser_availability(&self) -> BackendFuture<'_, BrowserAvailability> {
        disconnected_future!()
    }

    fn list_browser_sessions(&self) -> BackendFuture<'_, Vec<BrowserSession>> {
        disconnected_future!()
    }

    fn browser_session_snapshot(
        &self,
        _session_id: BrowserSessionId,
    ) -> BackendFuture<'_, BrowserSessionSnapshot> {
        disconnected_future!()
    }

    fn browser_ledger(
        &self,
        _session_id: BrowserSessionId,
    ) -> BackendFuture<'_, Vec<BrowserActionRecord>> {
        disconnected_future!()
    }

    fn ensure_browser_session(
        &self,
        _request: MutationRequest<BrowserSessionOpenRequest>,
    ) -> BackendFuture<'_, BrowserSessionId> {
        disconnected_future!()
    }

    fn create_browser_tab(
        &self,
        _request: MutationRequest<BrowserTabOpenRequest>,
    ) -> BackendFuture<'_, BrowserTab> {
        disconnected_future!()
    }

    fn close_browser_tab(&self, _request: MutationRequest<BrowserTabId>) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn select_browser_tab(
        &self,
        _request: MutationRequest<BrowserTabSelection>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn subscribe_browser_frames(
        &self,
        _tab_id: BrowserTabId,
        _next_sequence: u64,
    ) -> BackendResult<Box<dyn BrowserFrameSubscription>> {
        Err(Self::error())
    }

    fn set_browser_viewport(
        &self,
        _request: MutationRequest<BrowserViewportRequest>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn send_browser_input(
        &self,
        _request: MutationRequest<BrowserInputRequest>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn resolve_browser_dialog(
        &self,
        _request: MutationRequest<BrowserDialogResolution>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn stop_browser_screencast(&self, _tab_id: BrowserTabId) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }
}

impl ManagementBackend for DisconnectedBackend {
    fn list_agents(&self, _request: AgentListRequest) -> BackendFuture<'_, AgentListResponse> {
        disconnected_future!()
    }

    fn refresh_agent_snapshot(
        &self,
        _request: AgentRefreshSnapshotRequest,
    ) -> BackendFuture<'_, AgentRefreshSnapshotResponse> {
        disconnected_future!()
    }

    fn install_managed_agent(
        &self,
        _request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentManagedInstallState> {
        disconnected_future!()
    }

    fn rollback_managed_agent(
        &self,
        _request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentManagedInstallState> {
        disconnected_future!()
    }

    fn check_managed_agent_update(
        &self,
        _request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentManagedInstallState> {
        disconnected_future!()
    }

    fn uninstall_managed_agent(
        &self,
        _request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentManagedInstallState> {
        disconnected_future!()
    }

    fn delete_agent_auth_catalog(
        &self,
        _request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn update_agent_config(
        &self,
        _request: MutationRequest<AgentUpdateConfigRequest>,
    ) -> BackendFuture<'_, AgentSnapshotEntry> {
        disconnected_future!()
    }

    fn create_custom_agent(
        &self,
        _request: MutationRequest<vibex_core::CustomAgentCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentSnapshotEntry> {
        disconnected_future!()
    }

    fn delete_custom_agent(
        &self,
        _request: MutationRequest<vibex_core::CustomAgentDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn agent_model_provider_profile_detail(
        &self,
        _request: MutationRequest<vibex_core::AgentModelProviderProfileDetailRequest>,
    ) -> BackendFuture<'_, vibex_core::ProviderProfile> {
        disconnected_future!()
    }

    fn list_profiles(&self) -> BackendFuture<'_, Vec<ProviderProfileSummary>> {
        disconnected_future!()
    }

    fn select_profile(
        &self,
        _request: MutationRequest<ManagementProfileSelectionRequest>,
    ) -> BackendFuture<'_, ProviderProfileSummary> {
        disconnected_future!()
    }

    fn list_model_provider_profiles(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::ModelProviderProfile>> {
        disconnected_future!()
    }

    fn list_model_routes(&self) -> BackendFuture<'_, Vec<vibex_core::ModelRoute>> {
        disconnected_future!()
    }

    fn list_all_agent_model_route_bindings(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentModelRouteBinding>> {
        disconnected_future!()
    }

    fn create_model_route(
        &self,
        _request: MutationRequest<vibex_core::ModelRoute>,
    ) -> BackendFuture<'_, vibex_core::ModelRoute> {
        disconnected_future!()
    }

    fn update_model_route(
        &self,
        _request: MutationRequest<vibex_core::ModelRouteUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelRoute> {
        disconnected_future!()
    }

    fn delete_model_route(
        &self,
        _request: MutationRequest<vibex_core::ModelRouteDeleteRequest>,
    ) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn bind_agent_model_route(
        &self,
        _request: MutationRequest<vibex_core::AgentModelRouteBindRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelRouteBinding> {
        disconnected_future!()
    }

    fn unbind_agent_model_route(
        &self,
        _request: MutationRequest<vibex_core::AgentModelRouteUnbindRequest>,
    ) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn set_agent_default_model_route(
        &self,
        _request: MutationRequest<vibex_core::AgentModelRouteDefaultRequest>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn get_agent_model_source_default(
        &self,
        _request: vibex_core::AgentModelSourceDefaultRequest,
    ) -> BackendFuture<'_, vibex_core::AgentModelSourceDefault> {
        disconnected_future!()
    }

    fn set_agent_model_source_default(
        &self,
        _request: MutationRequest<vibex_core::SetAgentModelSourceDefaultRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelSourceDefault> {
        disconnected_future!()
    }

    fn clear_agent_model_source_default(
        &self,
        _request: MutationRequest<vibex_core::ClearAgentModelSourceDefaultRequest>,
    ) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn model_capability_suggestion(
        &self,
        _request: vibex_core::ModelCapabilitySuggestionRequest,
    ) -> BackendFuture<'_, Option<vibex_core::GatewayCapabilitySuggestion>> {
        disconnected_future!()
    }

    fn catalog_offered_models(
        &self,
        _request: vibex_core::CatalogOfferedModelsRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::CatalogOfferedModel>> {
        disconnected_future!()
    }

    fn model_canonical_ids(
        &self,
        _request: vibex_core::ModelCanonicalIdsRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::ModelCanonicalId>> {
        disconnected_future!()
    }

    fn model_gateway_snapshot(&self) -> BackendFuture<'_, vibex_core::GatewaySnapshot> {
        disconnected_future!()
    }

    fn update_model_gateway_settings(
        &self,
        _request: MutationRequest<vibex_core::GatewaySettingsUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::GatewaySnapshot> {
        disconnected_future!()
    }

    fn add_model_provider_credential(
        &self,
        _request: MutationRequest<vibex_core::AddModelProviderCredentialRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        disconnected_future!()
    }

    fn remove_model_provider_credential(
        &self,
        _request: MutationRequest<vibex_core::RemoveModelProviderCredentialRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        disconnected_future!()
    }

    fn set_model_gateway_enabled(
        &self,
        _enabled: bool,
    ) -> BackendFuture<'_, vibex_core::GatewaySnapshot> {
        disconnected_future!()
    }

    fn set_model_gateway_agent(
        &self,
        _request: MutationRequest<vibex_core::GatewayAgentUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::GatewaySnapshot> {
        disconnected_future!()
    }

    fn answer_model_gateway_failover(
        &self,
        _prompt_id: vibex_core::RequestId,
        _answer: vibex_core::GatewayFailoverAnswer,
    ) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn model_gateway_requests(
        &self,
        _query: vibex_core::GatewayRequestQuery,
    ) -> BackendFuture<'_, Vec<vibex_core::GatewayRequestSummary>> {
        disconnected_future!()
    }

    fn model_gateway_inflight(&self) -> BackendFuture<'_, Vec<vibex_core::GatewayInflight>> {
        disconnected_future!()
    }

    fn delete_model_provider_profile(
        &self,
        _request: MutationRequest<vibex_core::ModelProviderProfileId>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn clear_model_gateway_requests(&self) -> BackendFuture<'_, usize> {
        disconnected_future!()
    }

    fn create_model_provider_profile(
        &self,
        _request: MutationRequest<vibex_core::ModelProviderProfileCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        disconnected_future!()
    }

    fn update_model_provider_profile(
        &self,
        _request: MutationRequest<vibex_core::ModelProviderProfileUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        disconnected_future!()
    }

    fn list_agent_runtime_profiles(
        &self,
        _agent_id: vibex_core::AgentId,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentRuntimeProfile>> {
        disconnected_future!()
    }

    fn create_agent_runtime_profile(
        &self,
        _request: MutationRequest<vibex_core::AgentRuntimeProfileCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentRuntimeProfile> {
        disconnected_future!()
    }

    fn update_agent_runtime_profile(
        &self,
        _request: MutationRequest<vibex_core::AgentRuntimeProfileUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentRuntimeProfile> {
        disconnected_future!()
    }

    fn list_agent_model_provider_bindings(
        &self,
        _request: vibex_core::AgentModelProviderBindingListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentModelProviderBinding>> {
        disconnected_future!()
    }

    fn create_agent_model_provider_binding(
        &self,
        _request: MutationRequest<vibex_core::AgentModelProviderBindingCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelProviderBinding> {
        disconnected_future!()
    }

    fn update_agent_model_provider_binding(
        &self,
        _request: MutationRequest<vibex_core::AgentModelProviderBindingUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelProviderBinding> {
        disconnected_future!()
    }

    fn agent_provider_projection_capability(
        &self,
        _request: vibex_core::AgentProviderProjectionCapabilityRequest,
    ) -> BackendFuture<'_, vibex_core::AgentProviderProjectionCapability> {
        disconnected_future!()
    }

    fn preview_agent_provider_projection(
        &self,
        _request: vibex_core::AgentProviderProjectionPreviewRequest,
    ) -> BackendFuture<'_, vibex_core::AgentProviderProjectionPreview> {
        disconnected_future!()
    }

    fn start_agent_runtime_probe(
        &self,
        _request: MutationRequest<vibex_core::AgentRuntimeProbeStartRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentRuntimeProbeRecord> {
        disconnected_future!()
    }

    fn get_agent_runtime_probe(
        &self,
        _probe_id: vibex_core::AgentRuntimeProbeId,
    ) -> BackendFuture<'_, Option<vibex_core::AgentRuntimeProbeRecord>> {
        disconnected_future!()
    }

    fn list_agent_runtime_probes(
        &self,
        _request: vibex_core::AgentRuntimeProbeListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentRuntimeProbeRecord>> {
        disconnected_future!()
    }

    fn cancel_agent_runtime_probe(
        &self,
        _request: MutationRequest<vibex_core::AgentRuntimeProbeCancelRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentRuntimeProbeRecord> {
        disconnected_future!()
    }

    fn mutate_provider_credential_secret(
        &self,
        _request: MutationRequest<vibex_core::ProviderCredentialSecretMutationRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        disconnected_future!()
    }

    fn get_model_provider_credential_secret(
        &self,
        _request: vibex_core::ModelProviderCredentialSecretRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderCredentialSecretResponse> {
        disconnected_future!()
    }

    fn health_summaries(&self) -> BackendFuture<'_, Vec<ProviderHealthSummary>> {
        disconnected_future!()
    }

    fn run_health_probes(
        &self,
        _request: MutationRequest<ProviderRunHealthProbesRequest>,
    ) -> BackendFuture<'_, ProviderRunHealthProbesResult> {
        disconnected_future!()
    }

    fn skills(&self) -> BackendFuture<'_, Vec<Skill>> {
        disconnected_future!()
    }

    fn create_skill(
        &self,
        _request: MutationRequest<SkillCreateRequest>,
    ) -> BackendFuture<'_, Skill> {
        disconnected_future!()
    }

    fn update_skill(
        &self,
        _request: MutationRequest<SkillUpdateRequest>,
    ) -> BackendFuture<'_, Skill> {
        disconnected_future!()
    }

    fn delete_skill(&self, _request: MutationRequest<SkillDeleteRequest>) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn set_skill_agent_matrix(
        &self,
        _request: MutationRequest<SkillSetAgentMatrixRequest>,
    ) -> BackendFuture<'_, Skill> {
        disconnected_future!()
    }

    fn skill_agent_matrix(
        &self,
        _request: SkillAgentMatrixListRequest,
    ) -> BackendFuture<'_, Vec<SkillAgentMatrix>> {
        disconnected_future!()
    }

    fn discover_skill_sources(
        &self,
        _request: SkillDiscoverRequest,
    ) -> BackendFuture<'_, SkillDiscoveryResponse> {
        disconnected_future!()
    }

    fn import_skills(
        &self,
        _request: MutationRequest<SkillImportRequest>,
    ) -> BackendFuture<'_, SkillImportResult> {
        disconnected_future!()
    }

    fn validate_skill(
        &self,
        _request: SkillValidateRequest,
    ) -> BackendFuture<'_, SkillValidationResult> {
        disconnected_future!()
    }

    fn search_skill_market(
        &self,
        _request: SkillMarketSearchRequest,
    ) -> BackendFuture<'_, SkillMarketSearchResponse> {
        disconnected_future!()
    }

    fn market_asset(&self, _icon_url: String) -> BackendFuture<'_, MarketIcon> {
        disconnected_future!()
    }

    fn skill_market_summaries(
        &self,
        _request: SkillMarketSummaryRequest,
    ) -> BackendFuture<'_, SkillMarketSummaryResponse> {
        disconnected_future!()
    }

    fn skill_market_document(
        &self,
        _request: SkillMarketDocumentRequest,
    ) -> BackendFuture<'_, SkillMarketDocument> {
        disconnected_future!()
    }

    fn install_skill_market_entry(
        &self,
        _request: MutationRequest<SkillMarketInstallRequest>,
    ) -> BackendFuture<'_, SkillMarketInstallResult> {
        disconnected_future!()
    }

    fn prompts(&self) -> BackendFuture<'_, Vec<Prompt>> {
        disconnected_future!()
    }

    fn create_prompt(
        &self,
        _request: MutationRequest<PromptCreateRequest>,
    ) -> BackendFuture<'_, Prompt> {
        disconnected_future!()
    }

    fn update_prompt(
        &self,
        _request: MutationRequest<PromptUpdateRequest>,
    ) -> BackendFuture<'_, Prompt> {
        disconnected_future!()
    }

    fn delete_prompt(
        &self,
        _request: MutationRequest<PromptDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn validate_prompt(
        &self,
        _request: PromptValidateRequest,
    ) -> BackendFuture<'_, PromptValidationResult> {
        disconnected_future!()
    }

    fn record_prompt_usage(
        &self,
        _request: MutationRequest<PromptUsageRecordRequest>,
    ) -> BackendFuture<'_, PromptUsage> {
        disconnected_future!()
    }

    fn hooks(&self) -> BackendFuture<'_, Vec<Hook>> {
        disconnected_future!()
    }

    fn create_hook(&self, _request: MutationRequest<HookCreateRequest>) -> BackendFuture<'_, Hook> {
        disconnected_future!()
    }

    fn update_hook(&self, _request: MutationRequest<HookUpdateRequest>) -> BackendFuture<'_, Hook> {
        disconnected_future!()
    }

    fn delete_hook(&self, _request: MutationRequest<HookDeleteRequest>) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn preview_hook_install(
        &self,
        _request: HookInstallPreviewRequest,
    ) -> BackendFuture<'_, HookInstallPreview> {
        disconnected_future!()
    }

    fn scheduled_tasks(
        &self,
        _request: ScheduledTaskListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::ScheduledTask>> {
        disconnected_future!()
    }

    fn create_scheduled_task(
        &self,
        _request: MutationRequest<ScheduledTaskCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        disconnected_future!()
    }

    fn update_scheduled_task(
        &self,
        _request: MutationRequest<ScheduledTaskUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        disconnected_future!()
    }

    fn set_scheduled_task_status(
        &self,
        _task_id: ScheduledTaskId,
        _paused: bool,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        disconnected_future!()
    }

    fn delete_scheduled_task(&self, _task_id: ScheduledTaskId) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn scheduled_task_runs(
        &self,
        _request: ScheduledTaskRunListRequest,
    ) -> BackendFuture<'_, Vec<ScheduledTaskRun>> {
        disconnected_future!()
    }

    fn scheduled_task_attention(
        &self,
        _request: ScheduledTaskAttentionListRequest,
    ) -> BackendFuture<'_, Vec<ScheduledTaskAttentionSummary>> {
        disconnected_future!()
    }

    fn scheduled_task_audit(
        &self,
        _request: ScheduledTaskAuditListRequest,
    ) -> BackendFuture<'_, Vec<ScheduledTaskAuditRecord>> {
        disconnected_future!()
    }

    fn claim_due_scheduled_task(
        &self,
        _task_id: ScheduledTaskId,
        _now_ms: i64,
    ) -> BackendFuture<'_, Option<ScheduledTaskRun>> {
        disconnected_future!()
    }

    fn automation_graphs(
        &self,
        _request: AutomationGraphListRequest,
    ) -> BackendFuture<'_, Vec<AutomationGraph>> {
        disconnected_future!()
    }

    fn create_automation_graph(
        &self,
        _request: MutationRequest<AutomationGraphCreateRequest>,
    ) -> BackendFuture<'_, AutomationGraph> {
        disconnected_future!()
    }

    fn update_automation_graph(
        &self,
        _request: MutationRequest<AutomationGraphUpdateRequest>,
    ) -> BackendFuture<'_, AutomationGraph> {
        disconnected_future!()
    }

    fn replace_automation_definition(
        &self,
        _request: MutationRequest<AutomationGraphDefinitionUpdateRequest>,
    ) -> BackendFuture<'_, AutomationGraph> {
        disconnected_future!()
    }

    fn set_automation_graph_status(
        &self,
        _graph_id: AutomationGraphId,
        _status: AutomationGraphStatus,
    ) -> BackendFuture<'_, AutomationGraph> {
        disconnected_future!()
    }

    fn archive_automation_graph(
        &self,
        _graph_id: AutomationGraphId,
    ) -> BackendFuture<'_, AutomationGraph> {
        disconnected_future!()
    }

    fn automation_runs(
        &self,
        _request: AutomationRunListRequest,
    ) -> BackendFuture<'_, Vec<AutomationRun>> {
        disconnected_future!()
    }

    fn automation_run_steps(
        &self,
        _request: AutomationRunStepListRequest,
    ) -> BackendFuture<'_, Vec<AutomationRunStep>> {
        disconnected_future!()
    }

    fn start_automation_run(
        &self,
        _request: MutationRequest<AutomationRunStartRequest>,
    ) -> BackendFuture<'_, AutomationRun> {
        disconnected_future!()
    }

    fn resume_automation_run(
        &self,
        _request: MutationRequest<AutomationRunResumeRequest>,
    ) -> BackendFuture<'_, AutomationRun> {
        disconnected_future!()
    }

    fn cancel_automation_run(
        &self,
        _request: MutationRequest<AutomationRunCancelRequest>,
    ) -> BackendFuture<'_, AutomationRun> {
        disconnected_future!()
    }

    fn refresh_detected_agent_versions(&self) -> BackendFuture<'_, usize> {
        disconnected_future!()
    }

    fn agent_catalog(&self) -> BackendFuture<'_, AgentCatalogListResponse> {
        disconnected_future!()
    }

    fn acp_catalog_presets(&self) -> BackendFuture<'_, AcpProviderCatalogListResponse> {
        disconnected_future!()
    }

    fn acp_profile_config(
        &self,
        _provider_profile_id: ProviderProfileId,
    ) -> BackendFuture<'_, AcpProviderConfig> {
        disconnected_future!()
    }

    fn update_acp_profile_config(
        &self,
        _request: MutationRequest<AcpProviderProfileUpdateRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        disconnected_future!()
    }

    fn preview_native_import(
        &self,
        _request: ProviderNativeImportPreviewRequest,
    ) -> BackendFuture<'_, ProviderNativeImportPreview> {
        disconnected_future!()
    }

    fn create_profile_from_import(
        &self,
        _request: MutationRequest<ProviderNativeImportCreateRequest>,
    ) -> BackendFuture<'_, ProviderNativeImportCreateResult> {
        disconnected_future!()
    }

    fn preview_native_export(
        &self,
        _request: ProviderNativeExportPreviewRequest,
    ) -> BackendFuture<'_, ProviderNativeExportPreview> {
        disconnected_future!()
    }

    fn apply_native_export(
        &self,
        _request: MutationRequest<ProviderNativeExportApplyRequest>,
    ) -> BackendFuture<'_, ProviderNativeExportApplyResult> {
        disconnected_future!()
    }

    fn rollback_native_export(
        &self,
        _request: MutationRequest<ProviderNativeExportRollbackRequest>,
    ) -> BackendFuture<'_, ProviderNativeExportRollbackResult> {
        disconnected_future!()
    }

    fn native_exports(
        &self,
        _request: ProviderNativeExportListRequest,
    ) -> BackendFuture<'_, Vec<ProviderNativeExportRecordSummary>> {
        disconnected_future!()
    }

    fn usage_summaries(
        &self,
        _request: ProviderUsageListRequest,
    ) -> BackendFuture<'_, Vec<ProviderUsageSummary>> {
        disconnected_future!()
    }

    fn management_snapshot(
        &self,
        _request: ManagementSnapshotPayload,
    ) -> BackendFuture<'_, RemoteProviderManagementSnapshot> {
        disconnected_future!()
    }

    fn export_diagnostics(
        &self,
        _request: MutationRequest<DiagnosticExportPayload>,
    ) -> BackendFuture<'_, DiagnosticExportOutcome> {
        disconnected_future!()
    }

    fn backup_create(
        &self,
        _request: MutationRequest<BackupCreatePayload>,
    ) -> BackendFuture<'_, BackupCreateOutcome> {
        disconnected_future!()
    }

    fn backup_inspect(
        &self,
        _request: BackupInspectPayload,
    ) -> BackendFuture<'_, BackupInspectOutcome> {
        disconnected_future!()
    }

    fn backup_restore(
        &self,
        _request: MutationRequest<BackupRestorePayload>,
    ) -> BackendFuture<'_, BackupRestoreOutcome> {
        disconnected_future!()
    }

    fn rc_import(
        &self,
        _request: MutationRequest<RcImportPayload>,
    ) -> BackendFuture<'_, RcImportOutcome> {
        disconnected_future!()
    }

    fn relay_status(&self) -> BackendFuture<'_, RelayStatusSummary> {
        disconnected_future!()
    }

    fn mutate_agent_model_provider_profile_secret(
        &self,
        _request: MutationRequest<AgentModelProviderProfileSecretValueUpdateRequest>,
    ) -> BackendFuture<'_, AgentModelProviderProfileSecretValueResponse> {
        disconnected_future!()
    }

    fn get_agent_model_provider_profile_secret_value(
        &self,
        _request: AgentModelProviderProfileSecretValueRequest,
    ) -> BackendFuture<'_, AgentModelProviderProfileSecretValueResponse> {
        disconnected_future!()
    }

    fn create_agent_model_provider_profile(
        &self,
        _request: MutationRequest<AgentModelProviderProfileCreateRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        disconnected_future!()
    }

    fn update_agent_model_provider_profile(
        &self,
        _request: MutationRequest<AgentModelProviderProfileUpdateRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        disconnected_future!()
    }

    fn delete_agent_model_provider_profile(
        &self,
        _request: MutationRequest<AgentModelProviderProfileDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn bind_agent_model_provider(
        &self,
        _request: MutationRequest<vibex_core::AgentModelProviderBindRequest>,
    ) -> BackendFuture<'_, vibex_core::ProviderProfile> {
        disconnected_future!()
    }

    fn agent_model_provider_display_order(
        &self,
        _request: AgentModelProviderDisplayOrderListRequest,
    ) -> BackendFuture<'_, AgentModelProviderDisplayOrderListResponse> {
        disconnected_future!()
    }

    fn set_agent_model_provider_display_order(
        &self,
        _request: MutationRequest<AgentModelProviderDisplayOrderSetRequest>,
    ) -> BackendFuture<'_, AgentModelProviderDisplayOrderSetResponse> {
        disconnected_future!()
    }

    fn test_agent_model_provider_profile(
        &self,
        _request: AgentModelProviderProfileTestRequest,
    ) -> BackendFuture<'_, AgentModelProviderProfileTestResult> {
        disconnected_future!()
    }

    fn fetch_agent_model_provider_profile_models(
        &self,
        _request: AgentModelProviderProfileFetchModelsRequest,
    ) -> BackendFuture<'_, AgentModelProviderProfileFetchModelsResponse> {
        disconnected_future!()
    }

    fn test_model_provider_credential(
        &self,
        _request: vibex_core::ModelProviderKeyTestRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderTestResult> {
        disconnected_future!()
    }

    fn test_model_provider_proxy(
        &self,
        _request: vibex_core::ModelProviderProxyTestRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderTestResult> {
        disconnected_future!()
    }

    fn probe_model_provider_endpoints(
        &self,
        _request: vibex_core::ModelProviderEndpointProbeRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderEndpointProbeResponse> {
        disconnected_future!()
    }

    fn fetch_model_provider_profile_models(
        &self,
        _request: vibex_core::ModelProviderFetchModelsRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderFetchModelsResponse> {
        disconnected_future!()
    }

    fn test_model_provider_profile(
        &self,
        _request: vibex_core::ModelProviderTestRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderTestResult> {
        disconnected_future!()
    }

    fn fetch_agent_model_provider_draft_models(
        &self,
        _request: AgentModelProviderDraftFetchModelsRequest,
    ) -> BackendFuture<'_, AgentModelProviderDraftFetchModelsResponse> {
        disconnected_future!()
    }

    fn model_catalog_status(&self) -> BackendFuture<'_, vibex_core::ModelCatalogStatus> {
        disconnected_future!()
    }

    fn refresh_model_catalog(&self) -> BackendFuture<'_, vibex_core::ModelCatalogStatus> {
        disconnected_future!()
    }

    fn capability_summaries(&self) -> BackendFuture<'_, Vec<ProviderCapabilitySummary>> {
        disconnected_future!()
    }

    fn run_capability_probes(
        &self,
        _request: MutationRequest<ProviderRunCapabilityProbesRequest>,
    ) -> BackendFuture<'_, ProviderRunCapabilityProbesResult> {
        disconnected_future!()
    }

    fn mcp_servers(&self) -> BackendFuture<'_, Vec<McpServer>> {
        disconnected_future!()
    }

    fn create_mcp_server(
        &self,
        _request: MutationRequest<McpServerCreateRequest>,
    ) -> BackendFuture<'_, McpServer> {
        disconnected_future!()
    }

    fn update_mcp_server(
        &self,
        _request: MutationRequest<McpServerUpdateRequest>,
    ) -> BackendFuture<'_, McpServer> {
        disconnected_future!()
    }

    fn delete_mcp_server(
        &self,
        _request: MutationRequest<McpServerDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn set_mcp_server_agent_matrix(
        &self,
        _request: MutationRequest<McpServerSetAgentMatrixRequest>,
    ) -> BackendFuture<'_, McpServer> {
        disconnected_future!()
    }

    fn mcp_server_agent_matrix(
        &self,
        _request: McpServerAgentMatrixListRequest,
    ) -> BackendFuture<'_, Vec<McpServerAgentMatrix>> {
        disconnected_future!()
    }

    fn discover_mcp_sources(
        &self,
        _request: McpServerDiscoverRequest,
    ) -> BackendFuture<'_, McpServerDiscoveryResponse> {
        disconnected_future!()
    }

    fn import_mcp_servers(
        &self,
        _request: MutationRequest<McpServerImportRequest>,
    ) -> BackendFuture<'_, McpServerImportResult> {
        disconnected_future!()
    }

    fn validate_mcp_server(
        &self,
        _request: McpServerValidateRequest,
    ) -> BackendFuture<'_, McpServerValidationResult> {
        disconnected_future!()
    }

    fn search_mcp_market(
        &self,
        _request: McpMarketSearchRequest,
    ) -> BackendFuture<'_, McpMarketSearchResponse> {
        disconnected_future!()
    }

    fn mcp_market_icon(&self, _entry_id: String) -> BackendFuture<'_, McpMarketIcon> {
        disconnected_future!()
    }

    fn install_mcp_market_entry(
        &self,
        _request: MutationRequest<McpMarketInstallRequest>,
    ) -> BackendFuture<'_, McpMarketInstallResult> {
        disconnected_future!()
    }
}

impl DeviceBackend for DisconnectedBackend {
    fn create_pairing_offer(
        &self,
        _request: MutationRequest<RemoteCreatePairingCodeRequest>,
    ) -> BackendFuture<'_, RemoteCreatePairingCodeResponse> {
        disconnected_future!()
    }

    fn create_pairing_offer_v2(
        &self,
        _request: MutationRequest<RemoteCreatePairingOfferRequest>,
    ) -> BackendFuture<'_, RemoteCreatePairingOfferResponse> {
        disconnected_future!()
    }

    fn cancel_pairing_offer(
        &self,
        _request: MutationRequest<RemoteCancelPairingOfferRequest>,
    ) -> BackendFuture<'_, RemotePairingOfferSummary> {
        disconnected_future!()
    }

    fn start_lan_pairing(
        &self,
        _request: MutationRequest<vibex_core::RemoteStartLanPairingRequest>,
    ) -> BackendFuture<'_, vibex_core::RemoteLanPairingWindowSnapshot> {
        disconnected_future!()
    }

    fn start_zero_config_lan_pairing(
        &self,
        _request: MutationRequest<vibex_core::RemoteStartLanPairingRequest>,
    ) -> BackendFuture<'_, vibex_core::RemoteLanPairingWindowSnapshot> {
        disconnected_future!()
    }

    fn lan_pairing_window(
        &self,
    ) -> BackendFuture<'_, Option<vibex_core::RemoteLanPairingWindowSnapshot>> {
        disconnected_future!()
    }

    fn decide_lan_pairing(
        &self,
        _request: MutationRequest<vibex_core::RemoteLanPairingDecision>,
    ) -> BackendFuture<'_, vibex_core::RemoteLanPairingWindowSnapshot> {
        disconnected_future!()
    }

    fn cancel_lan_pairing(&self) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn list_devices(&self) -> BackendFuture<'_, Vec<RemoteDeviceDetail>> {
        disconnected_future!()
    }

    fn runtime_name(&self) -> BackendFuture<'_, String> {
        disconnected_future!()
    }

    fn restore_device(
        &self,
        _request: MutationRequest<vibex_core::RemoteRestoreDeviceRequest>,
    ) -> BackendFuture<'_, RemoteDeviceDetail> {
        disconnected_future!()
    }

    fn delete_device(
        &self,
        _request: MutationRequest<vibex_core::RemoteDeleteDeviceRequest>,
    ) -> BackendFuture<'_, RemoteDeviceDetail> {
        disconnected_future!()
    }

    fn pairing_publications(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::RemotePairingPublicationSummary>> {
        disconnected_future!()
    }

    fn pairing_offer_status(
        &self,
        _request: vibex_core::RemotePairingOfferStatusRequest,
    ) -> BackendFuture<'_, vibex_core::RemotePairingOfferSummary> {
        disconnected_future!()
    }

    fn revoke_device(
        &self,
        _request: MutationRequest<RemoteRevokeDeviceRequest>,
    ) -> BackendFuture<'_, RemoteDeviceDetail> {
        disconnected_future!()
    }

    fn rename_device(
        &self,
        _request: MutationRequest<RemoteRenameDeviceRequest>,
    ) -> BackendFuture<'_, RemoteDeviceDetail> {
        disconnected_future!()
    }

    fn rename_runtime(&self, _request: MutationRequest<String>) -> BackendFuture<'_, String> {
        disconnected_future!()
    }

    fn audit_records(
        &self,
        _request: RemoteAuditListRequest,
    ) -> BackendFuture<'_, Vec<RemoteAuditRecord>> {
        disconnected_future!()
    }
}

impl crate::BotBackend for DisconnectedBackend {
    fn subscribe_bot_events(&self) -> BackendResult<Box<dyn crate::BotEventSubscription>> {
        Err(Self::error())
    }

    fn list_bots(&self, _include_archived: bool) -> BackendFuture<'_, Vec<vibex_core::BotRecord>> {
        disconnected_future!()
    }

    fn get_bot(&self, _bot_id: vibex_core::BotId) -> BackendFuture<'_, vibex_core::BotRecord> {
        disconnected_future!()
    }

    fn create_bot(
        &self,
        _request: vibex_core::CreateBotRequest,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        disconnected_future!()
    }

    fn update_bot(
        &self,
        _bot_id: vibex_core::BotId,
        _request: vibex_core::UpdateBotRequest,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        disconnected_future!()
    }

    fn delete_bot(&self, _bot_id: vibex_core::BotId) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn pause_bot(&self, _bot_id: vibex_core::BotId) -> BackendFuture<'_, vibex_core::BotRecord> {
        disconnected_future!()
    }

    fn resume_bot(&self, _bot_id: vibex_core::BotId) -> BackendFuture<'_, vibex_core::BotRecord> {
        disconnected_future!()
    }

    fn pause_all_bots(&self) -> BackendFuture<'_, usize> {
        disconnected_future!()
    }

    fn resume_all_bots(&self) -> BackendFuture<'_, usize> {
        disconnected_future!()
    }

    fn start_fresh_home_chat(&self, _bot_id: vibex_core::BotId) -> BackendFuture<'_, AgentSession> {
        disconnected_future!()
    }

    fn switch_home_session(
        &self,
        _bot_id: vibex_core::BotId,
        _session_id: VibexSessionId,
    ) -> BackendFuture<'_, AgentSession> {
        disconnected_future!()
    }

    fn create_direct_topic(
        &self,
        _bot_id: vibex_core::BotId,
        _title: Option<String>,
    ) -> BackendFuture<'_, AgentSession> {
        disconnected_future!()
    }

    fn rename_direct_topic(
        &self,
        _bot_id: vibex_core::BotId,
        _session_id: VibexSessionId,
        _title: String,
    ) -> BackendFuture<'_, AgentSession> {
        disconnected_future!()
    }

    fn archive_direct_topic(
        &self,
        _bot_id: vibex_core::BotId,
        _session_id: VibexSessionId,
        _archived: bool,
    ) -> BackendFuture<'_, AgentSession> {
        disconnected_future!()
    }

    fn delete_direct_topic(
        &self,
        _bot_id: vibex_core::BotId,
        _session_id: VibexSessionId,
    ) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn fork_btw_to_topic(
        &self,
        _bot_id: vibex_core::BotId,
        _source_session_id: VibexSessionId,
        _question: String,
        _answer: String,
    ) -> BackendFuture<'_, AgentSession> {
        disconnected_future!()
    }

    fn request_direct_context_reset(
        &self,
        _bot_id: vibex_core::BotId,
        _session_id: VibexSessionId,
    ) -> BackendFuture<'_, vibex_core::BotDirectContextResetState> {
        disconnected_future!()
    }

    fn cancel_direct_context_reset(
        &self,
        _bot_id: vibex_core::BotId,
        _session_id: VibexSessionId,
    ) -> BackendFuture<'_, vibex_core::BotDirectContextResetState> {
        disconnected_future!()
    }

    fn list_home_sessions(
        &self,
        _bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotHomeSessionSummary>> {
        disconnected_future!()
    }

    fn list_bot_sessions(
        &self,
        _bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotSessionLink>> {
        disconnected_future!()
    }

    fn send_bot_message(
        &self,
        _request: vibex_core::SendBotMessageRequest,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        disconnected_future!()
    }

    fn get_bot_status(
        &self,
        _bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, vibex_core::BotStatusSnapshot> {
        disconnected_future!()
    }

    fn list_bot_statuses(&self) -> BackendFuture<'_, Vec<vibex_core::BotStatusSnapshot>> {
        disconnected_future!()
    }

    fn list_needs_you(
        &self,
        _bot_id: Option<vibex_core::BotId>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotNeedsYouEntry>> {
        disconnected_future!()
    }

    fn mark_inbox_state(
        &self,
        _bot_id: vibex_core::BotId,
        _item_key: String,
        _state: vibex_core::BotInboxMarkState,
    ) -> BackendFuture<'_, vibex_core::BotInboxMark> {
        disconnected_future!()
    }

    fn memory_snapshot(
        &self,
        _bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, vibex_core::BotMemorySnapshot> {
        disconnected_future!()
    }

    fn save_memory(
        &self,
        _request: vibex_core::SaveBotMemoryRequest,
    ) -> BackendFuture<'_, vibex_core::BotMemoryJournalEntry> {
        disconnected_future!()
    }

    fn forget_memory(
        &self,
        _request: vibex_core::ForgetBotMemoryRequest,
    ) -> BackendFuture<'_, Option<vibex_core::BotMemoryJournalEntry>> {
        disconnected_future!()
    }

    fn undo_memory(
        &self,
        _bot_id: vibex_core::BotId,
        _entry_id: String,
    ) -> BackendFuture<'_, vibex_core::BotMemoryJournalEntry> {
        disconnected_future!()
    }

    fn resolve_soul_drift(
        &self,
        _bot_id: vibex_core::BotId,
        _resolution: vibex_core::BotSoulDriftResolution,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        disconnected_future!()
    }

    fn list_items(
        &self,
        _bot_id: vibex_core::BotId,
        _include_closed: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotItem>> {
        disconnected_future!()
    }

    fn snooze_item(
        &self,
        _item_id: vibex_core::BotItemId,
        _until_ms: i64,
    ) -> BackendFuture<'_, vibex_core::BotItem> {
        disconnected_future!()
    }

    fn dismiss_item(
        &self,
        _item_id: vibex_core::BotItemId,
    ) -> BackendFuture<'_, vibex_core::BotItem> {
        disconnected_future!()
    }

    fn accept_offer(
        &self,
        _bot_id: vibex_core::BotId,
        _offer_key: String,
        _grant_project_id: Option<ProjectId>,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        disconnected_future!()
    }

    fn dismiss_offer(
        &self,
        _bot_id: vibex_core::BotId,
        _offer_key: String,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        disconnected_future!()
    }

    fn list_waits(
        &self,
        _bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotWait>> {
        disconnected_future!()
    }

    fn cancel_wait(&self, _wait_id: vibex_core::BotWaitId) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn hand_over_workspace(
        &self,
        _request: vibex_core::HandOverWorkspaceRequest,
    ) -> BackendFuture<'_, vibex_core::HandOverWorkspaceResult> {
        disconnected_future!()
    }

    fn hand_over_session(
        &self,
        _request: vibex_core::HandOverSessionRequest,
    ) -> BackendFuture<'_, vibex_core::HandOverSessionResult> {
        disconnected_future!()
    }

    fn release_managed_session(
        &self,
        _bot_id: vibex_core::BotId,
        _session_id: vibex_core::VibexSessionId,
    ) -> BackendFuture<'_, Option<vibex_core::BotManagedSessionRecord>> {
        disconnected_future!()
    }

    fn resume_managed_session(
        &self,
        _bot_id: vibex_core::BotId,
        _session_id: vibex_core::VibexSessionId,
    ) -> BackendFuture<'_, vibex_core::BotManagedSessionRecord> {
        disconnected_future!()
    }

    fn list_managed_sessions(
        &self,
        _bot_id: Option<vibex_core::BotId>,
        _include_released: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotManagedSessionSummary>> {
        disconnected_future!()
    }

    fn update_item_status(
        &self,
        _item_id: vibex_core::BotItemId,
        _status: vibex_core::BotItemStatus,
        _summary: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotItem> {
        disconnected_future!()
    }

    fn get_today_digest(
        &self,
        _bot_id: Option<vibex_core::BotId>,
        _window_hours: Option<u32>,
    ) -> BackendFuture<'_, vibex_core::BotTodayDigest> {
        disconnected_future!()
    }

    fn run_tidy_up(
        &self,
        _bot_id: vibex_core::BotId,
        _proposal: vibex_core::BotTidyUpProposal,
    ) -> BackendFuture<'_, vibex_core::BotTidyUpOutcome> {
        disconnected_future!()
    }

    fn list_suggestions(
        &self,
        _bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotUpNextSuggestion>> {
        disconnected_future!()
    }

    fn update_suggestion(
        &self,
        _bot_id: vibex_core::BotId,
        _suggestion_id: String,
        _status: vibex_core::BotSuggestionStatus,
    ) -> BackendFuture<'_, vibex_core::BotUpNextSuggestion> {
        disconnected_future!()
    }

    fn ask_btw(
        &self,
        _request: vibex_core::BotBtwRequest,
    ) -> BackendFuture<'_, vibex_core::BotBtwResponse> {
        disconnected_future!()
    }

    fn export_bundle(
        &self,
        _bot_id: vibex_core::BotId,
        _include_memory: bool,
    ) -> BackendFuture<'_, vibex_core::BotExportBundleResult> {
        disconnected_future!()
    }

    fn import_bundle(
        &self,
        _archive_base64: String,
        _name_override: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        disconnected_future!()
    }

    fn collaborate_between_bots(
        &self,
        _request: vibex_core::BotPeerCollaborationRequest,
    ) -> BackendFuture<'_, vibex_core::BotPeerCollaborationOutcome> {
        disconnected_future!()
    }

    fn create_bot_room(
        &self,
        _request: vibex_core::CreateBotRoomRequest,
    ) -> BackendFuture<'_, vibex_core::BotRoomRecord> {
        disconnected_future!()
    }

    fn update_bot_room(
        &self,
        _request: vibex_core::UpdateBotRoomRequest,
    ) -> BackendFuture<'_, vibex_core::BotRoomRecord> {
        disconnected_future!()
    }

    fn delete_bot_room(&self, _room_id: String) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn list_bot_rooms(&self) -> BackendFuture<'_, Vec<vibex_core::BotRoomRecord>> {
        disconnected_future!()
    }

    fn list_bot_room_messages(
        &self,
        _room_id: String,
        _limit: Option<usize>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRoomMessage>> {
        disconnected_future!()
    }

    fn route_bot_room_message(
        &self,
        _room_id: String,
        _sender_label: String,
        _text: String,
        _peer_requested_bot_ids: Vec<vibex_core::BotId>,
    ) -> BackendFuture<'_, vibex_core::BotRoomRouteOutcome> {
        disconnected_future!()
    }

    fn list_bot_routines(
        &self,
        _bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::ScheduledTask>> {
        disconnected_future!()
    }

    fn create_bot_routine(
        &self,
        _request: vibex_core::CreateBotRoutineRequest,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        disconnected_future!()
    }

    fn set_bot_routine_paused(
        &self,
        _task_id: vibex_core::ScheduledTaskId,
        _paused: bool,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        disconnected_future!()
    }

    fn delete_bot_routine(
        &self,
        _task_id: vibex_core::ScheduledTaskId,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        disconnected_future!()
    }

    fn run_dream_distillation(
        &self,
        _bot_id: vibex_core::BotId,
        _apply_immediately: bool,
    ) -> BackendFuture<'_, vibex_core::BotDreamReport> {
        disconnected_future!()
    }

    fn list_peer_instances(&self) -> BackendFuture<'_, Vec<vibex_core::PeerInstanceSummary>> {
        disconnected_future!()
    }

    fn upsert_peer_instance(
        &self,
        _request: vibex_core::UpsertPeerInstanceRequest,
    ) -> BackendFuture<'_, vibex_core::PeerInstanceRecord> {
        disconnected_future!()
    }

    fn remove_peer_instance(&self, _instance_id: String) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn list_remote_grants(
        &self,
        _bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRemoteGrant>> {
        disconnected_future!()
    }

    fn set_remote_grant(
        &self,
        _request: vibex_core::SetBotRemoteGrantRequest,
    ) -> BackendFuture<'_, vibex_core::BotRemoteGrant> {
        disconnected_future!()
    }

    fn remove_remote_grant(&self, _grant_id: String) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn set_bot_peer_link_preset(
        &self,
        _bot_id: vibex_core::BotId,
        _preset: vibex_core::BotPeerLinkPreset,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        disconnected_future!()
    }

    fn list_bot_peer_link_overrides(
        &self,
        _bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotPeerLinkOverride>> {
        disconnected_future!()
    }

    fn upsert_bot_peer_link_override(
        &self,
        _request: vibex_core::UpsertBotPeerLinkOverrideRequest,
    ) -> BackendFuture<'_, vibex_core::BotPeerLinkOverride> {
        disconnected_future!()
    }

    fn remove_bot_peer_link_override(
        &self,
        _bot_id: vibex_core::BotId,
        _instance_id: String,
    ) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn list_peer_inbound_collaborations(
        &self,
        _bot_id: vibex_core::BotId,
        _include_terminal: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotPeerInboundCollaborationRecord>> {
        disconnected_future!()
    }

    fn resolve_peer_inbound_collaboration(
        &self,
        _collaboration_id: String,
        _action: vibex_core::ResolvePeerInboundAction,
    ) -> BackendFuture<'_, vibex_core::BotPeerInboundCollaborationRecord> {
        disconnected_future!()
    }

    fn cancel_peer_collaboration(
        &self,
        _delegation_id: String,
    ) -> BackendFuture<'_, vibex_core::BotRemoteDelegationRecord> {
        disconnected_future!()
    }

    fn approve_outbound_peer_consensus(
        &self,
        _delegation_id: String,
        _approved: bool,
    ) -> BackendFuture<'_, vibex_core::BotRemoteDelegationRecord> {
        disconnected_future!()
    }

    fn promote_peer_collaboration_to_room(
        &self,
        _delegation_id: String,
        _title: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotRoomRecord> {
        disconnected_future!()
    }

    fn list_bot_room_shared_items(
        &self,
        _room_id: String,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRoomSharedItemRecord>> {
        disconnected_future!()
    }

    fn upsert_bot_room_shared_item(
        &self,
        _request: vibex_core::UpsertBotRoomSharedItemRequest,
    ) -> BackendFuture<'_, vibex_core::BotRoomSharedItemRecord> {
        disconnected_future!()
    }

    fn delete_bot_room_shared_item(
        &self,
        _room_id: String,
        _item_id: String,
    ) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn list_remote_delegations(
        &self,
        _bot_id: Option<vibex_core::BotId>,
        _include_terminal: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRemoteDelegationRecord>> {
        disconnected_future!()
    }

    fn resolve_remote_approval(
        &self,
        _local_approval_id: String,
        _response: vibex_core::PermissionResponseKind,
        _note: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotRemoteApprovalRecord> {
        disconnected_future!()
    }

    fn read_remote_delegation_timeline(
        &self,
        _delegation_id: String,
        _after_sequence: Option<i64>,
        _limit: Option<u32>,
    ) -> BackendFuture<'_, vibex_core::TimelinePage> {
        disconnected_future!()
    }

    fn list_remote_discoverable_peer_bots(
        &self,
        _instance_id: String,
    ) -> BackendFuture<'_, Vec<vibex_core::DiscoverablePeerBotSummary>> {
        disconnected_future!()
    }

    fn list_peer_workspaces(
        &self,
        _instance_id: String,
    ) -> BackendFuture<'_, Vec<vibex_core::PeerWorkspaceSummary>> {
        disconnected_future!()
    }

    fn list_peer_direct_messages(
        &self,
        _instance_id: String,
        _remote_bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::PeerDirectChatMessage>> {
        disconnected_future!()
    }

    fn send_peer_direct_message(
        &self,
        _request: vibex_core::SendPeerDirectChatRequest,
    ) -> BackendFuture<'_, vibex_core::PeerDirectChatMessage> {
        disconnected_future!()
    }

    fn clear_peer_direct_messages(
        &self,
        _instance_id: String,
        _remote_bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, usize> {
        disconnected_future!()
    }

    fn list_inbound_peer_links(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::InboundPeerLinkSummary>> {
        disconnected_future!()
    }

    fn push_reciprocal_peer_link(
        &self,
        _instance_id: String,
        _pairing_link: String,
        _sender_display_name: Option<String>,
        _default_preset: vibex_core::BotPeerLinkPreset,
    ) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn list_cloud_assistant_connectors(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantConnectorSummary>> {
        disconnected_future!()
    }

    fn list_cloud_assistant_accounts(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantAccountView>> {
        disconnected_future!()
    }

    fn connect_cloud_assistant(
        &self,
        _request: vibex_core::CloudAssistantConnectRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantConnectResult> {
        disconnected_future!()
    }

    fn reconnect_cloud_assistant(
        &self,
        _request: vibex_core::CloudAssistantReconnectRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantAccountView> {
        disconnected_future!()
    }

    fn disconnect_cloud_assistant(
        &self,
        _account_id: vibex_core::CloudAssistantAccountId,
    ) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn update_cloud_assistant_account(
        &self,
        _request: vibex_core::CloudAssistantAccountUpdateRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantAccountView> {
        disconnected_future!()
    }

    fn list_cloud_assistant_conversations(
        &self,
        _account_id: vibex_core::CloudAssistantAccountId,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantConversationView>> {
        disconnected_future!()
    }

    fn open_cloud_assistant_conversation(
        &self,
        _request: vibex_core::CloudAssistantOpenConversationRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantOpenConversationResult> {
        disconnected_future!()
    }

    fn retry_cloud_assistant_sync(
        &self,
        _account_id: vibex_core::CloudAssistantAccountId,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantAccountView> {
        disconnected_future!()
    }

    fn cancel_cloud_assistant_turn(
        &self,
        _account_id: vibex_core::CloudAssistantAccountId,
        _session_id: Option<vibex_core::VibexSessionId>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn list_cloud_assistant_handoffs(
        &self,
        _bot_id: Option<vibex_core::BotId>,
        _active_only: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantHandoffRecord>> {
        disconnected_future!()
    }

    fn resolve_cloud_assistant_approval(
        &self,
        _request: vibex_core::CloudAssistantResolveApprovalRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantApprovalTicket> {
        disconnected_future!()
    }

    fn resolve_cloud_assistant_handoff_consent(
        &self,
        _request: vibex_core::CloudAssistantResolveHandoffConsentRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantHandoffRecord> {
        disconnected_future!()
    }

    fn cancel_cloud_assistant_handoff(
        &self,
        _handoff_id: String,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantHandoffRecord> {
        disconnected_future!()
    }

    fn list_cloud_assistant_handoff_grants(
        &self,
        _target_account_id: Option<vibex_core::CloudAssistantAccountId>,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantHandoffGrant>> {
        disconnected_future!()
    }

    fn update_cloud_assistant_handoff_grant(
        &self,
        _request: vibex_core::CloudAssistantHandoffGrantRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantHandoffGrant> {
        disconnected_future!()
    }
}

impl crate::ForgeBackend for DisconnectedBackend {
    fn probe_readiness(
        &self,
        _workspace_id: vibex_core::WorkspaceId,
    ) -> BackendFuture<
        '_,
        (
            vibex_core::ForgeReadiness,
            vibex_core::ForgeCapabilities,
            Option<vibex_core::ForgeRepoRef>,
        ),
    > {
        disconnected_future!()
    }

    fn bind_workspace_account(
        &self,
        _workspace_id: vibex_core::WorkspaceId,
        _account_login: Option<String>,
    ) -> BackendFuture<'_, vibex_core::ForgeWorkspaceBinding> {
        disconnected_future!()
    }

    fn discover_conventions(
        &self,
        _workspace_id: vibex_core::WorkspaceId,
        _changed_paths: Vec<String>,
    ) -> BackendFuture<'_, vibex_core::ForgeRepoConventions> {
        disconnected_future!()
    }

    fn get_branch_status(
        &self,
        _workspace_id: vibex_core::WorkspaceId,
        _branch_override: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BranchForgeStatus> {
        disconnected_future!()
    }

    fn list_change_requests(
        &self,
        _query: vibex_core::ChangeRequestListQuery,
    ) -> BackendFuture<'_, vibex_core::ChangeRequestPage> {
        disconnected_future!()
    }

    fn get_change_request_detail(
        &self,
        _workspace_id: Option<vibex_core::WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _number: u64,
    ) -> BackendFuture<'_, vibex_core::ChangeRequestDetail> {
        disconnected_future!()
    }

    fn get_change_request_diff(
        &self,
        _workspace_id: Option<vibex_core::WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _number: u64,
        _head_sha: Option<String>,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeDiffFile>> {
        disconnected_future!()
    }

    fn list_issues(
        &self,
        _query: vibex_core::IssueListQuery,
    ) -> BackendFuture<'_, vibex_core::IssuePage> {
        disconnected_future!()
    }

    fn get_issue_detail(
        &self,
        _workspace_id: Option<vibex_core::WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _number: u64,
    ) -> BackendFuture<'_, vibex_core::ForgeIssueDetail> {
        disconnected_future!()
    }

    fn list_ci_runs(
        &self,
        _query: vibex_core::CiRunListQuery,
    ) -> BackendFuture<'_, vibex_core::CiRunPage> {
        disconnected_future!()
    }

    fn list_ci_run_jobs(
        &self,
        _workspace_id: Option<vibex_core::WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _run_id: u64,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeCiJob>> {
        disconnected_future!()
    }

    fn get_failed_log_tail(
        &self,
        _workspace_id: Option<vibex_core::WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _run_id: u64,
        _max_bytes: usize,
    ) -> BackendFuture<'_, vibex_core::RedactedLogTail> {
        disconnected_future!()
    }

    fn list_releases(
        &self,
        _workspace_id: Option<vibex_core::WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeReleaseSummary>> {
        disconnected_future!()
    }

    fn get_release(
        &self,
        _workspace_id: Option<vibex_core::WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _tag_name: String,
    ) -> BackendFuture<'_, vibex_core::ForgeReleaseDetail> {
        disconnected_future!()
    }

    fn create_change_request(
        &self,
        _idempotency_key: String,
        _input: vibex_core::CreateChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn submit_review(
        &self,
        _idempotency_key: String,
        _input: vibex_core::SubmitReviewInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn reply_review_thread(
        &self,
        _idempotency_key: String,
        _input: vibex_core::ReplyReviewThreadInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn set_review_thread_resolved(
        &self,
        _idempotency_key: String,
        _input: vibex_core::SetReviewThreadResolvedInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn merge_change_request(
        &self,
        _idempotency_key: String,
        _input: vibex_core::MergeChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn post_comment(
        &self,
        _idempotency_key: String,
        _input: vibex_core::PostCommentInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn create_issue(
        &self,
        _idempotency_key: String,
        _input: vibex_core::CreateIssueInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn update_forge_entity(
        &self,
        _idempotency_key: String,
        _input: vibex_core::UpdateForgeEntityInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn set_issue_state(
        &self,
        _idempotency_key: String,
        _input: vibex_core::SetIssueStateInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn update_project_item_status(
        &self,
        _idempotency_key: String,
        _input: vibex_core::UpdateProjectItemStatusInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn add_project_draft_issue(
        &self,
        _idempotency_key: String,
        _input: vibex_core::AddProjectDraftIssueInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn rerun_ci(
        &self,
        _idempotency_key: String,
        _input: vibex_core::RerunCiInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn add_review_draft(
        &self,
        _repo_key: String,
        _pr_number: u64,
        _head_sha: String,
        _file_path: String,
        _line_number: Option<u32>,
        _side: Option<String>,
        _body: String,
    ) -> BackendFuture<'_, vibex_core::ForgeReviewDraft> {
        disconnected_future!()
    }

    fn list_review_drafts(
        &self,
        _repo_key: String,
        _pr_number: u64,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeReviewDraft>> {
        disconnected_future!()
    }

    fn delete_review_draft(&self, _draft_id: String) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn set_file_viewed(
        &self,
        _repo_key: String,
        _pr_number: u64,
        _head_sha: String,
        _file_path: String,
        _viewed: bool,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn link_session(
        &self,
        _input: vibex_core::LinkSessionForgeInput,
    ) -> BackendFuture<'_, vibex_core::SessionForgeLink> {
        disconnected_future!()
    }

    fn list_session_links(
        &self,
        _session_id: vibex_core::VibexSessionId,
    ) -> BackendFuture<'_, Vec<vibex_core::SessionForgeLink>> {
        disconnected_future!()
    }

    fn dismiss_session_link(&self, _link_id: String) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn list_pending_cleanup_offers(&self) -> BackendFuture<'_, Vec<vibex_core::MergeCleanupOffer>> {
        disconnected_future!()
    }

    fn decide_cleanup_offer(
        &self,
        _input: vibex_core::MergeCleanupDecisionInput,
    ) -> BackendFuture<'_, vibex_core::MergeCleanupOffer> {
        disconnected_future!()
    }

    fn dispatch_issue_to_bot(
        &self,
        _input: vibex_core::DispatchIssueToBotInput,
    ) -> BackendFuture<'_, vibex_core::DispatchedBotItemSummary> {
        disconnected_future!()
    }

    fn list_project_boards(
        &self,
        _workspace_id: Option<vibex_core::WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeProjectBoard>> {
        disconnected_future!()
    }

    fn close_change_request(
        &self,
        _idempotency_key: String,
        _input: vibex_core::CloseChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn preview_pr(
        &self,
        _input: vibex_core::PreviewPrInput,
    ) -> BackendFuture<'_, vibex_core::PreviewPrOutcome> {
        disconnected_future!()
    }

    fn teardown_pr_preview(
        &self,
        _input: vibex_core::TeardownPrPreviewInput,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn reconcile_unknown_ledger(
        &self,
    ) -> BackendFuture<'_, vibex_core::ForgeLedgerReconcileSummary> {
        disconnected_future!()
    }

    fn list_repo_labels(
        &self,
        _workspace_id: Option<WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeRepoLabel>> {
        disconnected_future!()
    }

    fn add_reaction(
        &self,
        _idempotency_key: String,
        _input: vibex_core::AddForgeReactionInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn list_repo_stewards(&self) -> BackendFuture<'_, Vec<vibex_core::RepoStewardBinding>> {
        disconnected_future!()
    }

    fn bind_repo_steward(
        &self,
        _input: vibex_core::BindRepoStewardInput,
    ) -> BackendFuture<'_, vibex_core::BindRepoStewardOutcome> {
        disconnected_future!()
    }

    fn unbind_repo_steward(&self, _repo_key: String) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn set_repo_steward_enabled(
        &self,
        _repo_key: String,
        _enabled: bool,
    ) -> BackendFuture<'_, Option<vibex_core::RepoStewardBinding>> {
        disconnected_future!()
    }

    fn set_bot_repo_grant(
        &self,
        _input: vibex_core::SetBotRepoGrantInput,
    ) -> BackendFuture<'_, vibex_core::BotForgeRepoGrant> {
        disconnected_future!()
    }

    fn list_bot_repo_grants(
        &self,
        _bot_id: Option<vibex_core::BotId>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotForgeRepoGrant>> {
        disconnected_future!()
    }

    fn list_automation_runs(
        &self,
        _repo_key: Option<String>,
        _limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeAutomationRun>> {
        disconnected_future!()
    }

    fn run_ai_pr_review(
        &self,
        _input: vibex_core::RunAiPrReviewInput,
    ) -> BackendFuture<'_, vibex_core::AiPrReviewOutcome> {
        disconnected_future!()
    }

    fn draft_change_request_description(
        &self,
        _input: vibex_core::DraftChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::DraftChangeRequestOutcome> {
        disconnected_future!()
    }

    fn list_steward_workflows(
        &self,
        _repo_key: Option<String>,
        _active_only: bool,
        _limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeStewardWorkflow>> {
        disconnected_future!()
    }

    fn list_github_app_profiles(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeGitHubAppProfile>> {
        disconnected_future!()
    }

    fn save_github_app_profile(
        &self,
        _input: vibex_core::SaveForgeGitHubAppProfileInput,
    ) -> BackendFuture<'_, vibex_core::SaveForgeGitHubAppProfileOutcome> {
        disconnected_future!()
    }

    fn delete_github_app_profile(&self, _profile_id: String) -> BackendFuture<'_, bool> {
        disconnected_future!()
    }

    fn resolve_github_app_installation(
        &self,
        _profile_id: String,
        _repo: vibex_core::ForgeRepoRef,
    ) -> BackendFuture<'_, vibex_core::ResolveGitHubAppInstallationOutcome> {
        disconnected_future!()
    }

    fn list_workflows(
        &self,
        _workspace_id: Option<WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeWorkflowDefinition>> {
        disconnected_future!()
    }

    fn dispatch_workflow(
        &self,
        _idempotency_key: String,
        _input: vibex_core::DispatchWorkflowInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn cancel_ci_run(
        &self,
        _idempotency_key: String,
        _input: vibex_core::CancelCiRunInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }

    fn list_check_annotations(
        &self,
        _workspace_id: Option<WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _run_id: u64,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeCheckAnnotation>> {
        disconnected_future!()
    }

    fn triage_ci_run(
        &self,
        _input: vibex_core::TriageCiRunInput,
    ) -> BackendFuture<'_, vibex_core::CiTriageOutcome> {
        disconnected_future!()
    }

    fn create_release_draft(
        &self,
        _idempotency_key: String,
        _input: vibex_core::CreateReleaseDraftInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        disconnected_future!()
    }
}

impl crate::PluginBackend for DisconnectedBackend {
    fn list_installed_plugins(&self) -> BackendFuture<'_, vibex_core::PluginInstalledListResponse> {
        disconnected_future!()
    }

    fn get_plugin_detail(
        &self,
        _request: vibex_core::PluginDetailRequest,
    ) -> BackendFuture<'_, vibex_core::PluginDetailResponse> {
        disconnected_future!()
    }

    fn set_plugin_enabled(
        &self,
        _request: MutationRequest<vibex_core::PluginSetEnabledRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        disconnected_future!()
    }

    fn set_plugin_settings(
        &self,
        _request: MutationRequest<vibex_core::PluginSettingsUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        disconnected_future!()
    }

    fn set_plugin_secret(
        &self,
        _request: MutationRequest<vibex_core::PluginSecretSetRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginSecretStatus> {
        disconnected_future!()
    }

    fn set_plugin_permissions(
        &self,
        _request: MutationRequest<vibex_core::PluginPermissionsUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        disconnected_future!()
    }

    fn set_plugin_auto_update(
        &self,
        _request: MutationRequest<vibex_core::PluginAutoUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        disconnected_future!()
    }

    fn set_plugin_tools_exposed(
        &self,
        _request: MutationRequest<vibex_core::PluginToolsExposedRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        disconnected_future!()
    }

    fn mark_plugins_kept(
        &self,
        _request: MutationRequest<vibex_core::PluginBatchIdsRequest>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn batch_disable_plugins(
        &self,
        _request: MutationRequest<vibex_core::PluginBatchIdsRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginBatchResult> {
        disconnected_future!()
    }

    fn batch_uninstall_plugins(
        &self,
        _request: MutationRequest<vibex_core::PluginBatchIdsRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginBatchResult> {
        disconnected_future!()
    }

    fn search_plugin_market(
        &self,
        _request: vibex_core::PluginMarketSearchRequest,
    ) -> BackendFuture<'_, vibex_core::PluginMarketSearchResponse> {
        disconnected_future!()
    }

    fn get_plugin_market_detail(
        &self,
        _request: vibex_core::PluginMarketDetailRequest,
    ) -> BackendFuture<'_, vibex_core::PluginMarketDetail> {
        disconnected_future!()
    }

    fn get_plugin_market_icon(
        &self,
        _plugin_id: vibex_core::PluginId,
    ) -> BackendFuture<'_, MarketIcon> {
        disconnected_future!()
    }

    fn inspect_plugin_install(
        &self,
        _request: vibex_core::PluginInstallInspectRequest,
    ) -> BackendFuture<'_, vibex_core::PluginInstallPlan> {
        disconnected_future!()
    }

    fn install_plugin(
        &self,
        _request: MutationRequest<vibex_core::PluginInstallRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        disconnected_future!()
    }

    fn check_plugin_updates(&self) -> BackendFuture<'_, vibex_core::PluginUpdateCheckResponse> {
        disconnected_future!()
    }

    fn update_plugin(
        &self,
        _request: MutationRequest<vibex_core::PluginUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        disconnected_future!()
    }

    fn switch_plugin_version(
        &self,
        _request: MutationRequest<vibex_core::PluginSwitchVersionRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        disconnected_future!()
    }

    fn pin_plugin_version(
        &self,
        _request: MutationRequest<vibex_core::PluginPinVersionRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        disconnected_future!()
    }

    fn uninstall_plugin(
        &self,
        _request: MutationRequest<vibex_core::PluginUninstallRequest>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn check_local_plugin(
        &self,
        _request: vibex_core::PluginLocalCheckRequest,
    ) -> BackendFuture<'_, vibex_core::PluginCheckReport> {
        disconnected_future!()
    }

    fn attach_local_plugin(
        &self,
        _request: MutationRequest<vibex_core::PluginLocalAttachRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        disconnected_future!()
    }

    fn preview_plugin_theme(
        &self,
        _request: vibex_core::PluginThemePreviewRequest,
    ) -> BackendFuture<'_, vibex_core::PluginThemePreviewPayload> {
        disconnected_future!()
    }

    fn get_publisher_account(
        &self,
    ) -> BackendFuture<'_, Option<vibex_core::PluginPublisherAccount>> {
        disconnected_future!()
    }

    fn start_publisher_device_auth(
        &self,
    ) -> BackendFuture<'_, vibex_core::PluginPublisherDeviceAuthChallenge> {
        disconnected_future!()
    }

    fn poll_publisher_device_auth(
        &self,
        _request: vibex_core::PluginPublisherDeviceAuthPollRequest,
    ) -> BackendFuture<'_, vibex_core::PluginPublisherDeviceAuthStatus> {
        disconnected_future!()
    }

    fn sign_out_publisher(&self, _request: MutationRequest<()>) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn list_my_published_plugins(&self) -> BackendFuture<'_, vibex_core::PublishedPluginsResponse> {
        disconnected_future!()
    }

    fn publish_plugin(
        &self,
        _request: MutationRequest<vibex_core::PluginPublishRequest>,
    ) -> BackendFuture<'_, vibex_core::PublishedPluginVersion> {
        disconnected_future!()
    }

    fn set_published_visibility(
        &self,
        _request: MutationRequest<vibex_core::PluginVisibilityRequest>,
    ) -> BackendFuture<'_, vibex_core::PublishedPluginSummary> {
        disconnected_future!()
    }

    fn withdraw_published_version(
        &self,
        _request: MutationRequest<vibex_core::PluginWithdrawVersionRequest>,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn fetch_plugin_ui_bundle(
        &self,
        _request: vibex_core::PluginUiBundleRequest,
    ) -> BackendFuture<'_, vibex_core::PluginUiBundleBytes> {
        disconnected_future!()
    }
}

impl crate::PhoneBackend for DisconnectedBackend {
    fn list_phone_devices(&self) -> BackendFuture<'_, Vec<vibex_core::PhoneDeviceInfo>> {
        disconnected_future!()
    }
}

impl crate::ComputerBackend for DisconnectedBackend {
    fn computer_availability(&self) -> BackendFuture<'_, vibex_core::ComputerAvailability> {
        disconnected_future!()
    }
}

impl crate::PdfBackend for DisconnectedBackend {
    fn open_pdf_session(
        &self,
        _req: vibex_core::OpenPdfSessionRequest,
    ) -> BackendFuture<'_, vibex_core::PdfDocumentSnapshot> {
        disconnected_future!()
    }

    fn render_pdf_page(
        &self,
        _req: vibex_core::RenderPdfPageRequest,
    ) -> BackendFuture<'_, vibex_core::PdfRenderedPage> {
        disconnected_future!()
    }

    fn close_pdf_session(&self, _session_id: vibex_core::PdfSessionId) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }
}

impl crate::DataBackend for DisconnectedBackend {
    fn open_data_session(
        &self,
        _req: vibex_core::OpenDataSessionRequest,
    ) -> BackendFuture<'_, vibex_core::DataDocumentSnapshot> {
        disconnected_future!()
    }

    fn read_data_viewport(
        &self,
        _req: vibex_core::ReadDataViewportRequest,
    ) -> BackendFuture<'_, vibex_core::DataViewport> {
        disconnected_future!()
    }

    fn execute_data_sql(
        &self,
        _req: vibex_core::ExecuteDataSqlRequest,
    ) -> BackendFuture<'_, vibex_core::DataSqlQueryResult> {
        disconnected_future!()
    }

    fn update_data_cells(
        &self,
        _req: vibex_core::UpdateDataCellsRequest,
    ) -> BackendFuture<'_, vibex_core::DataDocumentSnapshot> {
        disconnected_future!()
    }

    fn save_data_document(
        &self,
        _req: vibex_core::SaveDataDocumentRequest,
    ) -> BackendFuture<'_, vibex_core::DataDocumentSnapshot> {
        disconnected_future!()
    }

    fn export_data_csv(
        &self,
        _req: vibex_core::ExportDataCsvRequest,
    ) -> BackendFuture<'_, vibex_core::DataCsvExport> {
        disconnected_future!()
    }

    fn close_data_session(&self, _session_id: vibex_core::DataSessionId) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }
}

impl crate::ArchiveBackend for DisconnectedBackend {
    fn open_archive_session(
        &self,
        _req: vibex_core::OpenArchiveSessionRequest,
    ) -> BackendFuture<'_, vibex_core::ArchiveDocumentSnapshot> {
        disconnected_future!()
    }

    fn read_archive_entry(
        &self,
        _req: vibex_core::ReadArchiveEntryRequest,
    ) -> BackendFuture<'_, vibex_core::ArchiveEntryPreview> {
        disconnected_future!()
    }

    fn extract_archive(
        &self,
        _req: vibex_core::ExtractArchiveRequest,
    ) -> BackendFuture<'_, vibex_core::ExtractArchiveResult> {
        disconnected_future!()
    }

    fn close_archive_session(
        &self,
        _session_id: vibex_core::ArchiveSessionId,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }
}

impl crate::MediaBackend for DisconnectedBackend {
    fn open_media_session(
        &self,
        _req: vibex_core::OpenMediaSessionRequest,
    ) -> BackendFuture<'_, vibex_core::MediaDocumentSnapshot> {
        disconnected_future!()
    }

    fn read_media_range(
        &self,
        _req: vibex_core::ReadMediaRangeRequest,
    ) -> BackendFuture<'_, vibex_core::MediaRangeChunk> {
        disconnected_future!()
    }

    fn close_media_session(
        &self,
        _session_id: vibex_core::MediaSessionId,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }
}

impl crate::OfficeBackend for DisconnectedBackend {
    fn open_office_session(
        &self,
        _req: vibex_core::OpenOfficeSessionRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        disconnected_future!()
    }

    fn get_office_session(
        &self,
        _session_id: vibex_core::OfficeSessionId,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        disconnected_future!()
    }

    fn create_office_document(
        &self,
        _req: vibex_core::CreateOfficeDocumentRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        disconnected_future!()
    }

    fn unlock_office_template(
        &self,
        _req: MutationRequest<vibex_core::UnlockOfficeTemplateRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        disconnected_future!()
    }

    fn close_office_session(
        &self,
        _session_id: vibex_core::OfficeSessionId,
    ) -> BackendFuture<'_, ()> {
        disconnected_future!()
    }

    fn read_office_outline(
        &self,
        _req: vibex_core::ReadOfficeOutlineRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeOutlinePage> {
        disconnected_future!()
    }

    fn read_office_content(
        &self,
        _req: vibex_core::OfficeReadContentRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeReadContentResponse> {
        disconnected_future!()
    }

    fn read_xlsx_viewport(
        &self,
        _req: vibex_core::ReadXlsxViewportRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeSheetViewport> {
        disconnected_future!()
    }

    fn render_office_page(
        &self,
        _req: vibex_core::RenderOfficePageRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeRenderedImage> {
        disconnected_future!()
    }

    fn read_office_metafile(
        &self,
        _req: vibex_core::ReadOfficeMetafileRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeMetafilePayload> {
        disconnected_future!()
    }

    fn render_office_proposal_diff(
        &self,
        _req: vibex_core::RenderOfficeProposalDiffRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeProposalDiffRender> {
        disconnected_future!()
    }

    fn diff_office_git_file(
        &self,
        _req: vibex_core::DiffOfficeGitFileRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeGitDiffSummary> {
        disconnected_future!()
    }

    fn search_office_document(
        &self,
        _req: vibex_core::SearchOfficeDocumentRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeSearchPage> {
        disconnected_future!()
    }

    fn verify_office_session(
        &self,
        _session_id: vibex_core::OfficeSessionId,
    ) -> BackendFuture<'_, vibex_core::OfficeVerifyReport> {
        disconnected_future!()
    }

    fn apply_office_edits(
        &self,
        _req: MutationRequest<vibex_core::ApplyOfficeEditsRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeEditOutcome> {
        disconnected_future!()
    }

    fn propose_office_edits(
        &self,
        _req: MutationRequest<vibex_core::ProposeOfficeEditsRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeProposalSummary> {
        disconnected_future!()
    }

    fn decide_office_proposal(
        &self,
        _req: MutationRequest<vibex_core::DecideOfficeProposalRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        disconnected_future!()
    }

    fn step_office_history(
        &self,
        _req: MutationRequest<vibex_core::StepOfficeHistoryRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        disconnected_future!()
    }

    fn save_office_document(
        &self,
        _req: MutationRequest<vibex_core::SaveOfficeDocumentRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeSaveReceipt> {
        disconnected_future!()
    }

    fn export_office_artifact(
        &self,
        _req: vibex_core::ExportOfficeArtifactRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeExportReceipt> {
        disconnected_future!()
    }

    fn subscribe_office_updates(&self) -> BackendResult<Box<dyn crate::OfficeUpdateSubscription>> {
        Err(Self::error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CapabilityAvailability;

    #[test]
    fn disconnected_facade_is_offline_in_every_remote_domain() {
        let facade = DisconnectedBackend::facade();
        let snapshot = facade.capabilities();
        assert!(
            [
                snapshot.agent.availability,
                snapshot.workspace.availability,
                snapshot.file.availability,
                snapshot.git.availability,
                snapshot.terminal.availability,
                snapshot.management.availability,
                snapshot.device.availability,
            ]
            .into_iter()
            .all(|availability| availability == CapabilityAvailability::Offline)
        );
        assert_eq!(
            snapshot.browser.availability,
            CapabilityAvailability::Unsupported
        );
        let error = match facade.agent().subscribe() {
            Ok(_) => panic!("disconnected backend unexpectedly subscribed"),
            Err(error) => error,
        };
        assert_eq!(error.code, "remote_runtime_not_configured");
        let plugin_error = block_on(facade.plugin().list_installed_plugins())
            .expect_err("disconnected plugin listing fails");
        assert_eq!(plugin_error.code, "remote_runtime_not_configured");
    }

    #[test]
    fn disconnected_browser_calls_report_the_shared_offline_error() {
        let facade = DisconnectedBackend::facade();
        let error = block_on(facade.browser().browser_availability())
            .expect_err("disconnected browser availability fails");
        assert_eq!(error.code, "remote_runtime_not_configured");
        assert!(matches!(
            facade
                .browser()
                .subscribe_browser_frames(BrowserTabId::new(), 0),
            Err(error) if error.code == "remote_runtime_not_configured"
        ));
    }

    /// Minimal executor so the disconnected seam can be asserted without
    /// pulling a runtime into the crate's dev-dependencies.
    fn block_on<T>(future: BackendFuture<'_, T>) -> BackendResult<T> {
        use std::task::{Context, Poll, Waker};

        let mut future = future;
        let waker = Waker::noop();
        let mut context = Context::from_waker(waker);
        match future.as_mut().poll(&mut context) {
            Poll::Ready(result) => result,
            Poll::Pending => panic!("disconnected futures must resolve immediately"),
        }
    }
}
