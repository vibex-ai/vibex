//! Shared Forge & Repository Hub domain contracts.
//!
//! Neutral across Git hosting platforms (`ForgeKind`), with GitHub (`gh` CLI)
//! as the initial provider and `ForgeCapabilities` driving platform-specific
//! UI terminology (`Pull Requests` vs `Merge Requests`, `Actions` vs `Pipelines`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    BotId, BotItemId, BotItemStatus, ProjectId, ProviderSecretBackend, VibexSessionId, WorkspaceId,
};

/// Supported Git hosting platforms.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ForgeKind {
    GitHub,
    GitLab,
    Forgejo,
    Gitea,
    Gitee,
    Bitbucket,
}

impl ForgeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
            Self::Forgejo => "forgejo",
            Self::Gitea => "gitea",
            Self::Gitee => "gitee",
            Self::Bitbucket => "bitbucket",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
            Self::Forgejo => "Forgejo",
            Self::Gitea => "Gitea",
            Self::Gitee => "Gitee",
            Self::Bitbucket => "Bitbucket",
        }
    }
}

/// Merge strategy supported by a Forge provider.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }
}

/// Review submission verdict.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReviewEvent {
    Comment,
    Approve,
    RequestChanges,
}

/// Capability and terminology descriptor declared by an active Forge adapter.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeCapabilities {
    pub kind: ForgeKind,
    pub pull_requests: bool,
    pub issues: bool,
    pub ci_runs: bool,
    pub releases: bool,
    pub project_boards: bool,
    pub draft_review_threads: bool,
    pub merge_methods: Vec<MergeMethod>,
    /// Platform-native entity nouns rendered by Desktop and Mobile UIs.
    pub change_request_singular: String,
    pub change_request_plural: String,
    pub change_request_short: String,
    pub ci_label: String,
}

impl ForgeCapabilities {
    pub fn github() -> Self {
        Self {
            kind: ForgeKind::GitHub,
            pull_requests: true,
            issues: true,
            ci_runs: true,
            releases: true,
            project_boards: true,
            draft_review_threads: true,
            merge_methods: vec![MergeMethod::Squash, MergeMethod::Merge, MergeMethod::Rebase],
            change_request_singular: "Pull Request".to_string(),
            change_request_plural: "Pull Requests".to_string(),
            change_request_short: "PR".to_string(),
            ci_label: "Actions".to_string(),
        }
    }

    pub fn gitlab() -> Self {
        Self {
            kind: ForgeKind::GitLab,
            pull_requests: true,
            issues: true,
            ci_runs: true,
            releases: true,
            project_boards: false,
            draft_review_threads: false,
            merge_methods: vec![MergeMethod::Merge, MergeMethod::Squash, MergeMethod::Rebase],
            change_request_singular: "Merge Request".to_string(),
            change_request_plural: "Merge Requests".to_string(),
            change_request_short: "MR".to_string(),
            ci_label: "Pipelines".to_string(),
        }
    }

    pub fn forgejo_like(kind: ForgeKind) -> Self {
        Self {
            kind,
            pull_requests: true,
            issues: true,
            ci_runs: false,
            releases: false,
            project_boards: false,
            draft_review_threads: false,
            merge_methods: vec![MergeMethod::Merge, MergeMethod::Squash, MergeMethod::Rebase],
            change_request_singular: "Pull Request".to_string(),
            change_request_plural: "Pull Requests".to_string(),
            change_request_short: "PR".to_string(),
            ci_label: "Actions".to_string(),
        }
    }
}

/// Canonical remote repository reference resolved from local git remotes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct ForgeRepoRef {
    pub kind: ForgeKind,
    /// Lowercase normalized host, e.g. `"github.com"` or a GHES hostname.
    pub host: String,
    /// Organization, user, or nested group path.
    pub owner: String,
    /// Repository name without `.git` suffix.
    pub name: String,
    /// Local git remote name, e.g. `"origin"` or `"upstream"`.
    pub remote_name: String,
}

impl ForgeRepoRef {
    /// Canonical stable key (`"<host>/<owner>/<name>"`) used in SQLite tables.
    pub fn repo_key(&self) -> String {
        format!("{}/{}/{}", self.host, self.owner, self.name)
    }

    /// Short slug (`"<owner>/<name>"`).
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// Canonical external reference key stored on `BotSessionLink.external_ref`.
    pub fn external_ref_key(&self, kind: ForgeEntityKind, number: u64) -> String {
        format!("forge:{}:{}#{}", kind.as_str(), self.repo_key(), number)
    }
}

/// Optional non-secret per-workspace CLI account selector (never holds tokens).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct ForgeAccountBinding {
    pub host: String,
    pub login: String,
}

/// Persisted binding between a local workspace and its resolved Forge repository.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeWorkspaceBinding {
    pub workspace_id: WorkspaceId,
    pub repo: ForgeRepoRef,
    #[serde(default)]
    pub account_login: Option<String>,
    pub updated_at_ms: i64,
}

/// Decomposed CLI & authentication readiness probe.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReadiness {
    pub kind: ForgeKind,
    pub host: String,
    pub binary_present: bool,
    #[serde(default)]
    pub cli_version: Option<String>,
    pub version_supported: bool,
    pub authenticated: bool,
    #[serde(default)]
    pub active_login: Option<String>,
    #[serde(default)]
    pub missing_scopes: Vec<String>,
    #[serde(default)]
    pub rate_limit_reset_at_ms: Option<i64>,
    #[serde(default)]
    pub diagnostic: Option<String>,
}

impl ForgeReadiness {
    pub fn is_ready(&self) -> bool {
        self.binary_present
            && self.version_supported
            && self.authenticated
            && self.missing_scopes.is_empty()
    }
}

/// Pull Request / Merge Request lifecycle state.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ChangeRequestState {
    Draft,
    Open,
    Merged,
    Closed,
}

/// Aggregated CI check status across a commit or workflow run.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CheckRollupState {
    None,
    Pending,
    Passing,
    Failing,
    Cancelled,
}

/// Compact Pull Request / Merge Request summary for lists and cards.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestSummary {
    pub repo: ForgeRepoRef,
    pub number: u64,
    pub title: String,
    pub state: ChangeRequestState,
    pub author_login: String,
    pub head_ref: String,
    pub head_sha: String,
    pub base_ref: String,
    pub is_cross_repository: bool,
    #[serde(default)]
    pub review_decision: Option<String>,
    pub check_rollup: CheckRollupState,
    #[serde(default)]
    pub checks_passed: u32,
    #[serde(default)]
    pub checks_total: u32,
    #[serde(default)]
    pub mergeable: Option<String>,
    pub comment_count: u32,
    pub unresolved_thread_count: u32,
    pub additions: u32,
    pub deletions: u32,
    pub changed_files: u32,
    pub html_url: String,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub linked_session_ids: Vec<String>,
    #[serde(default)]
    pub linked_bot_item_ids: Vec<String>,
    #[serde(default)]
    pub linked_issue_numbers: Vec<u64>,
}

/// Individual CI check run or job.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeCheckRun {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub workflow_name: Option<String>,
    #[serde(default)]
    pub run_id: Option<u64>,
    #[serde(default)]
    pub job_id: Option<u64>,
    pub status: CheckRollupState,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub details_url: Option<String>,
    #[serde(default)]
    pub started_at_ms: Option<i64>,
    #[serde(default)]
    pub completed_at_ms: Option<i64>,
}

/// Comment on a PR, Issue, or review thread.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeComment {
    pub id: String,
    pub author_login: String,
    pub body: String,
    pub html_url: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub op_marker: Option<String>,
}

/// Submitted Pull Request review verdict and optional summary comment.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReview {
    pub id: String,
    pub author_login: String,
    pub state: String,
    pub body: String,
    pub html_url: String,
    pub submitted_at_ms: i64,
}

/// Code review thread anchored to a file and line.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewThread {
    pub id: String,
    pub path: String,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub side: Option<String>,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub comments: Vec<ForgeComment>,
}

/// Per-file diff metadata inside a Change Request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeDiffFile {
    pub path: String,
    #[serde(default)]
    pub previous_path: Option<String>,
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    #[serde(default)]
    pub patch: Option<String>,
    pub truncated: bool,
    pub viewed: bool,
}

/// Full detail payload for a selected Change Request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestDetail {
    pub summary: ChangeRequestSummary,
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
    #[serde(default)]
    pub requested_reviewers: Vec<String>,
    pub commits_count: u32,
    #[serde(default)]
    pub checks: Vec<ForgeCheckRun>,
    #[serde(default)]
    pub reviews: Vec<ForgeReview>,
    #[serde(default)]
    pub timeline_comments: Vec<ForgeComment>,
    #[serde(default)]
    pub review_threads: Vec<ForgeReviewThread>,
    #[serde(default)]
    pub usage_attribution: Option<ForgeUsageAttribution>,
}

