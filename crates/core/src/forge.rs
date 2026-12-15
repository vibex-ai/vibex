//! Shared Forge & Repository Hub domain contracts.
//!
//! Neutral across Git hosting platforms (`ForgeKind`), with GitHub (`gh` CLI)
//! as the initial provider and `ForgeCapabilities` driving platform-specific
//! UI terminology (`Pull Requests` vs `Merge Requests`, `Actions` vs `Pipelines`).

use serde::{Deserialize, Serialize};

use crate::{BotItemId, BotItemStatus, VibexSessionId, WorkspaceId};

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
                | Self::ListReleases { .. }
                | Self::GetRelease { .. }
                | Self::ListProjectBoards { .. }
                | Self::ListReviewDrafts { .. }
                | Self::ListSessionLinks { .. }
                | Self::ListPendingCleanupOffers
        )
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
}
