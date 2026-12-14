//! Runtime port trait implemented by `DesktopRuntime` (and test fakes) for `OperatorService`.

use async_trait::async_trait;
use vibex_core::{
    AgentAuthContextAuthenticateResult, AgentGoalControlRequest, AgentGoalControlResult, AgentId,
    AgentManagedInstallState, AgentModelProviderBinding, AgentModelProviderBindingCreateRequest,
    AgentModelProviderBindingUpdateRequest, AgentModelRouteBinding, AgentModelSourceDefault,
    AgentModelSourceRef, AgentSession, AgentSessionRuntimeSelectionState, AgentSnapshotEntry,
    AgentTokenUsage, AgentUpdateConfigRequest, AgentUsageStatistics, AgentUsageStatisticsRequest,
    AutomationGraph, AutomationGraphCreateRequest, AutomationGraphId, AutomationGraphListRequest,
    AutomationGraphStatus, AutomationGraphUpdateRequest, AutomationRun, AutomationRunCancelRequest,
    AutomationRunId, AutomationRunListRequest, AutomationRunStartRequest, ContinueAgentTurnRequest,
    CreateAgentSessionRequest, CustomAgentCreateRequest, DelegationTaskView, ElicitationRequest,
    FetchTimelineItemRequest, FetchTimelineRequest, FileMutationRequest, FileReadRequest,
    FileReadResponse, FileSearchRequest, FileSearchResult, FileTreeEntry, FileTreeRequest,
    FileWriteRequest, ForkAgentSessionRequest, GitBlameRequest, GitBlameResponse,
    GitBranchCheckoutRequest, GitBranchCreateRequest, GitBranchListResponse, GitCommitDetail,
    GitCommitDetailRequest, GitCommitRequest, GitCommitResult, GitDiffRequest, GitDiffResponse,
    GitHistoryRequest, GitHistoryResponse, GitMergeRequest, GitMergeResult, GitRebaseRequest,
    GitRebaseResult, GitRemoteActionRequest, GitRemoteActionResult, GitStageRequest,
    GitStashRequest, GitStashResult, GitStatusSummary, HumanDelegationRequest,
    HumanDelegationResult, ModelProviderFetchModelsResponse, ModelProviderProfile,
    ModelProviderProfileCreateRequest, ModelProviderProfileId, ModelProviderProfileUpdateRequest,
    ModelProviderTestResult, ModelRoute, ModelRouteId, ModelRouteUpdateRequest,
    OperatorAgentAuthActionToolRequest, OperatorAgentAuthLoginToolRequest,
    OperatorAgentAuthStatusResponse, OperatorAgentAuthStatusToolRequest,
    OperatorAgentInstallAction, OperatorAgentsSnapshot, OperatorAuditId,
    OperatorCloneSessionsToolRequest, OperatorCreateSessionResponse,
    OperatorManageRemoteInstanceToolRequest, OperatorManageSshConnectionToolRequest,
    OperatorManageWslConnectionToolRequest, OperatorPendingApprovalsResponse, OperatorPrincipal,
    OperatorProvidersSnapshot, OperatorRuntimeOptionsResponse, OperatorSendMessageResponse,
    OperatorSendMessageToolRequest, OperatorTransferSessionCloneArtifactToolRequest,
    PermissionRequest, ProviderCredentialSecretMutationRequest, ProviderProfile,
    ProviderProfileCreateRequest, ProviderProfileDefaultScope, ProviderProfileId,
    ProviderProfileUpdateRequest, RemoteSidebarOrganizationMutation,
    RemoteSidebarOrganizationSnapshot, RenameAgentSessionRequest, RequestId,
    ResolveElicitationRequest, ResolvePermissionRequest, ScheduledTask, ScheduledTaskCreateRequest,
    ScheduledTaskId, ScheduledTaskListRequest, ScheduledTaskRun, ScheduledTaskRunListRequest,
    ScheduledTaskStatus, ScheduledTaskUpdateRequest, SessionCloneBundle, SessionCloneExportRequest,
    SessionCloneImportRequest, SessionCloneImportResult, SessionTreePage, SessionTreeRequest,
    SetDesiredAgentSessionRuntimeRequest, TeamAcknowledgeRequest, TeamSnapshot,
    TeamSnapshotRequest, TeamTaskControlRequest, TimelineItem, TimelinePage, VibexResult,
    VibexSessionId, VibexUseMention, WorkspaceId, WorkspaceRecord,
};