/// Compact Issue summary for lists and cross-references.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeIssueSummary {
    pub repo: ForgeRepoRef,
    pub number: u64,
    pub title: String,
    pub state: String,
    pub author_login: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
    pub comment_count: u32,
    pub html_url: String,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub linked_session_ids: Vec<String>,
    #[serde(default)]
    pub linked_bot_item_ids: Vec<String>,
    #[serde(default)]
    pub linked_pr_numbers: Vec<u64>,
}

/// Full detail payload for a selected Issue.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeIssueDetail {
    pub summary: ForgeIssueSummary,
    pub body: String,
    #[serde(default)]
    pub comments: Vec<ForgeComment>,
    #[serde(default)]
    pub usage_attribution: Option<ForgeUsageAttribution>,
}

/// CI workflow / pipeline run summary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeWorkflowRun {
    pub repo: ForgeRepoRef,
    pub run_id: u64,
    pub workflow_name: String,
    pub display_title: String,
    pub head_branch: String,
    pub head_sha: String,
    pub event: String,
    pub status: CheckRollupState,
    pub html_url: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Individual step within a CI workflow job.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeCiStep {
    pub number: u32,
    pub name: String,
    pub state: CheckRollupState,
    #[serde(default)]
    pub duration_ms: Option<u64>,
}

/// Job belonging to a CI workflow / pipeline run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeCiJob {
    pub job_id: u64,
    pub name: String,
    pub state: CheckRollupState,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub started_at_ms: Option<i64>,
    #[serde(default)]
    pub completed_at_ms: Option<i64>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub steps: Vec<ForgeCiStep>,
}

/// Release summary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReleaseSummary {
    pub repo: ForgeRepoRef,
    pub tag_name: String,
    pub name: String,
    pub is_draft: bool,
    pub is_prerelease: bool,
    pub is_latest: bool,
    pub html_url: String,
    #[serde(default)]
    pub published_at_ms: Option<i64>,
}

/// Downloadable binary or file asset attached to a release.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReleaseAsset {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub label: Option<String>,
    pub size_bytes: u64,
    pub download_count: u64,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub digest: Option<String>,
    pub download_url: String,
    #[serde(default)]
    pub updated_at_ms: Option<i64>,
}

/// Full release detail including Markdown release notes and downloadable assets.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReleaseDetail {
    pub summary: ForgeReleaseSummary,
    pub body: String,
    #[serde(default)]
    pub author_login: Option<String>,
    #[serde(default)]
    pub target_commitish: Option<String>,
    #[serde(default)]
    pub created_at_ms: Option<i64>,
    #[serde(default)]
    pub tarball_url: Option<String>,
    #[serde(default)]
    pub zipball_url: Option<String>,
    #[serde(default)]
    pub assets: Vec<ForgeReleaseAsset>,
}

/// Redacted & classified failed CI log tail.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RedactedLogTail {
    pub repo: ForgeRepoRef,
    pub run_id: u64,
    pub failure_categories: Vec<String>,
    pub content: String,
    pub truncated: bool,
    pub redacted_secrets_count: u32,
}

/// Lifecycle state rendered by the compact branch PR/CI card on Desktop Git Rail & Mobile Changes.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum BranchForgeLifecycle {
    NotReady,
    DefaultBranch,
    NoPr,
    OpenFailing,
    OpenPending,
    ReadyToMerge,
    Merged,
}

/// Compact projection for the current branch's Forge status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BranchForgeStatus {
    pub workspace_id: WorkspaceId,
    pub branch: String,
    pub lifecycle: BranchForgeLifecycle,
    #[serde(default)]
    pub repo: Option<ForgeRepoRef>,
    #[serde(default)]
    pub capabilities: Option<ForgeCapabilities>,
    #[serde(default)]
    pub readiness: Option<ForgeReadiness>,
    #[serde(default)]
    pub active_pr: Option<ChangeRequestSummary>,
    pub open_pr_count: u32,
    #[serde(default)]
    pub cleanup_offer: Option<MergeCleanupOffer>,
    pub stale: bool,
    #[serde(default)]
    pub rate_limit_reset_at_ms: Option<i64>,
}

/// Forge entity type referenced in session links and external refs.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ForgeEntityKind {
    Pr,
    Issue,
}

impl ForgeEntityKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pr => "pr",
            Self::Issue => "issue",
        }
    }
}

/// Confidence tier of a Session <-> Forge entity binding.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ForgeLinkStrength {
    Strong,
    Suggested,
}

/// Origin of a Session <-> Forge entity binding.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ForgeLinkSource {
    Branch,
    CliIntercept,
    CreatedByVibex,
    Manual,
    TranscriptScan,
}

/// Durable binding between a Vibex session and a Forge PR or Issue.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionForgeLink {
    pub id: String,
    pub session_id: VibexSessionId,
    pub repo_key: String,
    pub entity_kind: ForgeEntityKind,
    pub entity_number: u64,
    pub strength: ForgeLinkStrength,
    pub source: ForgeLinkSource,
    #[serde(default)]
    pub dismissed_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

/// Post-merge worktree cleanup offer state synchronized across Desktop and Mobile.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum MergeCleanupStatus {
    Pending,
    Cleaned,
    Kept,
}

/// Server-persisted post-merge worktree cleanup offer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MergeCleanupOffer {
    pub repo_key: String,
    pub pr_number: u64,
    pub worktree_path: String,
    pub status: MergeCleanupStatus,
    #[serde(default)]
    pub decided_at_ms: Option<i64>,
    #[serde(default)]
    pub decided_by_client: Option<String>,
}

/// Uncommitted local PR review draft comment queued before batch submission.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewDraft {
    pub id: String,
    pub repo_key: String,
    pub pr_number: u64,
    pub head_sha: String,
    pub file_path: String,
    #[serde(default)]
    pub line_number: Option<u32>,
    #[serde(default)]
    pub side: Option<String>,
    pub body: String,
    pub created_at_ms: i64,
}

/// Four-stage write-operation ledger state machine.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ForgeActionState {
    Prepared,
    Attempted,
    Committed,
    NotExecuted,
    Unknown,
}

/// Durable write-operation ledger row enforcing idempotency & crash reconciliation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeActionLedgerEntry {
    pub idempotency_key: String,
    pub action_kind: String,
    pub repo_key: String,
    #[serde(default)]
    pub entity_number: Option<u64>,
    #[serde(default)]
    pub expected_head_sha: Option<String>,
    pub op_marker: String,
    pub state: ForgeActionState,
    #[serde(default)]
    pub remote_ref_json: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Receipt returned to callers after an idempotent Forge write completes or replays.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeActionReceipt {
    pub idempotency_key: String,
    pub state: ForgeActionState,
    pub replayed: bool,
    #[serde(default)]
    pub entity_number: Option<u64>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

/// Aggregated AI token and cost attribution rolled up for a PR or Issue.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeUsageAttribution {
    pub linked_session_count: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub total_tokens: u64,
    /// Estimated cost in micro-USD (`$1.00 = 1_000_000`) to avoid float drift.
    pub estimated_cost_micro_usd: u64,
    pub ci_autofix_attempts: u32,
}

/// Reviewer suggestions and template content discovered from repository conventions.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeRepoConventions {
    #[serde(default)]
    pub pr_template: Option<String>,
    #[serde(default)]
    pub issue_templates: Vec<String>,
    #[serde(default)]
    pub suggested_reviewers: Vec<String>,
}

