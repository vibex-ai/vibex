//! Platform-neutral Forge & Repository Hub backend trait consumed by Desktop
//! and Mobile clients.

use vibex_core::{
    BranchForgeStatus, ChangeRequestDetail, ChangeRequestListQuery, ChangeRequestPage,
    CiRunListQuery, CiRunPage, CreateChangeRequestInput, CreateIssueInput, DispatchIssueToBotInput,
    DispatchedBotItemSummary, ForgeActionReceipt, ForgeCapabilities, ForgeDiffFile,
    ForgeIssueDetail, ForgeReadiness, ForgeReleaseSummary, ForgeRepoConventions, ForgeRepoRef,
    ForgeReviewDraft, ForgeWorkspaceBinding, IssueListQuery, IssuePage, LinkSessionForgeInput,
    MergeChangeRequestInput, MergeCleanupDecisionInput, MergeCleanupOffer, PostCommentInput,
    RedactedLogTail, RerunCiInput, SessionForgeLink, SubmitReviewInput, VibexSessionId,
    WorkspaceId,
};

use crate::{BackendBound, BackendFuture};

pub trait ForgeBackend: BackendBound {
    fn probe_readiness(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, (ForgeReadiness, ForgeCapabilities, Option<ForgeRepoRef>)>;

    fn bind_workspace_account(
        &self,
        workspace_id: WorkspaceId,
        account_login: Option<String>,
    ) -> BackendFuture<'_, ForgeWorkspaceBinding>;

    fn discover_conventions(
        &self,
        workspace_id: WorkspaceId,
        changed_paths: Vec<String>,
    ) -> BackendFuture<'_, ForgeRepoConventions>;

    fn get_branch_status(
        &self,
        workspace_id: WorkspaceId,
        branch_override: Option<String>,
    ) -> BackendFuture<'_, BranchForgeStatus>;

    fn list_change_requests(
        &self,
        query: ChangeRequestListQuery,
    ) -> BackendFuture<'_, ChangeRequestPage>;

    fn get_change_request_detail(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        number: u64,
    ) -> BackendFuture<'_, ChangeRequestDetail>;

    fn get_change_request_diff(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        number: u64,
        head_sha: Option<String>,
    ) -> BackendFuture<'_, Vec<ForgeDiffFile>>;

    fn list_issues(&self, query: IssueListQuery) -> BackendFuture<'_, IssuePage>;

    fn get_issue_detail(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        number: u64,
    ) -> BackendFuture<'_, ForgeIssueDetail>;

    fn list_ci_runs(&self, query: CiRunListQuery) -> BackendFuture<'_, CiRunPage>;

    fn list_ci_run_jobs(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        run_id: u64,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeCiJob>>;

    fn get_failed_log_tail(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        run_id: u64,
        max_bytes: usize,
    ) -> BackendFuture<'_, RedactedLogTail>;

    fn list_releases(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        limit: u32,
    ) -> BackendFuture<'_, Vec<ForgeReleaseSummary>>;

    fn get_release(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        tag_name: String,
    ) -> BackendFuture<'_, vibex_core::ForgeReleaseDetail>;

    fn create_change_request(
        &self,
        idempotency_key: String,
        input: CreateChangeRequestInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn submit_review(
        &self,
        idempotency_key: String,
        input: SubmitReviewInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn reply_review_thread(
        &self,
        idempotency_key: String,
        input: vibex_core::ReplyReviewThreadInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn set_review_thread_resolved(
        &self,
        idempotency_key: String,
        input: vibex_core::SetReviewThreadResolvedInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn merge_change_request(
        &self,
        idempotency_key: String,
        input: MergeChangeRequestInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn post_comment(
        &self,
        idempotency_key: String,
        input: PostCommentInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn create_issue(
        &self,
        idempotency_key: String,
        input: CreateIssueInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn update_forge_entity(
        &self,
        idempotency_key: String,
        input: vibex_core::UpdateForgeEntityInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn set_issue_state(
        &self,
        idempotency_key: String,
        input: vibex_core::SetIssueStateInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn update_project_item_status(
        &self,
        idempotency_key: String,
        input: vibex_core::UpdateProjectItemStatusInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn add_project_draft_issue(
        &self,
        idempotency_key: String,
        input: vibex_core::AddProjectDraftIssueInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn rerun_ci(
        &self,
        idempotency_key: String,
        input: RerunCiInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    #[allow(clippy::too_many_arguments)]
    fn add_review_draft(
        &self,
        repo_key: String,
        pr_number: u64,
        head_sha: String,
        file_path: String,
        line_number: Option<u32>,
        side: Option<String>,
        body: String,
    ) -> BackendFuture<'_, ForgeReviewDraft>;

    fn list_review_drafts(
        &self,
        repo_key: String,
        pr_number: u64,
    ) -> BackendFuture<'_, Vec<ForgeReviewDraft>>;

    fn delete_review_draft(&self, draft_id: String) -> BackendFuture<'_, bool>;

    fn set_file_viewed(
        &self,
        repo_key: String,
        pr_number: u64,
        head_sha: String,
        file_path: String,
        viewed: bool,
    ) -> BackendFuture<'_, ()>;

    fn link_session(&self, input: LinkSessionForgeInput) -> BackendFuture<'_, SessionForgeLink>;

    fn list_session_links(
        &self,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, Vec<SessionForgeLink>>;

    fn dismiss_session_link(&self, link_id: String) -> BackendFuture<'_, bool>;

    fn list_pending_cleanup_offers(&self) -> BackendFuture<'_, Vec<MergeCleanupOffer>>;

    fn decide_cleanup_offer(
        &self,
        input: MergeCleanupDecisionInput,
    ) -> BackendFuture<'_, MergeCleanupOffer>;

    fn dispatch_issue_to_bot(
        &self,
        input: DispatchIssueToBotInput,
    ) -> BackendFuture<'_, DispatchedBotItemSummary>;

    fn list_project_boards(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeProjectBoard>>;

    fn close_change_request(
        &self,
        idempotency_key: String,
        input: vibex_core::CloseChangeRequestInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn preview_pr(
        &self,
        input: vibex_core::PreviewPrInput,
    ) -> BackendFuture<'_, vibex_core::PreviewPrOutcome>;

    fn teardown_pr_preview(
        &self,
        input: vibex_core::TeardownPrPreviewInput,
    ) -> BackendFuture<'_, ()>;

    fn reconcile_unknown_ledger(
        &self,
    ) -> BackendFuture<'_, vibex_core::ForgeLedgerReconcileSummary>;

    fn list_repo_labels(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeRepoLabel>>;

    fn add_reaction(
        &self,
        idempotency_key: String,
        input: vibex_core::AddForgeReactionInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn list_repo_stewards(&self) -> BackendFuture<'_, Vec<vibex_core::RepoStewardBinding>>;

    fn bind_repo_steward(
        &self,
        input: vibex_core::BindRepoStewardInput,
    ) -> BackendFuture<'_, vibex_core::BindRepoStewardOutcome>;

    fn unbind_repo_steward(&self, repo_key: String) -> BackendFuture<'_, bool>;

    fn set_repo_steward_enabled(
        &self,
        repo_key: String,
        enabled: bool,
    ) -> BackendFuture<'_, Option<vibex_core::RepoStewardBinding>>;

    fn set_bot_repo_grant(
        &self,
        input: vibex_core::SetBotRepoGrantInput,
    ) -> BackendFuture<'_, vibex_core::BotForgeRepoGrant>;

    fn list_bot_repo_grants(
        &self,
        bot_id: Option<vibex_core::BotId>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotForgeRepoGrant>>;

    fn list_automation_runs(
        &self,
        repo_key: Option<String>,
        limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeAutomationRun>>;

    fn run_ai_pr_review(
        &self,
        input: vibex_core::RunAiPrReviewInput,
    ) -> BackendFuture<'_, vibex_core::AiPrReviewOutcome>;

    fn draft_change_request_description(
        &self,
        input: vibex_core::DraftChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::DraftChangeRequestOutcome>;

    fn list_steward_workflows(
        &self,
        repo_key: Option<String>,
        active_only: bool,
        limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeStewardWorkflow>>;

    fn list_workflows(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeWorkflowDefinition>>;

    fn dispatch_workflow(
        &self,
        idempotency_key: String,
        input: vibex_core::DispatchWorkflowInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn cancel_ci_run(
        &self,
        idempotency_key: String,
        input: vibex_core::CancelCiRunInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn list_check_annotations(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        run_id: u64,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeCheckAnnotation>>;

    fn triage_ci_run(
        &self,
        input: vibex_core::TriageCiRunInput,
    ) -> BackendFuture<'_, vibex_core::CiTriageOutcome>;

    fn create_release_draft(
        &self,
        idempotency_key: String,
        input: vibex_core::CreateReleaseDraftInput,
    ) -> BackendFuture<'_, ForgeActionReceipt>;

    fn list_github_app_profiles(&self)
    -> BackendFuture<'_, Vec<vibex_core::ForgeGitHubAppProfile>>;

    fn save_github_app_profile(
        &self,
        input: vibex_core::SaveForgeGitHubAppProfileInput,
    ) -> BackendFuture<'_, vibex_core::SaveForgeGitHubAppProfileOutcome>;

    fn delete_github_app_profile(&self, profile_id: String) -> BackendFuture<'_, bool>;

    fn resolve_github_app_installation(
        &self,
        profile_id: String,
        repo: ForgeRepoRef,
    ) -> BackendFuture<'_, vibex_core::ResolveGitHubAppInstallationOutcome>;
}