/// Authenticated caller context forwarded into `OperatorPort` methods for
/// provenance stamping, responder attribution, and downstream idempotency.
#[derive(Debug, Clone)]
pub struct OperatorCallContext {
    pub principal: OperatorPrincipal,
    pub audit_id: OperatorAuditId,
    pub idempotency_key: Option<String>,
}

impl OperatorCallContext {
    pub fn effective_idempotency_key(&self) -> String {
        self.idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.audit_id.as_str().to_string())
    }
}

#[async_trait]
pub trait OperatorPort: Send + Sync {
    // -----------------------------------------------------------------------
    // Metadata lookups used for workspace & agent allowlist enforcement
    // -----------------------------------------------------------------------
    async fn get_session(&self, session_id: VibexSessionId) -> VibexResult<AgentSession>;

    async fn get_workspace(&self, workspace_id: WorkspaceId) -> VibexResult<WorkspaceRecord>;

    async fn get_permission_request(
        &self,
        request_id: RequestId,
    ) -> VibexResult<Option<PermissionRequest>>;

    async fn get_elicitation_request(
        &self,
        request_id: RequestId,
    ) -> VibexResult<Option<ElicitationRequest>>;

    async fn get_automation_graph(
        &self,
        graph_id: AutomationGraphId,
    ) -> VibexResult<AutomationGraph>;

    async fn get_automation_run(&self, run_id: AutomationRunId) -> VibexResult<AutomationRun>;

    async fn get_scheduled_task(&self, task_id: ScheduledTaskId) -> VibexResult<ScheduledTask>;

    // -----------------------------------------------------------------------
    // Sessions & turns
    // -----------------------------------------------------------------------
    async fn list_sessions(
        &self,
        include_archived: bool,
        timeline_limit: Option<u32>,
    ) -> VibexResult<Vec<AgentSession>>;

    async fn fetch_timeline(&self, request: FetchTimelineRequest) -> VibexResult<TimelinePage>;

    async fn fetch_timeline_item(
        &self,
        request: FetchTimelineItemRequest,
    ) -> VibexResult<TimelineItem>;

    async fn create_session(
        &self,
        ctx: &OperatorCallContext,
        request: CreateAgentSessionRequest,
        initial_prompt: Option<String>,
        mentions: Vec<VibexUseMention>,
        wait_ms: Option<u64>,
    ) -> VibexResult<OperatorCreateSessionResponse>;

    async fn send_message(
        &self,
        ctx: &OperatorCallContext,
        request: OperatorSendMessageToolRequest,
    ) -> VibexResult<OperatorSendMessageResponse>;

    async fn continue_turn(
        &self,
        ctx: &OperatorCallContext,
        request: ContinueAgentTurnRequest,
    ) -> VibexResult<Vec<TimelineItem>>;

    async fn interrupt_session(
        &self,
        ctx: &OperatorCallContext,
        session_id: VibexSessionId,
    ) -> VibexResult<AgentSession>;

    async fn fork_session(
        &self,
        ctx: &OperatorCallContext,
        request: ForkAgentSessionRequest,
    ) -> VibexResult<AgentSession>;

    async fn rename_session(
        &self,
        ctx: &OperatorCallContext,
        request: RenameAgentSessionRequest,
    ) -> VibexResult<AgentSession>;

    async fn set_session_archived(
        &self,
        ctx: &OperatorCallContext,
        session_id: VibexSessionId,
        archived: bool,
    ) -> VibexResult<AgentSession>;

    async fn delete_session(
        &self,
        ctx: &OperatorCallContext,
        session_id: VibexSessionId,
    ) -> VibexResult<()>;