// ---------------------------------------------------------------------------
// Query, Page & Mutation Request DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestListQuery {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub repo: Option<ForgeRepoRef>,
    #[serde(default)]
    pub state: Option<String>, // "open" | "closed" | "merged" | "all"
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub review_requested: bool,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default = "default_page_limit")]
    pub limit: u32,
    #[serde(default)]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestPage {
    pub items: Vec<ChangeRequestSummary>,
    #[serde(default)]
    pub next_cursor: Option<String>,
    pub stale: bool,
    #[serde(default)]
    pub rate_limit_reset_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IssueListQuery {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub repo: Option<ForgeRepoRef>,
    #[serde(default)]
    pub state: Option<String>, // "open" | "closed" | "all"
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default = "default_page_limit")]
    pub limit: u32,
    #[serde(default)]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IssuePage {
    pub items: Vec<ForgeIssueSummary>,
    #[serde(default)]
    pub next_cursor: Option<String>,
    pub stale: bool,
    #[serde(default)]
    pub rate_limit_reset_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CiRunListQuery {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub repo: Option<ForgeRepoRef>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default = "default_page_limit")]
    pub limit: u32,
    #[serde(default)]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CiRunPage {
    pub items: Vec<ForgeWorkflowRun>,
    #[serde(default)]
    pub next_cursor: Option<String>,
    pub stale: bool,
    #[serde(default)]
    pub rate_limit_reset_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CreateChangeRequestInput {
    pub workspace_id: WorkspaceId,
    pub repo: ForgeRepoRef,
    pub title: String,
    pub body: String,
    pub head_ref: String,
    pub base_ref: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub reviewers: Vec<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub session_id: Option<VibexSessionId>,
    #[serde(default)]
    pub linked_issue_number: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SubmitReviewInput {
    pub repo: ForgeRepoRef,
    pub pr_number: u64,
    pub event: ReviewEvent,
    pub body: String,
    /// Must be `true` when `event == ReviewEvent::Approve` to enforce human confirmation.
    #[serde(default)]
    pub human_confirmed: bool,
    #[serde(default)]
    pub include_local_drafts: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReplyReviewThreadInput {
    pub repo: ForgeRepoRef,
    pub pr_number: u64,
    pub thread_id: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SetReviewThreadResolvedInput {
    pub repo: ForgeRepoRef,
    pub pr_number: u64,
    pub thread_id: String,
    pub resolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PostCommentInput {
    pub repo: ForgeRepoRef,
    pub entity_kind: ForgeEntityKind,
    pub entity_number: u64,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MergeChangeRequestInput {
    pub repo: ForgeRepoRef,
    pub pr_number: u64,
    /// Mandatory commit SHA pin checked against remote head before merging.
    pub expected_head_sha: String,
    pub method: MergeMethod,
    #[serde(default)]
    pub delete_branch: bool,
    #[serde(default)]
    pub commit_title: Option<String>,
    #[serde(default)]
    pub commit_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CreateIssueInput {
    pub repo: ForgeRepoRef,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
    #[serde(default)]
    pub session_id: Option<VibexSessionId>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RerunCiInput {
    pub repo: ForgeRepoRef,
    pub run_id: u64,
    #[serde(default = "default_true")]
    pub failed_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkSessionForgeInput {
    pub session_id: VibexSessionId,
    pub repo_key: String,
    pub entity_kind: ForgeEntityKind,
    pub entity_number: u64,
    pub strength: ForgeLinkStrength,
    pub source: ForgeLinkSource,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DispatchIssueToBotInput {
    pub workspace_id: WorkspaceId,
    pub repo: ForgeRepoRef,
    pub issue_number: u64,
    #[serde(default)]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub instruction: Option<String>,
}

/// Compact summary returned after handing off a Forge Issue to a Vibex Bot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DispatchedBotItemSummary {
    pub item_id: BotItemId,
    pub bot_id: String,
    pub number: u64,
    pub title: String,
    pub status: BotItemStatus,
    pub reused_existing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MergeCleanupDecisionInput {
    pub repo_key: String,
    pub pr_number: u64,
    pub worktree_path: String,
    pub decision: MergeCleanupStatus,
    #[serde(default)]
    pub client_id: Option<String>,
}

/// Input to close a pull request / merge request through the action ledger.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloseChangeRequestInput {
    pub repo: ForgeRepoRef,
    pub pr_number: u64,
    #[serde(default)]
    pub comment: Option<String>,
}

/// Input to check out a PR into an isolated ephemeral worktree for local preview.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreviewPrInput {
    pub workspace_id: WorkspaceId,
    pub repo: ForgeRepoRef,
    pub pr_number: u64,
    pub head_ref: String,
    #[serde(default)]
    pub is_cross_repository: bool,
    /// Must be `true` when `is_cross_repository` is true (§5.3 fork isolation invariant).
    #[serde(default)]
    pub confirmed_external_fork: bool,
    #[serde(default)]
    pub preview_url: Option<String>,
}

/// Result of provisioning an ephemeral PR preview worktree.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreviewPrOutcome {
    pub workspace_id: WorkspaceId,
    pub pr_number: u64,
    pub branch_name: String,
    pub worktree_path: String,
    #[serde(default)]
    pub preview_url: Option<String>,
}

/// Input to tear down an ephemeral PR preview worktree.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TeardownPrPreviewInput {
    pub workspace_id: WorkspaceId,
    pub worktree_path: String,
    #[serde(default)]
    pub force: bool,
}

/// Summary of startup/explicit unknown-ledger reconciliation.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeLedgerReconcileSummary {
    pub inspected: u32,
    pub reconciled_committed: u32,
    pub reconciled_not_executed: u32,
    pub still_unknown: u32,
}

/// GitHub Projects V2 board item (P3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeProjectItem {
    pub id: String,
    pub title: String,
    pub status: String,
    #[serde(default)]
    pub entity_kind: Option<ForgeEntityKind>,
    #[serde(default)]
    pub entity_number: Option<u64>,
    #[serde(default)]
    pub repo_full_name: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
}

/// Request to edit title, body, labels, or assignees on a PR or Issue.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateForgeEntityInput {
    pub repo: ForgeRepoRef,
    pub entity_kind: ForgeEntityKind,
    pub number: u64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub add_labels: Vec<String>,
    #[serde(default)]
    pub remove_labels: Vec<String>,
    #[serde(default)]
    pub add_assignees: Vec<String>,
    #[serde(default)]
    pub remove_assignees: Vec<String>,
}

/// Request to close or reopen an issue.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SetIssueStateInput {
    pub repo: ForgeRepoRef,
    pub number: u64,
    pub closed: bool,
}

/// Request to move a GitHub Projects V2 item to a different Status column (or clear it).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProjectItemStatusInput {
    pub repo: ForgeRepoRef,
    pub project_id: String,
    pub item_id: String,
    pub field_id: String,
    #[serde(default)]
    pub option_id: Option<String>,
}

/// Request to add a quick draft issue to a GitHub Projects V2 board.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AddProjectDraftIssueInput {
    pub repo: ForgeRepoRef,
    pub project_id: String,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub status_field_id: Option<String>,
    #[serde(default)]
    pub status_option_id: Option<String>,
}

/// Column grouping items by `Status` on a GitHub Projects V2 board.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeProjectColumn {
    pub name: String,
    #[serde(default)]
    pub option_id: Option<String>,
    #[serde(default)]
    pub items: Vec<ForgeProjectItem>,
}

/// GitHub Projects V2 board snapshot (P3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeProjectBoard {
    pub id: String,
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub status_field_id: Option<String>,
    #[serde(default)]
    pub columns: Vec<ForgeProjectColumn>,
}

// ---------------------------------------------------------------------------
// Bot Repository Authorization (L2) & Steward Automation (L3)
// ---------------------------------------------------------------------------

/// Remote repository access level granted to a persistent Bot (L2).
///
/// L1 (`BotRecord.allowed_project_ids`) automatically grants `ReadOnly`
/// visibility to the project's bound remote repository without permitting
/// external writes. L2 grants elevate or explicitly revoke remote access.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ForgeRepoAccessLevel {
    #[default]
    None,
    ReadOnly,
    AskToWrite,
    PolicyAutoWrite,
}

impl ForgeRepoAccessLevel {
    pub const fn can_read(self) -> bool {
        !matches!(self, Self::None)
    }

    pub const fn can_write_with_approval(self) -> bool {
        matches!(self, Self::AskToWrite | Self::PolicyAutoWrite)
    }

    pub const fn can_auto_write(self) -> bool {
        matches!(self, Self::PolicyAutoWrite)
    }
}

/// Persisted L2 grant linking a Bot to a canonical `repo_key`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BotForgeRepoGrant {
    pub bot_id: BotId,
    pub repo_key: String,
    pub access_level: ForgeRepoAccessLevel,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Resolved effective access for a Bot on a specific repository combining
/// L1 (`allowed_project_ids`), L2 (`forge_bot_repo_grants`), and L3
/// (`forge_repo_steward_bindings`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveBotRepoAccess {
    pub bot_id: BotId,
    pub repo_key: String,
    pub access_level: ForgeRepoAccessLevel,
    pub is_primary_steward: bool,
    pub steward_enabled: bool,
    pub has_local_project_access: bool,
    #[serde(default)]
    pub primary_project_id: Option<ProjectId>,
    #[serde(default)]
    pub primary_workspace_id: Option<WorkspaceId>,
}

