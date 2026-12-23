use vibex_core::{
    GitApplyPatchRequest, GitBlameRequest, GitBlameResponse, GitBranchListResponse,
    GitCommitDetail, GitCommitDetailRequest, GitCommitRequest, GitCommitResult, GitDiffRequest,
    GitDiffResponse, GitHistoryRequest, GitHistoryResponse, GitMergeRequest, GitMergeResult,
    GitProjectEligibility, GitRebaseRequest, GitRebaseResult, GitRemoteActionRequest,
    GitRemoteActionResult, GitStageRequest, GitStashDetail, GitStashDetailRequest, GitStashRequest,
    GitStashResult, GitStatusSummary, GitWorktreeArchiveRequest,
    GitWorktreeAssistanceSessionRequest, GitWorktreeConflictResolveRequest,
    GitWorktreeConflictStageRequest, GitWorktreeCreateRequest, GitWorktreeCreateResult,
    GitWorktreeDestructivePreflight, GitWorktreeDiscardRequest, GitWorktreeLifecycleSnapshot,
    GitWorktreeMergePlan, GitWorktreeMergeRequest, GitWorktreeOperationRecord,
    GitWorktreeOperationRequest, GitWorktreeReadinessRecord, GitWorktreeReadinessRequest,
    GitWorktreeRestoreRequest, WorkspaceId,
};

use crate::{BackendBound, BackendFuture, MutationRequest};

pub trait GitBackend: BackendBound {
    fn git_status(&self, workspace_id: WorkspaceId) -> BackendFuture<'_, GitStatusSummary>;

    fn git_diff(&self, request: GitDiffRequest) -> BackendFuture<'_, GitDiffResponse>;