    async fn sidebar_organization(&self) -> VibexResult<RemoteSidebarOrganizationSnapshot>;

    async fn mutate_sidebar_organization(
        &self,
        ctx: &OperatorCallContext,
        mutation: RemoteSidebarOrganizationMutation,
        expected_revision: Option<u64>,
    ) -> VibexResult<RemoteSidebarOrganizationSnapshot>;

    // -----------------------------------------------------------------------
    // Runtime options & usage
    // -----------------------------------------------------------------------
    async fn list_runtime_options(
        &self,
        session_id: Option<VibexSessionId>,
    ) -> VibexResult<OperatorRuntimeOptionsResponse>;

    async fn set_desired_runtime(
        &self,
        ctx: &OperatorCallContext,
        request: SetDesiredAgentSessionRuntimeRequest,
    ) -> VibexResult<AgentSessionRuntimeSelectionState>;

    async fn usage_statistics(
        &self,
        request: AgentUsageStatisticsRequest,
    ) -> VibexResult<AgentUsageStatistics>;

    async fn session_token_usage(
        &self,
        session_id: VibexSessionId,
    ) -> VibexResult<Option<AgentTokenUsage>>;

    // -----------------------------------------------------------------------
    // Team, delegation, goal & approvals
    // -----------------------------------------------------------------------
    async fn delegate_session(
        &self,
        ctx: &OperatorCallContext,
        request: HumanDelegationRequest,
    ) -> VibexResult<HumanDelegationResult>;

    async fn team_snapshot(
        &self,
        ctx: &OperatorCallContext,
        request: TeamSnapshotRequest,
    ) -> VibexResult<TeamSnapshot>;

    async fn session_tree(
        &self,
        ctx: &OperatorCallContext,
        request: SessionTreeRequest,
    ) -> VibexResult<SessionTreePage>;

    async fn control_team_task(
        &self,
        ctx: &OperatorCallContext,
        request: TeamTaskControlRequest,
    ) -> VibexResult<DelegationTaskView>;

    async fn control_goal(
        &self,
        ctx: &OperatorCallContext,
        request: AgentGoalControlRequest,
    ) -> VibexResult<AgentGoalControlResult>;

    async fn acknowledge_team_events(
        &self,
        ctx: &OperatorCallContext,
        request: TeamAcknowledgeRequest,
    ) -> VibexResult<usize>;

    async fn list_pending_approvals(
        &self,
        session_id: Option<VibexSessionId>,
    ) -> VibexResult<OperatorPendingApprovalsResponse>;

    async fn resolve_permission(
        &self,
        ctx: &OperatorCallContext,
        request: ResolvePermissionRequest,
    ) -> VibexResult<AgentSession>;

    async fn resolve_elicitation(
        &self,
        ctx: &OperatorCallContext,
        request: ResolveElicitationRequest,
    ) -> VibexResult<AgentSession>;

    // -----------------------------------------------------------------------
    // Workbench: workspaces, files, git
    // -----------------------------------------------------------------------
    async fn list_workspaces(&self) -> VibexResult<Vec<WorkspaceRecord>>;

    async fn list_files(&self, request: FileTreeRequest) -> VibexResult<Vec<FileTreeEntry>>;

    async fn read_file(&self, request: FileReadRequest) -> VibexResult<FileReadResponse>;

    async fn search_files(&self, request: FileSearchRequest) -> VibexResult<Vec<FileSearchResult>>;

    async fn write_file(
        &self,
        ctx: &OperatorCallContext,
        request: FileWriteRequest,
    ) -> VibexResult<FileReadResponse>;

    async fn create_directory(
        &self,
        ctx: &OperatorCallContext,
        request: FileMutationRequest,
    ) -> VibexResult<()>;

    async fn rename_path(
        &self,
        ctx: &OperatorCallContext,
        request: FileMutationRequest,
    ) -> VibexResult<()>;

    async fn delete_path(
        &self,
        ctx: &OperatorCallContext,
        request: FileMutationRequest,
    ) -> VibexResult<()>;