/// Execution mode for one repository automation rule.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum AutomationRuleMode {
    Off,
    #[default]
    DraftOrAsk,
    Auto,
}

/// Depth of AI PR code review run by a repository steward.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStrictness {
    #[default]
    Standard,
    DeepMultiExpert,
}

/// Default list of well-known automated PR review bot logins recognized as
/// `RepoActorTrust::TrustedBot`.
pub fn default_trusted_review_bot_logins() -> Vec<String> {
    [
        "coderabbitai[bot]",
        "chatgpt-codex-connector[bot]",
        "copilot-pull-request-reviewer[bot]",
        "qodo-merge-pro[bot]",
        "greptile-apps[bot]",
        "sourcery-ai[bot]",
        "graphite-app[bot]",
        "sonarcloud[bot]",
        "codecov[bot]",
        "dependabot[bot]",
        "renovate[bot]",
        "github-actions[bot]",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// Scope controlling which repository Issues, PRs, and CI runs a Repo Steward
/// watches and automates.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum StewardWatchScope {
    /// Monitor all open Issues, PRs, and CI runs across the repository (owners/maintainers).
    #[default]
    Repository,
    /// Monitor only Issues and PRs authored by the bound `account_login` and CI runs
    /// belonging to those PR branches (contributors working on upstream/team repos).
    AuthoredByMe,
}

/// Per-repository automation policy owned by the L3 primary steward binding.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RepoAutomationPolicy {
    #[serde(default)]
    pub watch_scope: StewardWatchScope,
    #[serde(default = "default_auto_mode")]
    pub issue_triage_and_label: AutomationRuleMode,
    #[serde(default = "default_auto_mode")]
    pub issue_auto_reply: AutomationRuleMode,
    #[serde(default = "default_implement_label")]
    pub issue_implement_on_label: Option<String>,
    #[serde(default)]
    pub issue_implement_mode: AutomationRuleMode,

    #[serde(default)]
    pub pr_ai_review: AutomationRuleMode,
    #[serde(default)]
    pub pr_review_strictness: ReviewStrictness,
    #[serde(default = "default_auto_mode")]
    pub pr_address_owner_feedback: AutomationRuleMode,
    #[serde(default = "default_auto_mode")]
    pub pr_address_trusted_bot_feedback: AutomationRuleMode,
    #[serde(default)]
    pub pr_address_external_feedback: AutomationRuleMode,
    #[serde(default = "default_auto_mode")]
    pub pr_resolve_conflicts: AutomationRuleMode,
    #[serde(default)]
    pub pr_merge_when_green: AutomationRuleMode,

    #[serde(default = "default_auto_mode")]
    pub ci_triage_and_rerun_flake: AutomationRuleMode,
    #[serde(default = "default_auto_mode")]
    pub ci_auto_fix_pr: AutomationRuleMode,
    #[serde(default)]
    pub ci_watch_default_branch: AutomationRuleMode,
    #[serde(default)]
    pub workflow_dispatch: AutomationRuleMode,

    #[serde(default = "default_trusted_review_bot_logins")]
    pub trusted_bot_logins: Vec<String>,
    #[serde(default)]
    pub trusted_collaborator_logins: Vec<String>,
    #[serde(default = "default_true")]
    pub emoji_progress_reactions: bool,
    #[serde(default)]
    pub allow_fork_code_execution: bool,
}

impl Default for RepoAutomationPolicy {
    fn default() -> Self {
        Self {
            watch_scope: StewardWatchScope::Repository,
            issue_triage_and_label: AutomationRuleMode::Auto,
            issue_auto_reply: AutomationRuleMode::Auto,
            issue_implement_on_label: default_implement_label(),
            issue_implement_mode: AutomationRuleMode::DraftOrAsk,
            pr_ai_review: AutomationRuleMode::DraftOrAsk,
            pr_review_strictness: ReviewStrictness::Standard,
            pr_address_owner_feedback: AutomationRuleMode::Auto,
            pr_address_trusted_bot_feedback: AutomationRuleMode::Auto,
            pr_address_external_feedback: AutomationRuleMode::DraftOrAsk,
            pr_resolve_conflicts: AutomationRuleMode::Auto,
            pr_merge_when_green: AutomationRuleMode::DraftOrAsk,
            ci_triage_and_rerun_flake: AutomationRuleMode::Auto,
            ci_auto_fix_pr: AutomationRuleMode::Auto,
            ci_watch_default_branch: AutomationRuleMode::DraftOrAsk,
            workflow_dispatch: AutomationRuleMode::DraftOrAsk,
            trusted_bot_logins: default_trusted_review_bot_logins(),
            trusted_collaborator_logins: Vec::new(),
            emoji_progress_reactions: true,
            allow_fork_code_execution: false,
        }
    }
}

impl RepoAutomationPolicy {
    /// Downgrades `Auto` local code-mutation rules to `DraftOrAsk` when a steward
    /// runs in remote-only mode (no bound local project / worktree), while keeping
    /// rules that are explicitly `Off` disabled.
    pub fn downgrade_to_remote_only(&mut self) {
        fn downgrade(mode: &mut AutomationRuleMode) {
            if *mode == AutomationRuleMode::Auto {
                *mode = AutomationRuleMode::DraftOrAsk;
            }
        }
        downgrade(&mut self.issue_implement_mode);
        downgrade(&mut self.pr_address_owner_feedback);
        downgrade(&mut self.pr_address_trusted_bot_feedback);
        downgrade(&mut self.pr_resolve_conflicts);
        downgrade(&mut self.ci_auto_fix_pr);
    }
}

const fn default_auto_mode() -> AutomationRuleMode {
    AutomationRuleMode::Auto
}

fn default_implement_label() -> Option<String> {
    Some("bot:implement".to_string())
}

/// Reusable GitHub App identity profile stored without raw private keys.
///
/// The RSA private key PEM is kept exclusively in the host secret store
/// (OS Keychain on desktop, host-owned secret file on headless server) and
/// referenced via `private_key_secret_ref`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeGitHubAppProfile {
    pub id: String,
    pub host: String,
    pub app_id: u64,
    pub app_slug: String,
    pub bot_login: String,
    #[serde(default)]
    pub bot_user_id: Option<u64>,
    pub private_key_secret_ref: String,
    #[serde(default = "default_github_app_secret_backend")]
    pub secret_backend: ProviderSecretBackend,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

const fn default_github_app_secret_backend() -> ProviderSecretBackend {
    ProviderSecretBackend::OsKeychain
}

/// Input to verify and save a GitHub App identity profile.
///
/// Exactly one of `private_key_pem` or `private_key_path` must be provided
/// when creating a new profile. When updating an existing profile (`host` +
/// `app_id`), both may be omitted to re-verify using the stored private key.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SaveForgeGitHubAppProfileInput {
    pub host: String,
    pub app_id: u64,
    #[serde(default)]
    pub private_key_pem: Option<String>,
    #[serde(default)]
    pub private_key_path: Option<String>,
    /// Optional repository to auto-discover the App's installation ID on.
    #[serde(default)]
    pub verify_repo: Option<ForgeRepoRef>,
}

impl std::fmt::Debug for SaveForgeGitHubAppProfileInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaveForgeGitHubAppProfileInput")
            .field("host", &self.host)
            .field("app_id", &self.app_id)
            .field(
                "private_key_pem",
                &self.private_key_pem.as_ref().map(|_| "[REDACTED]"),
            )
            .field("private_key_path", &self.private_key_path)
            .field("verify_repo", &self.verify_repo)
            .finish()
    }
}

/// Result of verifying and saving a GitHub App identity profile.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SaveForgeGitHubAppProfileOutcome {
    pub profile: ForgeGitHubAppProfile,
    #[serde(default)]
    pub installation_id: Option<u64>,
    #[serde(default)]
    pub installed_on_repo: bool,
    #[serde(default)]
    pub permissions: BTreeMap<String, String>,
}

/// Result of resolving a saved GitHub App profile's installation on a repository.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolveGitHubAppInstallationOutcome {
    pub profile: ForgeGitHubAppProfile,
    pub installation_id: u64,
    #[serde(default)]
    pub permissions: BTreeMap<String, String>,
}

/// Authentication identity used by a Repo Steward when executing automated
/// Forge operations (distinct from the human owner's personal CLI account).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StewardAuthIdentity {
    /// Inherit the local `gh` / `glab` / `tea` CLI user session.
    #[default]
    InheritedCli,
    /// Authenticate automated Steward actions as a GitHub App installation (`<slug>[bot]`).
    GitHubApp {
        app_profile_id: String,
        installation_id: u64,
        bot_login: String,
        #[serde(default)]
        bot_user_id: Option<u64>,
    },
}

