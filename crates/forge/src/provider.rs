//! Trait-based Forge provider abstraction and registry.
//!
//! Capabilities are decomposed into focused traits (`ChangeRequestProvider`,
//! `IssueProvider`, `CiRunProvider`, `ReleaseProvider`) behind `ForgeProvider`
//! so GitHub (`gh`), GitLab (`glab`), and Forgejo/Gitea (`tea`/`fj`) can plug in
//! without coupling desktop or mobile layers to any specific hosting platform.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use vibex_core::{
    AddForgeReactionInput, AddProjectDraftIssueInput, CancelCiRunInput, ChangeRequestDetail,
    ChangeRequestListQuery, ChangeRequestPage, ChangeRequestSummary, CiRunListQuery, CiRunPage,
    CloseChangeRequestInput, CreateChangeRequestInput, CreateIssueInput, CreateReleaseDraftInput,
    DispatchWorkflowInput, ForgeCapabilities, ForgeCheckAnnotation, ForgeCiJob, ForgeDiffFile,
    ForgeEntityKind, ForgeIssueDetail, ForgeKind, ForgeProjectBoard, ForgeReadiness,
    ForgeReleaseDetail, ForgeReleaseSummary, ForgeRepoLabel, ForgeRepoRef, ForgeWorkflowDefinition,
    IssueListQuery, IssuePage, MergeChangeRequestInput, PostCommentInput, RedactedLogTail,
    ReplyReviewThreadInput, RerunCiInput, SetIssueStateInput, SetReviewThreadResolvedInput,
    SubmitReviewInput, UpdateForgeEntityInput, UpdateProjectItemStatusInput,
};

use crate::error::{ForgeError, ForgeResult};

/// Context passed to provider calls for host/account routing and idempotency.
#[derive(Clone, Default)]
pub struct ForgeCallContext {
    /// Effective actor login for rate-limit bucketing, dedup keys, and
    /// `gh auth token --user <login>` fallback when `ephemeral_token` is `None`.
    pub account_login: Option<String>,
    /// Optional pre-minted bearer token (e.g. GitHub App `ghs_...` installation
    /// token). Never printed in `Debug` or persisted to disk; injected solely
    /// into the spawned CLI subprocess environment.
    pub ephemeral_token: Option<String>,
    pub op_marker: Option<String>,
}

impl std::fmt::Debug for ForgeCallContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeCallContext")
            .field("account_login", &self.account_login)
            .field(
                "ephemeral_token",
                &self.ephemeral_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("op_marker", &self.op_marker)
            .finish()
    }
}

/// Returned by write operations after remote execution succeeds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteWriteOutcome {
    pub entity_number: Option<u64>,
    pub html_url: Option<String>,
    pub message: Option<String>,
}

/// Top-level Forge provider trait implemented per hosting platform.
#[async_trait]
pub trait ForgeProvider: Send + Sync {
    fn kind(&self) -> ForgeKind;
    fn capabilities(&self) -> ForgeCapabilities;
    async fn probe_readiness(
        &self,
        host: &str,
        account_login: Option<&str>,
    ) -> ForgeResult<ForgeReadiness>;

    fn change_requests(&self) -> Option<&dyn ChangeRequestProvider> {
        None
    }
    fn issues(&self) -> Option<&dyn IssueProvider> {
        None
    }
    fn ci_runs(&self) -> Option<&dyn CiRunProvider> {
        None
    }
    fn releases(&self) -> Option<&dyn ReleaseProvider> {
        None
    }
    fn project_boards(&self) -> Option<&dyn ProjectBoardProvider> {
        None
    }
}