    fn git_worktree_eligibility(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitProjectEligibility>;

    fn git_worktree_snapshot(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitWorktreeLifecycleSnapshot>;

    fn git_worktree_create(
        &self,
        request: MutationRequest<GitWorktreeCreateRequest>,
    ) -> BackendFuture<'_, GitWorktreeCreateResult>;

    fn git_worktree_readiness(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, Option<GitWorktreeReadinessRecord>>;

    fn git_worktree_set_readiness(
        &self,
        request: MutationRequest<GitWorktreeReadinessRequest>,
    ) -> BackendFuture<'_, GitWorktreeReadinessRecord>;

    fn git_worktree_merge_plan(
        &self,
        request: GitWorktreeMergeRequest,
    ) -> BackendFuture<'_, GitWorktreeMergePlan>;

    fn git_worktree_merge(
        &self,
        request: MutationRequest<GitWorktreeMergeRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord>;

    fn git_worktree_resolve_conflict(
        &self,
        request: MutationRequest<GitWorktreeConflictResolveRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord>;

    fn git_worktree_stage_conflicts(
        &self,
        request: MutationRequest<GitWorktreeConflictStageRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord>;

    fn git_worktree_bind_assistance_session(
        &self,
        request: MutationRequest<GitWorktreeAssistanceSessionRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord>;

    fn git_worktree_continue_merge(
        &self,
        request: MutationRequest<GitWorktreeOperationRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord>;

    fn git_worktree_abort_merge(
        &self,
        request: MutationRequest<GitWorktreeOperationRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord>;

    fn git_worktree_archive_preflight(
        &self,
        request: GitWorktreeArchiveRequest,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight>;

    fn git_worktree_archive(
        &self,
        request: MutationRequest<GitWorktreeArchiveRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord>;

    fn git_worktree_restore_preflight(
        &self,
        request: GitWorktreeRestoreRequest,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight>;

    fn git_worktree_restore(
        &self,
        request: MutationRequest<GitWorktreeRestoreRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord>;

    fn git_worktree_discard_preflight(
        &self,
        request: GitWorktreeDiscardRequest,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight>;

    fn git_worktree_discard(
        &self,
        request: MutationRequest<GitWorktreeDiscardRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord>;

    fn stage(
        &self,
        request: MutationRequest<GitStageRequest>,
    ) -> BackendFuture<'_, GitStatusSummary>;

    fn unstage(
        &self,
        request: MutationRequest<GitStageRequest>,
    ) -> BackendFuture<'_, GitStatusSummary>;

    fn git_apply_patch(
        &self,
        request: MutationRequest<GitApplyPatchRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "git_apply_patch_unavailable",
                "Hunk patch application is unavailable on this backend",
            ))
        })
    }

    fn commit(
        &self,
        request: MutationRequest<GitCommitRequest>,
    ) -> BackendFuture<'_, GitCommitResult>;

    /// Paged commit history for the workbench Git rail.
    ///
    /// The compact mobile workflow deliberately skips this, but the desktop
    /// workbench renders history, commit detail, and branch divergence, so the
    /// contract has to carry them for the desktop client to run fully against a
    /// remote authority.
    fn git_history(&self, request: GitHistoryRequest) -> BackendFuture<'_, GitHistoryResponse>;

    fn git_commit_detail(
        &self,
        request: GitCommitDetailRequest,
    ) -> BackendFuture<'_, GitCommitDetail>;

    fn git_blame(&self, request: GitBlameRequest) -> BackendFuture<'_, GitBlameResponse> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "git_blame_unavailable",
                "Git blame is unavailable on this backend",
            ))
        })
    }

    fn git_branch_list(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitBranchListResponse>;

    fn git_branch_checkout(
        &self,
        request: MutationRequest<vibex_core::GitBranchCheckoutRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "git_branch_checkout_unavailable",
                "Branch checkout is unavailable on this backend",
            ))
        })
    }

    fn git_branch_create(
        &self,
        request: MutationRequest<vibex_core::GitBranchCreateRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "git_branch_create_unavailable",
                "Branch creation is unavailable on this backend",
            ))
        })
    }

    fn git_branch_delete(
        &self,
        request: MutationRequest<vibex_core::GitBranchDeleteRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "git_branch_delete_unavailable",
                "Branch deletion is unavailable on this backend",
            ))
        })
    }

    fn git_branch_rename(
        &self,
        request: MutationRequest<vibex_core::GitBranchRenameRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "git_branch_rename_unavailable",
                "Branch rename is unavailable on this backend",
            ))
        })
    }

    /// Renames the branch backing a managed worktree.
    fn git_worktree_rename_branch(
        &self,
        workspace_id: WorkspaceId,
        new_branch: String,
    ) -> BackendFuture<'_, ()>;

    fn git_revert(
        &self,
        request: MutationRequest<GitStageRequest>,
    ) -> BackendFuture<'_, GitStatusSummary>;

    fn git_remote_action(
        &self,
        request: MutationRequest<GitRemoteActionRequest>,
    ) -> BackendFuture<'_, GitRemoteActionResult>;

    fn git_merge(
        &self,
        request: MutationRequest<GitMergeRequest>,
    ) -> BackendFuture<'_, GitMergeResult> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "git_merge_unavailable",
                "Git merge is unavailable on this backend",
            ))
        })
    }

    fn git_rebase(
        &self,
        request: MutationRequest<GitRebaseRequest>,
    ) -> BackendFuture<'_, GitRebaseResult> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "git_rebase_unavailable",
                "Git rebase is unavailable on this backend",
            ))
        })
    }

    fn git_stash(
        &self,
        request: MutationRequest<GitStashRequest>,
    ) -> BackendFuture<'_, GitStashResult> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "git_stash_unavailable",
                "Git stash is unavailable on this backend",
            ))
        })
    }

    fn git_stash_detail(
        &self,
        request: GitStashDetailRequest,
    ) -> BackendFuture<'_, GitStashDetail> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "git_stash_unavailable",
                "Git stash detail is unavailable on this backend",
            ))
        })
    }
}