impl StewardAuthIdentity {
    pub const fn is_github_app(&self) -> bool {
        matches!(self, Self::GitHubApp { .. })
    }

    pub fn bot_login(&self) -> Option<&str> {
        match self {
            Self::InheritedCli => None,
            Self::GitHubApp { bot_login, .. } => {
                let trimmed = bot_login.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                }
            }
        }
    }

    pub fn app_profile_id(&self) -> Option<&str> {
        match self {
            Self::InheritedCli => None,
            Self::GitHubApp { app_profile_id, .. } => Some(app_profile_id.as_str()),
        }
    }
}

/// L3 binding assigning exactly one primary steward Bot to a canonical repo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RepoStewardBinding {
    pub repo_key: String,
    pub repo: ForgeRepoRef,
    #[serde(default)]
    pub primary_project_id: Option<ProjectId>,
    #[serde(default)]
    pub primary_workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub account_login: Option<String>,
    #[serde(default)]
    pub auth_identity: StewardAuthIdentity,
    pub bot_id: BotId,
    pub enabled: bool,
    pub policy: RepoAutomationPolicy,
    pub poll_interval_secs: u32,
    #[serde(default)]
    pub daily_budget_micro_usd: Option<u64>,
    pub max_concurrent_workers: u32,
    #[serde(default)]
    pub webhook_secret_ref: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl RepoStewardBinding {
    /// Human repository owner / maintainer login (used for Owner trust checks
    /// and `AuthoredByMe` scope even when automated execution runs as a GitHub App).
    pub fn human_owner_login(&self) -> Option<&str> {
        self.account_login
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Effective GitHub actor login used by automated Steward writes (used for
    /// self-comment loop suppression). Returns `<slug>[bot]` when bound to a
    /// GitHub App, otherwise falls back to the human CLI `account_login`.
    pub fn effective_bot_actor_login(&self) -> Option<&str> {
        self.auth_identity
            .bot_login()
            .or_else(|| self.human_owner_login())
    }
}

/// Stream tracked by `RepoEventWatcher` per repository.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum RepoEventStreamKind {
    Issues,
    Prs,
    Comments,
    CiRuns,
}

/// Durable cursor watermark for incremental repository event polling.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeEventCursor {
    pub repo_key: String,
    pub stream_kind: RepoEventStreamKind,
    pub last_updated_at_ms: i64,
    #[serde(default)]
    pub last_etag: Option<String>,
    #[serde(default)]
    pub last_seen_ids: Vec<String>,
    pub updated_at_ms: i64,
}

/// Trust tier assigned to the actor who triggered a GitHub repository event.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum RepoActorTrust {
    Owner,
    Collaborator,
    TrustedBot,
    External,
}

/// Policy gate outcome recorded for one observed repository event.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ForgeAutomationPolicyDecision {
    Auto,
    Ask,
    Skipped,
    BudgetBlocked,
}

/// Execution lifecycle state for one row in `forge_automation_runs`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ForgeAutomationRunStatus {
    Queued,
    Running,
    WaitingApproval,
    Done,
    Failed,
    Canceled,
}

/// Audited repository automation execution entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeAutomationRun {
    pub id: String,
    pub repo_key: String,
    pub bot_id: BotId,
    pub event_kind: String,
    pub entity_kind: String,
    pub entity_ref: String,
    pub dedup_digest: String,
    #[serde(default)]
    pub actor_login: Option<String>,
    pub actor_trust: RepoActorTrust,
    pub policy_decision: ForgeAutomationPolicyDecision,
    pub status: ForgeAutomationRunStatus,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub linked_bot_item_id: Option<BotItemId>,
    #[serde(default)]
    pub linked_session_id: Option<VibexSessionId>,
    #[serde(default)]
    pub linked_offer_id: Option<String>,
    #[serde(default)]
    pub tokens_used: u64,
    #[serde(default)]
    pub estimated_cost_micro_usd: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Normalized repository event emitted by `RepoEventWatcher` (or future inbound
/// webhooks) to wake the primary steward Bot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RepoStewardEvent {
    IssueOpened {
        repo: ForgeRepoRef,
        number: u64,
        author: String,
        title: String,
        #[serde(default)]
        labels: Vec<String>,
        html_url: String,
    },
    IssueCommented {
        repo: ForgeRepoRef,
        number: u64,
        comment_id: String,
        author: String,
        body: String,
        html_url: String,
    },
    IssueLabeled {
        repo: ForgeRepoRef,
        number: u64,
        label: String,
        actor: String,
        html_url: String,
    },
    PrOpenedOrReady {
        repo: ForgeRepoRef,
        number: u64,
        head_sha: String,
        author: String,
        title: String,
        is_fork: bool,
        html_url: String,
    },
    PrSynchronized {
        repo: ForgeRepoRef,
        number: u64,
        old_sha: Option<String>,
        new_sha: String,
        html_url: String,
    },
    PrReviewCommented {
        repo: ForgeRepoRef,
        number: u64,
        thread_id: String,
        author: String,
        body: String,
        html_url: String,
    },
    PrMergeConflictDetected {
        repo: ForgeRepoRef,
        number: u64,
        head_sha: String,
        html_url: String,
    },
    CiRunFailed {
        repo: ForgeRepoRef,
        run_id: u64,
        workflow_name: String,
        branch: String,
        pr_number: Option<u64>,
        head_sha: String,
        html_url: String,
    },
    PrReadyToMerge {
        repo: ForgeRepoRef,
        number: u64,
        head_sha: String,
        html_url: String,
    },
    PrMerged {
        repo: ForgeRepoRef,
        number: u64,
        head_ref: String,
        html_url: String,
    },
}

/// Reaction emoji supported by GitHub / Forge reaction endpoints for progress
/// feedback (`eyes` -> `rocket` -> `thumbs_up` / `thumbs_down`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ForgeReactionEmoji {
    Eyes,
    Rocket,
    ThumbsUp,
    ThumbsDown,
    Confused,
}

impl ForgeReactionEmoji {
    pub const fn github_content(self) -> &'static str {
        match self {
            Self::Eyes => "eyes",
            Self::Rocket => "rocket",
            Self::ThumbsUp => "+1",
            Self::ThumbsDown => "-1",
            Self::Confused => "confused",
        }
    }

    pub fn parse_flexible(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "eyes" | "👀" => Some(Self::Eyes),
            "rocket" | "🚀" => Some(Self::Rocket),
            "thumbs_up" | "+1" | "thumbsup" | "👍" => Some(Self::ThumbsUp),
            "thumbs_down" | "-1" | "thumbsdown" | "👎" => Some(Self::ThumbsDown),
            "confused" | "😕" => Some(Self::Confused),
            _ => None,
        }
    }
}

/// Entity type receiving a Forge reaction.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ForgeReactionTargetKind {
    Issue,
    IssueComment,
    PullRequestReviewComment,
}

/// Input to add a progress reaction emoji on an issue or comment.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AddForgeReactionInput {
    pub repo: ForgeRepoRef,
    pub target_kind: ForgeReactionTargetKind,
    /// Issue/PR number for `Issue`, or numeric comment ID for comments.
    pub target_id: u64,
    pub emoji: ForgeReactionEmoji,
}

/// Repository label definition returned by `list_repo_labels`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeRepoLabel {
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// Input to bind (or transfer) a repository's unique L3 primary steward Bot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BindRepoStewardInput {
    pub repo: ForgeRepoRef,
    pub bot_id: BotId,
    #[serde(default)]
    pub primary_project_id: Option<ProjectId>,
    #[serde(default)]
    pub primary_workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub account_login: Option<String>,
    #[serde(default)]
    pub auth_identity: Option<StewardAuthIdentity>,
    #[serde(default = "default_true")]
    pub also_grant_project: bool,
    #[serde(default)]
    pub policy: Option<RepoAutomationPolicy>,
    #[serde(default)]
    pub poll_interval_secs: Option<u32>,
    #[serde(default)]
    pub daily_budget_micro_usd: Option<u64>,
    #[serde(default)]
    pub max_concurrent_workers: Option<u32>,
}

/// Result of binding a repository steward, including any linked L1/L2 sync.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BindRepoStewardOutcome {
    pub binding: RepoStewardBinding,
    #[serde(default)]
    pub previous_steward_bot_id: Option<BotId>,
    pub granted_local_project: bool,
    pub remote_only_mode: bool,
}

/// Input to set an explicit L2 repository access grant for a Bot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SetBotRepoGrantInput {
    pub bot_id: BotId,
    pub repo_key: String,
    pub access_level: ForgeRepoAccessLevel,
}