    async fn git_status(&self, workspace_id: WorkspaceId) -> VibexResult<GitStatusSummary>;

    async fn git_diff(&self, request: GitDiffRequest) -> VibexResult<GitDiffResponse>;

    async fn git_log(&self, request: GitHistoryRequest) -> VibexResult<GitHistoryResponse>;

    async fn git_commit_detail(
        &self,
        request: GitCommitDetailRequest,
    ) -> VibexResult<GitCommitDetail>;

    async fn git_blame(&self, request: GitBlameRequest) -> VibexResult<GitBlameResponse>;

    async fn git_list_branches(
        &self,
        workspace_id: WorkspaceId,
    ) -> VibexResult<GitBranchListResponse>;

    async fn git_stage(
        &self,
        ctx: &OperatorCallContext,
        request: GitStageRequest,
    ) -> VibexResult<GitStatusSummary>;

    async fn git_unstage(
        &self,
        ctx: &OperatorCallContext,
        request: GitStageRequest,
    ) -> VibexResult<GitStatusSummary>;

    async fn git_discard(
        &self,
        ctx: &OperatorCallContext,
        request: GitStageRequest,
    ) -> VibexResult<GitStatusSummary>;

    async fn git_commit(
        &self,
        ctx: &OperatorCallContext,
        request: GitCommitRequest,
    ) -> VibexResult<GitCommitResult>;

    async fn git_branch_create(
        &self,
        ctx: &OperatorCallContext,
        request: GitBranchCreateRequest,
    ) -> VibexResult<GitStatusSummary>;

    async fn git_branch_checkout(
        &self,
        ctx: &OperatorCallContext,
        request: GitBranchCheckoutRequest,
    ) -> VibexResult<GitStatusSummary>;

    async fn git_remote_action(
        &self,
        ctx: &OperatorCallContext,
        request: GitRemoteActionRequest,
    ) -> VibexResult<GitRemoteActionResult>;

    async fn git_merge(
        &self,
        ctx: &OperatorCallContext,
        request: GitMergeRequest,
    ) -> VibexResult<GitMergeResult>;

    async fn git_rebase(
        &self,
        ctx: &OperatorCallContext,
        request: GitRebaseRequest,
    ) -> VibexResult<GitRebaseResult>;

    async fn git_stash(
        &self,
        ctx: &OperatorCallContext,
        request: GitStashRequest,
    ) -> VibexResult<GitStashResult>;