/// Pull Request / Merge Request operations.
#[async_trait]
pub trait ChangeRequestProvider: Send + Sync {
    async fn list_change_requests(
        &self,
        repo: &ForgeRepoRef,
        query: &ChangeRequestListQuery,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<ChangeRequestPage>;

    async fn get_change_request_detail(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<ChangeRequestDetail>;

    async fn get_change_request_for_branch(
        &self,
        repo: &ForgeRepoRef,
        branch: &str,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Option<ChangeRequestSummary>>;

    async fn get_change_request_diff(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeDiffFile>>;

    async fn create_change_request(
        &self,
        input: &CreateChangeRequestInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome>;

    async fn submit_review(
        &self,
        input: &SubmitReviewInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome>;

    async fn reply_review_thread(
        &self,
        _input: &ReplyReviewThreadInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        Err(ForgeError::Unsupported(
            "replying to review threads is not supported by this provider".to_string(),
        ))
    }

    async fn set_review_thread_resolved(
        &self,
        _input: &SetReviewThreadResolvedInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        Err(ForgeError::Unsupported(
            "resolving review threads is not supported by this provider".to_string(),
        ))
    }

    async fn merge_change_request(
        &self,
        input: &MergeChangeRequestInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome>;

    async fn close_change_request(
        &self,
        _input: &CloseChangeRequestInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        Err(ForgeError::Unsupported(
            "closing change requests is not supported by this provider".to_string(),
        ))
    }

    async fn update_change_request(
        &self,
        _input: &UpdateForgeEntityInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        Err(ForgeError::Unsupported(
            "editing change requests is not supported by this provider".to_string(),
        ))
    }

    async fn post_comment(
        &self,
        input: &PostCommentInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome>;

    /// Reconciles an `Unknown` ledger operation by searching for `op_marker` or checking state.
    async fn reconcile_marker(
        &self,
        repo: &ForgeRepoRef,
        entity_kind: ForgeEntityKind,
        entity_number: Option<u64>,
        op_marker: &str,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Option<RemoteWriteOutcome>>;
}

/// Issue operations.
#[async_trait]
pub trait IssueProvider: Send + Sync {
    async fn list_issues(
        &self,
        repo: &ForgeRepoRef,
        query: &IssueListQuery,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<IssuePage>;

    async fn get_issue_detail(
        &self,
        repo: &ForgeRepoRef,
        number: u64,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<ForgeIssueDetail>;

    async fn create_issue(
        &self,
        input: &CreateIssueInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome>;

    async fn update_issue(
        &self,
        _input: &UpdateForgeEntityInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        Err(ForgeError::Unsupported(
            "editing issues is not supported by this provider".to_string(),
        ))
    }

    async fn set_issue_state(
        &self,
        _input: &SetIssueStateInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        Err(ForgeError::Unsupported(
            "closing or reopening issues is not supported by this provider".to_string(),
        ))
    }

    async fn list_repo_labels(
        &self,
        _repo: &ForgeRepoRef,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeRepoLabel>> {
        Err(ForgeError::Unsupported(
            "listing repository labels is not supported by this provider".to_string(),
        ))
    }

    async fn add_reaction(
        &self,
        _input: &AddForgeReactionInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        Err(ForgeError::Unsupported(
            "adding emoji reactions is not supported by this provider".to_string(),
        ))
    }
}

/// CI Workflow / Pipeline operations.
#[async_trait]
pub trait CiRunProvider: Send + Sync {
    async fn list_ci_runs(
        &self,
        repo: &ForgeRepoRef,
        query: &CiRunListQuery,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<CiRunPage>;

    async fn list_ci_run_jobs(
        &self,
        _repo: &ForgeRepoRef,
        _run_id: u64,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeCiJob>> {
        Ok(Vec::new())
    }

    async fn get_failed_log_tail(
        &self,
        repo: &ForgeRepoRef,
        run_id: u64,
        max_bytes: usize,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RedactedLogTail>;

    async fn rerun_ci(
        &self,
        input: &RerunCiInput,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome>;

    async fn list_workflows(
        &self,
        _repo: &ForgeRepoRef,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeWorkflowDefinition>> {
        Ok(Vec::new())
    }

    async fn dispatch_workflow(
        &self,
        _input: &DispatchWorkflowInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        Err(ForgeError::Unsupported(
            "manual workflow dispatch is not supported by this provider".to_string(),
        ))
    }

    async fn cancel_ci_run(
        &self,
        _input: &CancelCiRunInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        Err(ForgeError::Unsupported(
            "canceling CI runs is not supported by this provider".to_string(),
        ))
    }

    async fn list_check_annotations(
        &self,
        _repo: &ForgeRepoRef,
        _run_id: u64,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeCheckAnnotation>> {
        Ok(Vec::new())
    }
}

/// Release operations.
#[async_trait]
pub trait ReleaseProvider: Send + Sync {
    async fn list_releases(
        &self,
        repo: &ForgeRepoRef,
        limit: u32,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeReleaseSummary>>;

    async fn get_release(
        &self,
        _repo: &ForgeRepoRef,
        _tag_name: &str,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<ForgeReleaseDetail> {
        Err(ForgeError::Unsupported(
            "release detail is not supported by this provider".to_string(),
        ))
    }

    async fn create_release_draft(
        &self,
        _input: &CreateReleaseDraftInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        Err(ForgeError::Unsupported(
            "creating release drafts is not supported by this provider".to_string(),
        ))
    }
}

/// Project Board operations (e.g. GitHub Projects V2).
#[async_trait]
pub trait ProjectBoardProvider: Send + Sync {
    async fn list_project_boards(
        &self,
        repo: &ForgeRepoRef,
        limit: u32,
        ctx: &ForgeCallContext,
    ) -> ForgeResult<Vec<ForgeProjectBoard>>;

    async fn update_project_item_status(
        &self,
        _input: &UpdateProjectItemStatusInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        Err(ForgeError::Unsupported(
            "updating project board item status is not supported by this provider".to_string(),
        ))
    }

    async fn add_project_draft_issue(
        &self,
        _input: &AddProjectDraftIssueInput,
        _ctx: &ForgeCallContext,
    ) -> ForgeResult<RemoteWriteOutcome> {
        Err(ForgeError::Unsupported(
            "creating project draft issues is not supported by this provider".to_string(),
        ))
    }
}

/// Registry mapping `ForgeKind` to concrete `ForgeProvider` implementations.
#[derive(Default)]
pub struct ForgeRegistry {
    providers: HashMap<ForgeKind, Arc<dyn ForgeProvider>>,
}

impl ForgeRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, provider: Arc<dyn ForgeProvider>) {
        self.providers.insert(provider.kind(), provider);
    }

    pub fn get(&self, kind: ForgeKind) -> ForgeResult<Arc<dyn ForgeProvider>> {
        self.providers.get(&kind).cloned().ok_or_else(|| {
            ForgeError::Unsupported(format!(
                "no forge provider registered for {}",
                kind.display_name()
            ))
        })
    }

    pub fn supported_kinds(&self) -> Vec<ForgeKind> {
        self.providers.keys().copied().collect()
    }
}