/// Behavior when revoking L1 local project access from a Bot that is currently
/// acting as L3 steward for a repository bound to that project.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StewardRevokeAction {
    /// Pause the steward binding so no local or remote automation runs.
    #[default]
    PauseSteward,
    /// Keep remote-only triage/review active while detaching local project
    /// coding rules.
    KeepRemoteOnly,
    /// Fully remove the steward binding.
    UnbindSteward,
}

// ---------------------------------------------------------------------------
// M4: Human vs Bot Review Comment Classification, Deep AI PR Review,
//     & AI PR Description Drafting + Change Readiness
// ---------------------------------------------------------------------------

/// Classification of the author of a PR or Issue comment for policy routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewCommentAuthorKind {
    /// Repository owner or bound Vibex account login.
    Owner,
    /// Explicitly allowlisted trusted collaborator.
    Collaborator,
    /// Recognized automated PR review bot (e.g. coderabbitai[bot], chatgpt-codex-connector[bot]).
    KnownReviewBot,
    /// Other GitHub App / `[bot]` account not in the trusted review bot list.
    GenericBot,
    /// Unrecognized external human contributor.
    ExternalHuman,
}

impl ReviewCommentAuthorKind {
    pub const fn is_bot(self) -> bool {
        matches!(self, Self::KnownReviewBot | Self::GenericBot)
    }

    pub const fn is_trusted_for_auto_fix(self) -> bool {
        matches!(
            self,
            Self::Owner | Self::Collaborator | Self::KnownReviewBot
        )
    }
}

/// Returns `true` when `login` matches a well-known automated PR review bot
/// (either the built-in default catalog or a custom policy allowlist).
pub fn is_known_review_bot_login(login: &str, extra_trusted_bots: &[String]) -> bool {
    let trimmed = login.trim();
    if trimmed.is_empty() {
        return false;
    }
    extra_trusted_bots
        .iter()
        .any(|b| b.trim().eq_ignore_ascii_case(trimmed))
        || default_trusted_review_bot_logins()
            .iter()
            .any(|b| b.eq_ignore_ascii_case(trimmed))
}

/// Returns `true` when `login` follows GitHub's `[bot]` app account convention.
pub fn is_generic_bot_login(login: &str) -> bool {
    let lower = login.trim().to_ascii_lowercase();
    lower.ends_with("[bot]") || lower.ends_with("-bot")
}

/// Classifies a PR/Issue comment author into Owner, Collaborator, KnownReviewBot,
/// GenericBot, or ExternalHuman.
pub fn classify_review_comment_author(
    author_login: &str,
    repo_owner: Option<&str>,
    bound_account_login: Option<&str>,
    trusted_collaborators: &[String],
    trusted_bots: &[String],
) -> ReviewCommentAuthorKind {
    let trimmed = author_login.trim();
    if trimmed.is_empty() {
        return ReviewCommentAuthorKind::ExternalHuman;
    }
    if repo_owner.is_some_and(|o| !o.trim().is_empty() && o.trim().eq_ignore_ascii_case(trimmed))
        || bound_account_login
            .is_some_and(|a| !a.trim().is_empty() && a.trim().eq_ignore_ascii_case(trimmed))
    {
        return ReviewCommentAuthorKind::Owner;
    }
    if trusted_collaborators
        .iter()
        .any(|c| c.trim().eq_ignore_ascii_case(trimmed))
    {
        return ReviewCommentAuthorKind::Collaborator;
    }
    if is_known_review_bot_login(trimmed, trusted_bots) {
        return ReviewCommentAuthorKind::KnownReviewBot;
    }
    if is_generic_bot_login(trimmed) {
        return ReviewCommentAuthorKind::GenericBot;
    }
    ReviewCommentAuthorKind::ExternalHuman
}

/// Severity level assigned to an AI PR review finding.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AiReviewSeverity {
    Low,
    #[default]
    Medium,
    High,
    Critical,
}

impl AiReviewSeverity {
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Critical => "CRITICAL",
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
        }
    }
}

/// One structured, line-anchored finding produced by the read-only AI PR reviewer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiPrReviewFinding {
    pub file_path: String,
    #[serde(default)]
    pub line_number: Option<u32>,
    #[serde(default)]
    pub side: Option<String>,
    #[serde(default)]
    pub severity: AiReviewSeverity,
    #[serde(default)]
    pub category: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub suggestion: Option<String>,
    #[serde(default)]
    pub expert_focus: Option<String>,
}

/// Request to run a read-only AI code review on a Pull Request (Standard or
/// DeepMultiExpert mode).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunAiPrReviewInput {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub repo: Option<ForgeRepoRef>,
    pub pr_number: u64,
    #[serde(default)]
    pub strictness: Option<ReviewStrictness>,
    /// Bypass `head_sha` cache and draft PR skip (used for explicit user clicks).
    #[serde(default)]
    pub force_re_review: bool,
    /// Override output routing (`Off` = inspect only, `DraftOrAsk` = local drafts,
    /// `Auto` = post `COMMENT` review). Falls back to steward policy or `DraftOrAsk`.
    #[serde(default)]
    pub publish_mode: Option<AutomationRuleMode>,
    /// Optional subset of changed file paths (for incremental `PrSynchronized` review).
    #[serde(default)]
    pub changed_files_filter: Vec<String>,
}

/// Structured outcome returned by [`RunAiPrReviewInput`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiPrReviewOutcome {
    pub repo_key: String,
    pub pr_number: u64,
    pub head_sha: String,
    pub strictness: ReviewStrictness,
    #[serde(default)]
    pub skipped_reason: Option<String>,
    pub summary: String,
    pub verdict: String,
    #[serde(default)]
    pub findings: Vec<AiPrReviewFinding>,
    #[serde(default)]
    pub staged_draft_ids: Vec<String>,
    #[serde(default)]
    pub published_review_url: Option<String>,
    pub judge_invoked: bool,
    #[serde(default)]
    pub used_ai_model: Option<String>,
    pub tokens_used: u64,
}

/// Durable `head_sha` cache entry preventing redundant AI reviews of the same commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgePrReviewCacheEntry {
    pub repo_key: String,
    pub pr_number: u64,
    pub head_sha: String,
    pub strictness: ReviewStrictness,
    pub summary: String,
    pub findings_count: u32,
    #[serde(default)]
    pub used_model: Option<String>,
    pub publish_mode: AutomationRuleMode,
    #[serde(default)]
    pub changed_files: Vec<String>,
    pub reviewed_at_ms: i64,
}

/// Request to draft a PR title, structured body, and Change Readiness summary
/// from local commits & diffstat relative to the base branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftChangeRequestInput {
    pub workspace_id: WorkspaceId,
    #[serde(default)]
    pub base_ref: Option<String>,
    #[serde(default)]
    pub head_ref: Option<String>,
    #[serde(default)]
    pub linked_issue_number: Option<u64>,
    #[serde(default)]
    pub verified_tests: Vec<String>,
    #[serde(default)]
    pub skipped_checks: Vec<String>,
}

/// Honest Change Readiness breakdown included in drafted PR descriptions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeReadinessSummary {
    #[serde(default)]
    pub verified_tests: Vec<String>,
    #[serde(default)]
    pub skipped_or_degraded: Vec<String>,
    #[serde(default)]
    pub potential_risks: Vec<String>,
}

/// Output of AI / structural PR title & description drafting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftChangeRequestOutcome {
    pub title: String,
    pub body: String,
    pub base_ref: String,
    pub head_ref: String,
    pub commits_analyzed: usize,
    pub files_changed: usize,
    pub readiness: ChangeReadinessSummary,
    #[serde(default)]
    pub used_ai_model: Option<String>,
}

// ---------------------------------------------------------------------------
// M5: Issue -> Worker -> PR -> Review -> CI -> Merge End-to-End State Machine
// ---------------------------------------------------------------------------

/// Lifecycle stage for an end-to-end Repo Steward workflow (`M5`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StewardWorkflowStage {
    #[default]
    NewIssue,
    Triage,
    WaitingInfo,
    Planned,
    Implementing,
    PrOpen,
    CiTriage,
    ConflictFix,
    ReviewFix,
    ReadyToMerge,
    Merged,
    Done,
    Escalated,
}

impl StewardWorkflowStage {
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Done)
    }

    pub const fn is_active_coding(self) -> bool {
        matches!(
            self,
            Self::Implementing | Self::CiTriage | Self::ConflictFix | Self::ReviewFix
        )
    }
}