    // -----------------------------------------------------------------------
    // Forge / Repo Hub (read-first, write-gated; approve/merge excluded)
    // -----------------------------------------------------------------------
    async fn forge_list_prs(
        &self,
        _query: vibex_core::ChangeRequestListQuery,
    ) -> VibexResult<vibex_core::ChangeRequestPage> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_get_pr(
        &self,
        _workspace_id: Option<WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _number: u64,
    ) -> VibexResult<vibex_core::ChangeRequestDetail> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_list_issues(
        &self,
        _query: vibex_core::IssueListQuery,
    ) -> VibexResult<vibex_core::IssuePage> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_get_issue(
        &self,
        _workspace_id: Option<WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _number: u64,
    ) -> VibexResult<vibex_core::ForgeIssueDetail> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_list_ci_runs(
        &self,
        _query: vibex_core::CiRunListQuery,
    ) -> VibexResult<vibex_core::CiRunPage> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_get_failed_log(
        &self,
        _workspace_id: Option<WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _run_id: u64,
        _max_bytes: usize,
    ) -> VibexResult<vibex_core::RedactedLogTail> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_post_comment(
        &self,
        _ctx: &OperatorCallContext,
        _input: vibex_core::PostCommentInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_create_pr(
        &self,
        _ctx: &OperatorCallContext,
        _input: vibex_core::CreateChangeRequestInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_get_status(
        &self,
        _workspace_id: WorkspaceId,
        _branch_override: Option<String>,
    ) -> VibexResult<vibex_core::BranchForgeStatus> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_get_pr_diff(
        &self,
        _workspace_id: Option<WorkspaceId>,
        _repo: Option<vibex_core::ForgeRepoRef>,
        _number: u64,
        _head_sha: Option<String>,
    ) -> VibexResult<Vec<vibex_core::ForgeDiffFile>> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn forge_stage_review_draft(
        &self,
        _repo_key: String,
        _pr_number: u64,
        _head_sha: String,
        _file_path: String,
        _line_number: Option<u32>,
        _side: Option<String>,
        _body: String,
    ) -> VibexResult<vibex_core::ForgeReviewDraft> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_link_session(
        &self,
        _input: vibex_core::LinkSessionForgeInput,
    ) -> VibexResult<vibex_core::SessionForgeLink> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_submit_review(
        &self,
        _ctx: &OperatorCallContext,
        _input: vibex_core::SubmitReviewInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_create_issue(
        &self,
        _ctx: &OperatorCallContext,
        _input: vibex_core::CreateIssueInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_rerun_ci(
        &self,
        _ctx: &OperatorCallContext,
        _input: vibex_core::RerunCiInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_merge_pr(
        &self,
        _ctx: &OperatorCallContext,
        _input: vibex_core::MergeChangeRequestInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    async fn forge_close_pr(
        &self,
        _ctx: &OperatorCallContext,
        _input: vibex_core::CloseChangeRequestInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        Err(vibex_core::VibexError::capability(
            "operator_forge_unsupported",
            "Forge tools are not enabled on this operator port",
        ))
    }

    // -----------------------------------------------------------------------
    // Automation graphs & runs
    // -----------------------------------------------------------------------
    async fn list_automations(
        &self,
        request: AutomationGraphListRequest,
    ) -> VibexResult<Vec<AutomationGraph>>;

    async fn create_automation(
        &self,
        ctx: &OperatorCallContext,
        request: AutomationGraphCreateRequest,
    ) -> VibexResult<AutomationGraph>;

    async fn update_automation(
        &self,
        ctx: &OperatorCallContext,
        request: AutomationGraphUpdateRequest,
    ) -> VibexResult<AutomationGraph>;

    async fn set_automation_status(
        &self,
        ctx: &OperatorCallContext,
        graph_id: AutomationGraphId,
        status: AutomationGraphStatus,
    ) -> VibexResult<AutomationGraph>;

    async fn archive_automation(
        &self,
        ctx: &OperatorCallContext,
        graph_id: AutomationGraphId,
    ) -> VibexResult<AutomationGraph>;

    async fn run_automation(
        &self,
        ctx: &OperatorCallContext,
        request: AutomationRunStartRequest,
    ) -> VibexResult<AutomationRun>;

    async fn list_automation_runs(
        &self,
        request: AutomationRunListRequest,
    ) -> VibexResult<Vec<AutomationRun>>;

    async fn cancel_automation_run(
        &self,
        ctx: &OperatorCallContext,
        request: AutomationRunCancelRequest,
    ) -> VibexResult<AutomationRun>;

    // -----------------------------------------------------------------------
    // Scheduled tasks
    // -----------------------------------------------------------------------
    async fn list_scheduled_tasks(
        &self,
        request: ScheduledTaskListRequest,
    ) -> VibexResult<Vec<ScheduledTask>>;

    async fn create_scheduled_task(
        &self,
        ctx: &OperatorCallContext,
        request: ScheduledTaskCreateRequest,
    ) -> VibexResult<ScheduledTask>;

    async fn update_scheduled_task(
        &self,
        ctx: &OperatorCallContext,
        request: ScheduledTaskUpdateRequest,
    ) -> VibexResult<ScheduledTask>;

    async fn set_scheduled_task_status(
        &self,
        ctx: &OperatorCallContext,
        task_id: ScheduledTaskId,
        status: ScheduledTaskStatus,
    ) -> VibexResult<ScheduledTask>;

    async fn delete_scheduled_task(
        &self,
        ctx: &OperatorCallContext,
        task_id: ScheduledTaskId,
    ) -> VibexResult<()>;

    async fn list_scheduled_task_runs(
        &self,
        request: ScheduledTaskRunListRequest,
    ) -> VibexResult<Vec<ScheduledTaskRun>>;

    // -----------------------------------------------------------------------
    // Providers, profiles, and model routing
    // -----------------------------------------------------------------------
    async fn list_providers(
        &self,
        include_hidden: bool,
        agent_id: Option<AgentId>,
    ) -> VibexResult<OperatorProvidersSnapshot>;

    async fn create_model_provider(
        &self,
        ctx: &OperatorCallContext,
        request: ModelProviderProfileCreateRequest,
    ) -> VibexResult<ModelProviderProfile>;

    async fn update_model_provider(
        &self,
        ctx: &OperatorCallContext,
        request: ModelProviderProfileUpdateRequest,
    ) -> VibexResult<ModelProviderProfile>;

    async fn delete_model_provider(
        &self,
        ctx: &OperatorCallContext,
        model_provider_profile_id: ModelProviderProfileId,
    ) -> VibexResult<()>;

    async fn mutate_provider_secret(
        &self,
        ctx: &OperatorCallContext,
        request: ProviderCredentialSecretMutationRequest,
    ) -> VibexResult<ModelProviderProfile>;

    async fn test_model_provider(
        &self,
        model_provider_profile_id: ModelProviderProfileId,
    ) -> VibexResult<ModelProviderTestResult>;

    async fn fetch_model_provider_models(
        &self,
        model_provider_profile_id: ModelProviderProfileId,
    ) -> VibexResult<ModelProviderFetchModelsResponse>;

    async fn create_model_provider_binding(
        &self,
        ctx: &OperatorCallContext,
        request: AgentModelProviderBindingCreateRequest,
    ) -> VibexResult<AgentModelProviderBinding>;

    async fn update_model_provider_binding(
        &self,
        ctx: &OperatorCallContext,
        request: AgentModelProviderBindingUpdateRequest,
    ) -> VibexResult<AgentModelProviderBinding>;

    async fn create_provider_profile(
        &self,
        ctx: &OperatorCallContext,
        request: ProviderProfileCreateRequest,
    ) -> VibexResult<ProviderProfile>;

    async fn update_provider_profile(
        &self,
        ctx: &OperatorCallContext,
        request: ProviderProfileUpdateRequest,
    ) -> VibexResult<ProviderProfile>;

    async fn delete_provider_profile(
        &self,
        ctx: &OperatorCallContext,
        provider_profile_id: ProviderProfileId,
    ) -> VibexResult<()>;

    async fn create_model_route(
        &self,
        ctx: &OperatorCallContext,
        route: ModelRoute,
    ) -> VibexResult<ModelRoute>;

    async fn update_model_route(
        &self,
        ctx: &OperatorCallContext,
        request: ModelRouteUpdateRequest,
    ) -> VibexResult<ModelRoute>;

    async fn delete_model_route(
        &self,
        ctx: &OperatorCallContext,
        model_route_id: ModelRouteId,
    ) -> VibexResult<bool>;

    async fn bind_model_route(
        &self,
        ctx: &OperatorCallContext,
        agent_id: AgentId,
        model_route_id: ModelRouteId,
        make_default: bool,
    ) -> VibexResult<AgentModelRouteBinding>;

    async fn unbind_model_route(
        &self,
        ctx: &OperatorCallContext,
        agent_id: AgentId,
        model_route_id: ModelRouteId,
    ) -> VibexResult<bool>;

    async fn set_agent_default_model_route(
        &self,
        ctx: &OperatorCallContext,
        agent_id: AgentId,
        model_route_id: ModelRouteId,
    ) -> VibexResult<()>;

    async fn set_agent_model_source_default(
        &self,
        ctx: &OperatorCallContext,
        agent_id: AgentId,
        scope: ProviderProfileDefaultScope,
        source: Option<AgentModelSourceRef>,
    ) -> VibexResult<Option<AgentModelSourceDefault>>;

    // -----------------------------------------------------------------------
    // Agent lifecycle, custom ACP registration & authentication
    // -----------------------------------------------------------------------
    async fn list_agents(
        &self,
        include_disabled: bool,
        refresh_discovery: bool,
    ) -> VibexResult<OperatorAgentsSnapshot>;

    async fn create_custom_agent(
        &self,
        ctx: &OperatorCallContext,
        request: CustomAgentCreateRequest,
    ) -> VibexResult<AgentSnapshotEntry>;

    async fn delete_custom_agent(
        &self,
        ctx: &OperatorCallContext,
        agent_id: AgentId,
    ) -> VibexResult<()>;

    async fn update_agent_config(
        &self,
        ctx: &OperatorCallContext,
        request: AgentUpdateConfigRequest,
    ) -> VibexResult<AgentSnapshotEntry>;

    async fn manage_agent_install(
        &self,
        ctx: &OperatorCallContext,
        agent_id: AgentId,
        action: OperatorAgentInstallAction,
    ) -> VibexResult<AgentManagedInstallState>;

    async fn agent_auth_status(
        &self,
        request: OperatorAgentAuthStatusToolRequest,
    ) -> VibexResult<OperatorAgentAuthStatusResponse>;

    async fn agent_auth_login(
        &self,
        ctx: &OperatorCallContext,
        request: OperatorAgentAuthLoginToolRequest,
    ) -> VibexResult<AgentAuthContextAuthenticateResult>;

    async fn agent_auth_action(
        &self,
        ctx: &OperatorCallContext,
        request: OperatorAgentAuthActionToolRequest,
    ) -> VibexResult<serde_json::Value>;

    // -----------------------------------------------------------------------
    // Operator Access self-management hooks
    // -----------------------------------------------------------------------
    async fn apply_operator_config(&self, _config: vibex_core::OperatorConfig) -> VibexResult<()> {
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Remote instances (paired runtimes, SSH, WSL) & session cloning
    // -----------------------------------------------------------------------
    async fn list_remote_instances(&self) -> VibexResult<serde_json::Value>;

    async fn manage_remote_instance(
        &self,
        ctx: &OperatorCallContext,
        request: OperatorManageRemoteInstanceToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn manage_ssh_connection(
        &self,
        ctx: &OperatorCallContext,
        request: OperatorManageSshConnectionToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn manage_wsl_connection(
        &self,
        ctx: &OperatorCallContext,
        request: OperatorManageWslConnectionToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn clone_sessions(
        &self,
        ctx: &OperatorCallContext,
        request: OperatorCloneSessionsToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn export_session_clone_bundle(
        &self,
        request: SessionCloneExportRequest,
    ) -> VibexResult<SessionCloneBundle>;

    async fn import_session_clone_bundle(
        &self,
        ctx: &OperatorCallContext,
        request: SessionCloneImportRequest,
    ) -> VibexResult<SessionCloneImportResult>;

    async fn transfer_session_clone_artifact(
        &self,
        ctx: &OperatorCallContext,
        request: OperatorTransferSessionCloneArtifactToolRequest,
    ) -> VibexResult<serde_json::Value>;

    // -----------------------------------------------------------------------
    // Terminal sessions
    // -----------------------------------------------------------------------
    async fn list_terminals(
        &self,
        workspace_id: WorkspaceId,
    ) -> VibexResult<Vec<vibex_core::TerminalSession>>;

    async fn read_terminal_output(
        &self,
        terminal_id: vibex_core::TerminalId,
    ) -> VibexResult<vibex_core::TerminalSnapshot>;

    async fn create_terminal(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::TerminalCreateRequest,
    ) -> VibexResult<vibex_core::TerminalSession>;

    async fn send_terminal_input(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::TerminalWriteRequest,
    ) -> VibexResult<()>;

    async fn resize_terminal(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::TerminalResizeRequest,
    ) -> VibexResult<vibex_core::TerminalSession>;

    async fn close_terminal(
        &self,
        ctx: &OperatorCallContext,
        terminal_id: vibex_core::TerminalId,
    ) -> VibexResult<vibex_core::TerminalSession>;

    async fn restart_terminal(
        &self,
        ctx: &OperatorCallContext,
        terminal_id: vibex_core::TerminalId,
        shell: Option<String>,
    ) -> VibexResult<vibex_core::TerminalSession>;

    // -----------------------------------------------------------------------
    // IM channels
    // -----------------------------------------------------------------------
    async fn list_im_channels(
        &self,
        request: vibex_core::OperatorListImChannelsToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn create_im_channel(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorCreateImChannelToolRequest,
    ) -> VibexResult<vibex_core::ImChannelSummary>;

    async fn update_im_channel(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorUpdateImChannelToolRequest,
    ) -> VibexResult<vibex_core::ImChannelSummary>;

    async fn delete_im_channel(
        &self,
        ctx: &OperatorCallContext,
        channel_id: vibex_core::ImChannelId,
    ) -> VibexResult<()>;

    async fn test_im_channel(
        &self,
        channel_id: vibex_core::ImChannelId,
    ) -> VibexResult<vibex_core::ImChannelTestReport>;

    async fn manage_im_pairing(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorManageImPairingToolRequest,
    ) -> VibexResult<serde_json::Value>;

    // -----------------------------------------------------------------------
    // Mobile pairing & paired devices
    // -----------------------------------------------------------------------
    async fn remote_pairing_status(
        &self,
        request: vibex_core::OperatorRemotePairingStatusToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn manage_remote_pairing(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorManageRemotePairingToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn list_paired_devices(
        &self,
        request: vibex_core::OperatorListPairedDevicesToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn manage_paired_device(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorManagePairedDeviceToolRequest,
    ) -> VibexResult<serde_json::Value>;

    // -----------------------------------------------------------------------
    // Worktrees & projects
    // -----------------------------------------------------------------------
    async fn list_worktrees(&self, workspace_id: WorkspaceId) -> VibexResult<serde_json::Value>;

    async fn worktree_snapshot(
        &self,
        workspace_id: WorkspaceId,
        include_readiness: bool,
    ) -> VibexResult<serde_json::Value>;

    async fn create_worktree(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::GitWorktreeCreateRequest,
    ) -> VibexResult<vibex_core::GitWorktreeCreateResult>;

    async fn manage_worktree(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorManageWorktreeToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn open_project(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OpenWorkspaceRequest,
    ) -> VibexResult<(vibex_core::ProjectRecord, vibex_core::WorkspaceRecord)>;

    async fn delete_project(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorDeleteProjectToolRequest,
    ) -> VibexResult<serde_json::Value>;

    // -----------------------------------------------------------------------
    // MCP / Skills / Prompts resources & Agent subscription quotas
    // -----------------------------------------------------------------------
    async fn list_mcp_servers(&self) -> VibexResult<Vec<vibex_core::McpServer>>;

    async fn list_skills(&self) -> VibexResult<Vec<vibex_core::Skill>>;

    async fn list_prompts(&self) -> VibexResult<Vec<vibex_core::Prompt>>;

    async fn manage_mcp_server(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorManageMcpServerToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn manage_skill(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorManageSkillToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn manage_prompt(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorManagePromptToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn get_agent_quota(
        &self,
        agent_id: AgentId,
        force_refresh: bool,
    ) -> VibexResult<vibex_core::AgentSubscriptionQuota>;

    async fn list_all_agent_quotas(
        &self,
        force_refresh: bool,
    ) -> VibexResult<vibex_core::AgentSubscriptionQuotaList>;

    // -----------------------------------------------------------------------
    // App updates, behavior preferences & diagnostics
    // -----------------------------------------------------------------------
    async fn manage_app_update(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorManageAppUpdateToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn get_preferences(
        &self,
        request: vibex_core::OperatorGetPreferencesToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn update_preferences(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorUpdatePreferencesToolRequest,
    ) -> VibexResult<serde_json::Value>;

    async fn export_diagnostics(
        &self,
        ctx: &OperatorCallContext,
        request: vibex_core::OperatorExportDiagnosticsToolRequest,
    ) -> VibexResult<serde_json::Value>;
}