/// Persisted state machine record tying together Issue, Worker session,
/// isolated worktree, PR, `head_sha` merge lock, and bounded retry counters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeStewardWorkflow {
    pub id: String,
    pub repo_key: String,
    pub bot_id: BotId,
    #[serde(default)]
    pub issue_number: Option<u64>,
    #[serde(default)]
    pub pr_number: Option<u64>,
    #[serde(default)]
    pub branch_name: Option<String>,
    #[serde(default)]
    pub head_sha: Option<String>,
    #[serde(default)]
    pub worker_session_id: Option<VibexSessionId>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub bot_item_id: Option<BotItemId>,
    pub stage: StewardWorkflowStage,
    pub ci_retry_count: u32,
    pub review_retry_count: u32,
    pub conflict_retry_count: u32,
    #[serde(default)]
    pub last_feedback_digest: Option<String>,
    #[serde(default)]
    pub approval_offer_id: Option<String>,
    #[serde(default)]
    pub last_summary: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

// ---------------------------------------------------------------------------
// M6: GitHub Actions Flake Triage, Workflow Ops, Release Drafts, & Default-Branch Patrol
// ---------------------------------------------------------------------------

/// Definition of a CI workflow (e.g. a GitHub Actions `.github/workflows/*.yml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeWorkflowDefinition {
    pub repo: ForgeRepoRef,
    pub id: u64,
    pub name: String,
    pub path: String,
    pub state: String,
    #[serde(default)]
    pub html_url: String,
}

/// Request to trigger a manual workflow run (`workflow_dispatch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchWorkflowInput {
    pub repo: ForgeRepoRef,
    /// Workflow file name (e.g. `ci.yml`), path, or numeric workflow ID string.
    pub workflow_id: String,
    /// Branch or tag ref on which to dispatch the workflow.
    pub git_ref: String,
    #[serde(default)]
    pub inputs: BTreeMap<String, String>,
    /// True when triggered directly by a human operator (Desktop UI / approved offer).
    #[serde(default)]
    pub human_confirmed: bool,
}

/// Request to cancel an in-progress or queued CI workflow run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelCiRunInput {
    pub repo: ForgeRepoRef,
    pub run_id: u64,
}

/// Structured check-run annotation extracted from GitHub Actions / Checks API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeCheckAnnotation {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub annotation_level: String,
    #[serde(default)]
    pub title: Option<String>,
    pub message: String,
    #[serde(default)]
    pub job_name: Option<String>,
}

/// Request to create a release draft (automated calls always enforce `draft = true`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateReleaseDraftInput {
    pub repo: ForgeRepoRef,
    pub tag_name: String,
    #[serde(default)]
    pub target_commitish: Option<String>,
    pub title: String,
    pub notes: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default = "default_true")]
    pub draft: bool,
}

/// Stage-2 classification of a failed CI workflow run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiFailureClassification {
    /// Transient infrastructure / runner / registry / network flake.
    TransientFlake,
    /// Deterministic code, compiler, lint, or test regression.
    CodeRegression,
    /// Permission, secret, integration token, or runner quota/billing error.
    PermissionOrConfig,
    /// Insufficient evidence to classify cleanly.
    #[default]
    Unknown,
}

/// Action taken (or recommended) by the two-stage CI flake triage engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiTriageAction {
    /// Flake detected under `Auto` policy and within retry budget: re-ran failed jobs.
    AutoReranFlake,
    /// Flake detected under `DraftOrAsk` policy: offer card staged for owner confirmation.
    OfferedFlakeRerun,
    /// PR branch regression routed into PR worker fix loop.
    DispatchedPrFix,
    /// Default/release branch regression dispatched to Steward Bug Detective.
    DispatchedDefaultBranchFix,
    /// Default/release branch regression staged as an owner offer card.
    OfferedDefaultBranchFix,
    /// Permission/config error or retry budget exhausted: escalated to owner.
    EscalatedToOwner,
    /// Inspect-only triage or policy disabled.
    #[default]
    NoAction,
}

/// Request to run two-stage CI failure triage on a workflow run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriageCiRunInput {
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub repo: Option<ForgeRepoRef>,
    pub run_id: u64,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub head_sha: Option<String>,
    #[serde(default)]
    pub workflow_name: Option<String>,
    #[serde(default)]
    pub pr_number: Option<u64>,
    #[serde(default)]
    pub event_name: Option<String>,
    /// When `true`, executes policy-authorized actions (auto-rerun flake, PR fix routing).
    #[serde(default)]
    pub auto_execute: bool,
}

/// Structured result of two-stage CI flake & failure triage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiTriageOutcome {
    pub repo_key: String,
    pub run_id: u64,
    pub workflow_name: String,
    pub branch: String,
    pub head_sha: String,
    pub is_default_branch: bool,
    pub classification: CiFailureClassification,
    #[serde(default)]
    pub failure_categories: Vec<String>,
    pub confidence_reason: String,
    #[serde(default)]
    pub annotations: Vec<ForgeCheckAnnotation>,
    #[serde(default)]
    pub log_excerpt: String,
    pub flake_rerun_count: u32,
    pub action_taken: CiTriageAction,
    #[serde(default)]
    pub rerun_url: Option<String>,
    pub summary: String,
}

/// Returns `true` if `branch` names a default, release, or hotfix branch
/// subject to default-branch CI patrol.
pub fn is_default_or_release_branch(branch: &str) -> bool {
    let b = branch.trim().trim_start_matches("refs/heads/");
    if b.is_empty() {
        return false;
    }
    let lower = b.to_ascii_lowercase();
    matches!(lower.as_str(), "main" | "master" | "trunk" | "develop")
        || lower.starts_with("release/")
        || lower.starts_with("releases/")
        || lower.starts_with("hotfix/")
}

/// Authoritative RPC action routed over LAN/Relay E2EE transport to `RemoteForgeService`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum RemoteForgeAction {
    ProbeReadiness {
        workspace_id: WorkspaceId,
    },
    BindWorkspaceAccount {
        workspace_id: WorkspaceId,
        account_login: Option<String>,
    },
    DiscoverConventions {
        workspace_id: WorkspaceId,
        changed_paths: Vec<String>,
    },
    GetBranchStatus {
        workspace_id: WorkspaceId,
        branch_override: Option<String>,
    },
    ListChangeRequests {
        query: ChangeRequestListQuery,
    },
    GetChangeRequestDetail {
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        number: u64,
    },
    GetChangeRequestDiff {
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        number: u64,
        head_sha: Option<String>,
    },
    ListIssues {
        query: IssueListQuery,
    },
    GetIssueDetail {
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        number: u64,
    },
    ListCiRuns {
        query: CiRunListQuery,
    },
    ListCiRunJobs {
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        run_id: u64,
    },
    GetFailedLogTail {
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        run_id: u64,
        max_bytes: usize,
    },
    ListWorkflows {
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
    },
    ListCheckAnnotations {
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        run_id: u64,
    },
    ListReleases {
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        limit: u32,
    },
    GetRelease {
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        tag_name: String,
    },
    ListProjectBoards {
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        limit: u32,
    },
    ListRepoLabels {
        workspace_id: Option<WorkspaceId>,
        repo: Option<ForgeRepoRef>,
    },
    CreateChangeRequest {
        idempotency_key: String,
        input: CreateChangeRequestInput,
    },
    SubmitReview {
        idempotency_key: String,
        input: SubmitReviewInput,
    },
    ReplyReviewThread {
        idempotency_key: String,
        input: ReplyReviewThreadInput,
    },
    SetReviewThreadResolved {
        idempotency_key: String,
        input: SetReviewThreadResolvedInput,
    },
    MergeChangeRequest {
        idempotency_key: String,
        input: MergeChangeRequestInput,
    },
    CloseChangeRequest {
        idempotency_key: String,
        input: CloseChangeRequestInput,
    },
    PostComment {
        idempotency_key: String,
        input: PostCommentInput,
    },
    AddReaction {
        idempotency_key: String,
        input: AddForgeReactionInput,
    },
    CreateIssue {
        idempotency_key: String,
        input: CreateIssueInput,
    },
    UpdateForgeEntity {
        idempotency_key: String,
        input: UpdateForgeEntityInput,
    },
    SetIssueState {
        idempotency_key: String,
        input: SetIssueStateInput,
    },
    UpdateProjectItemStatus {
        idempotency_key: String,
        input: UpdateProjectItemStatusInput,
    },
    AddProjectDraftIssue {
        idempotency_key: String,
        input: AddProjectDraftIssueInput,
    },
    RerunCi {
        idempotency_key: String,
        input: RerunCiInput,
    },
    DispatchWorkflow {
        idempotency_key: String,
        input: DispatchWorkflowInput,
    },
    CancelCiRun {
        idempotency_key: String,
        input: CancelCiRunInput,
    },
    TriageCiRun {
        input: TriageCiRunInput,
    },
    CreateReleaseDraft {
        idempotency_key: String,
        input: CreateReleaseDraftInput,
    },
    AddReviewDraft {
        repo_key: String,
        pr_number: u64,
        head_sha: String,
        file_path: String,
        line_number: Option<u32>,
        side: Option<String>,
        body: String,
    },
    ListReviewDrafts {
        repo_key: String,
        pr_number: u64,
    },
    DeleteReviewDraft {
        draft_id: String,
    },
    SetFileViewed {
        repo_key: String,
        pr_number: u64,
        head_sha: String,
        file_path: String,
        viewed: bool,
    },
    LinkSession {
        input: LinkSessionForgeInput,
    },
    ListSessionLinks {
        session_id: VibexSessionId,
    },
    DismissSessionLink {
        link_id: String,
    },
    ListPendingCleanupOffers,
    DecideCleanupOffer {
        input: MergeCleanupDecisionInput,
    },
    DispatchIssueToBot {
        input: DispatchIssueToBotInput,
    },
    PreviewPr {
        input: PreviewPrInput,
    },
    TeardownPrPreview {
        input: TeardownPrPreviewInput,
    },
    ReconcileUnknownLedger,
    ListRepoStewards,
    BindRepoSteward {
        input: BindRepoStewardInput,
    },
    UnbindRepoSteward {
        repo_key: String,
    },
    SetRepoStewardEnabled {
        repo_key: String,
        enabled: bool,
    },
    SetBotRepoGrant {
        input: SetBotRepoGrantInput,
    },
    ListBotRepoGrants {
        bot_id: Option<BotId>,
    },
    ListAutomationRuns {
        repo_key: Option<String>,
        limit: u32,
    },
    RunAiPrReview {
        input: RunAiPrReviewInput,
    },
    DraftChangeRequestDescription {
        input: DraftChangeRequestInput,
    },
    ListStewardWorkflows {
        repo_key: Option<String>,
        active_only: bool,
        limit: u32,
    },
    ListGitHubAppProfiles,
    SaveGitHubAppProfile {
        input: SaveForgeGitHubAppProfileInput,
    },
    DeleteGitHubAppProfile {
        profile_id: String,
    },
    ResolveGitHubAppInstallation {
        profile_id: String,
        repo: ForgeRepoRef,
    },
}

impl RemoteForgeAction {
    pub const fn is_mutation(&self) -> bool {
        !matches!(
            self,
            Self::ProbeReadiness { .. }
                | Self::DiscoverConventions { .. }
                | Self::GetBranchStatus { .. }
                | Self::ListChangeRequests { .. }
                | Self::GetChangeRequestDetail { .. }
                | Self::GetChangeRequestDiff { .. }
                | Self::ListIssues { .. }
                | Self::GetIssueDetail { .. }
                | Self::ListCiRuns { .. }
                | Self::ListCiRunJobs { .. }
                | Self::GetFailedLogTail { .. }
                | Self::ListWorkflows { .. }
                | Self::ListCheckAnnotations { .. }
                | Self::ListReleases { .. }
                | Self::GetRelease { .. }
                | Self::ListProjectBoards { .. }
                | Self::ListRepoLabels { .. }
                | Self::ListReviewDrafts { .. }
                | Self::ListSessionLinks { .. }
                | Self::ListPendingCleanupOffers
                | Self::ListRepoStewards
                | Self::ListBotRepoGrants { .. }
                | Self::ListAutomationRuns { .. }
                | Self::DraftChangeRequestDescription { .. }
                | Self::ListStewardWorkflows { .. }
                | Self::ListGitHubAppProfiles
                | Self::ResolveGitHubAppInstallation { .. }
        )
    }

    /// Whether this Forge action is a pure, non-secret read query that may be
    /// safely cancelled on timeout/disconnect, aggregated in read audit logs,
    /// and compressed on the Remote v2 wire (`frame_deflate_v1`).
    pub const fn is_read_only(&self) -> bool {
        !self.is_mutation() && !matches!(self, Self::DraftChangeRequestDescription { .. })
    }
}

/// Authenticated remote RPC envelope for Forge & Repository Hub operations.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteForgeRpcRequest {
    pub auth: crate::RemoteAuthProof,
    pub request: RemoteForgeAction,
}

const fn default_page_limit() -> u32 {
    20
}

const fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_ref_keys_are_canonical() {
        let repo = ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        };
        assert_eq!(repo.repo_key(), "github.com/vibex-ai/vibex");
        assert_eq!(repo.full_name(), "vibex-ai/vibex");
        assert_eq!(
            repo.external_ref_key(ForgeEntityKind::Issue, 399),
            "forge:issue:github.com/vibex-ai/vibex#399"
        );
        assert_eq!(
            repo.external_ref_key(ForgeEntityKind::Pr, 418),
            "forge:pr:github.com/vibex-ai/vibex#418"
        );
    }

    #[test]
    fn readiness_requires_all_dimensions() {
        let mut r = ForgeReadiness {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            binary_present: true,
            cli_version: Some("2.65.0".to_string()),
            version_supported: true,
            authenticated: true,
            active_login: Some("octocat".to_string()),
            missing_scopes: Vec::new(),
            rate_limit_reset_at_ms: None,
            diagnostic: None,
        };
        assert!(r.is_ready());
        r.missing_scopes.push("workflow".to_string());
        assert!(!r.is_ready());
    }

    #[test]
    fn capabilities_provide_platform_nouns() {
        let gh = ForgeCapabilities::github();
        assert_eq!(gh.change_request_plural, "Pull Requests");
        assert_eq!(gh.ci_label, "Actions");

        let gl = ForgeCapabilities::gitlab();
        assert_eq!(gl.change_request_plural, "Merge Requests");
        assert_eq!(gl.ci_label, "Pipelines");
    }

    #[test]
    fn review_comment_author_classification_separates_humans_and_known_bots() {
        let collab = vec!["alice-dev".to_string()];
        let bots = default_trusted_review_bot_logins();

        assert_eq!(
            classify_review_comment_author("PeatBoy", Some("peatboy"), None, &collab, &bots),
            ReviewCommentAuthorKind::Owner
        );
        assert_eq!(
            classify_review_comment_author("alice-dev", Some("peatboy"), None, &collab, &bots),
            ReviewCommentAuthorKind::Collaborator
        );
        assert_eq!(
            classify_review_comment_author(
                "coderabbitai[bot]",
                Some("peatboy"),
                None,
                &collab,
                &bots
            ),
            ReviewCommentAuthorKind::KnownReviewBot
        );
        assert_eq!(
            classify_review_comment_author(
                "chatgpt-codex-connector[bot]",
                Some("peatboy"),
                None,
                &collab,
                &bots
            ),
            ReviewCommentAuthorKind::KnownReviewBot
        );
        assert_eq!(
            classify_review_comment_author(
                "qodo-merge-pro[bot]",
                Some("peatboy"),
                None,
                &collab,
                &bots
            ),
            ReviewCommentAuthorKind::KnownReviewBot
        );
        assert_eq!(
            classify_review_comment_author(
                "greptile-apps[bot]",
                Some("peatboy"),
                None,
                &collab,
                &bots
            ),
            ReviewCommentAuthorKind::KnownReviewBot
        );
        assert_eq!(
            classify_review_comment_author(
                "sourcery-ai[bot]",
                Some("peatboy"),
                None,
                &collab,
                &bots
            ),
            ReviewCommentAuthorKind::KnownReviewBot
        );
        assert_eq!(
            classify_review_comment_author(
                "some-random-app[bot]",
                Some("peatboy"),
                None,
                &collab,
                &bots
            ),
            ReviewCommentAuthorKind::GenericBot
        );
        assert_eq!(
            classify_review_comment_author(
                "external-contributor",
                Some("peatboy"),
                None,
                &collab,
                &bots
            ),
            ReviewCommentAuthorKind::ExternalHuman
        );
    }

    #[test]
    fn detects_default_and_release_branches() {
        assert!(is_default_or_release_branch("main"));
        assert!(is_default_or_release_branch("refs/heads/main"));
        assert!(is_default_or_release_branch("master"));
        assert!(is_default_or_release_branch("release/0.1.19"));
        assert!(is_default_or_release_branch("hotfix/ci-fix"));
        assert!(!is_default_or_release_branch("feat/m6-flake-triage"));
        assert!(!is_default_or_release_branch("bot/issue-42"));
        assert!(!is_default_or_release_branch(""));
    }
}
