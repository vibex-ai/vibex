# Forge & Repository Hub Engineering Specification

- **Status**: Proposal / Engineering Contract (ready for phased implementation)
- **Authority**: `DesktopRuntime` (`crates/desktop-runtime`) via `crates/forge` and `crates/vibex-backend`
- **Related specs**:
  - [Architecture Baseline](../../architecture/baseline.md)
  - [Worktree Coordinator](worktree-coordinator.md)
  - [Local Workbench Services](local-workbench-services.md)
  - [Database](database.md)
  - [Agent Usage Statistics](agent-usage-statistics.md)
  - [Embedded Browser](embedded-browser.md)
  - [Remote Domain APIs](remote-domain-apis.md)
  - [SSH Remote Runtime](ssh-remote-runtime.md)
  - [Workspace, Editor & Git](../surfaces/workspace-editor-git.md)
  - [Desktop Components](../surfaces/desktop-components.md)
  - [Mobile Native](../surfaces/mobile-native.md)
  - [UI Architecture Boundary](../../architecture/ui-boundary.md)

---

## 1. Scope, Authority & Ownership Invariants

The Forge subsystem brings remote Git hosting workflows (Pull Requests / Merge Requests, Issues, CI Checks & Workflow Runs, Releases, and future Project Boards / Stacked PRs) directly into Vibex without duplicating credentials or turning thin clients into direct API callers.

### 1.1 Sole Authority & Client Boundaries

1. **`DesktopRuntime` is the sole owner of Forge state and execution.**
   - Every Forge read, cache refresh, write mutation, PR-watch evaluation, and cleanup decision executes inside `ForgeService` owned by `DesktopRuntime` (hosted by `apps/desktop` or headless `apps/server`).
   - Desktop (`apps/desktop`) and native mobile (`apps/mobile`) consume typed projections through `ForgeBackend` (`crates/vibex-backend`) and Remote Domain RPCs (`crates/remote`). Clients never spawn `gh` or call forge APIs directly.
   - Terminal UI (`apps/tui`) is intentionally out of scope for Forge surfaces.
   - The relay server (`apps/relay-server`) remains zero-knowledge encrypted transport only.
2. **Zero credential persistence inside Vibex.**
   - The GitHub adapter executes the host's installed `gh` CLI and reuses the host's existing `gh auth login` session (including SSH/WSL remote hosts running headless `vibex-server`).
   - Vibex never persists raw OAuth tokens or Personal Access Tokens in SQLite or config files.
   - Optional per-project account switching stores only a non-secret account handle / host selector (for example `{ host, login }`) and resolves credentials on demand via `gh auth token --hostname <host> --user <login>`, injecting `GH_TOKEN` / `GH_HOST` exclusively into the spawned child process environment with redacted diagnostics.
3. **Backend mutual exclusion over UI guards.**
   - Disabled buttons and optimistic UI pending states are presentation hints only.
   - Every Forge mutation (create PR, submit review, post comment, merge PR, rerun workflow, dismiss cleanup offer) MUST be claimed atomically in SQLite via an idempotency key in `forge_action_ledger` before invoking the external CLI.
4. **Conservative capability and version policies.**
   - Detecting a remote URL or `gh` binary on `PATH` does not imply readiness. Readiness is decomposed into explicit probe dimensions: `binary_present`, `version_supported`, `authenticated`, `required_scopes_present`, and `repo_accessible`.
   - Supported features and platform-native terminology are declared via `ForgeCapabilities` rather than guessed from hostname strings in UI layers.
5. **Bounded serialized payloads on business RPCs.**
   - List and summary endpoints return compact header records with explicit `limit` and cursor pagination (`next_cursor`). Diff hunks, review threads, and failed CI log tails are fetched lazily on selection with strict byte and line caps so mobile/remote frames remain bounded.

---

## 2. Terminology, Naming & Localization Contract

Code identifiers and user-facing labels follow an intentional split so internal architecture stays forge-agnostic while user copy stays natural and familiar.

| Layer | Identifier / Label | Rule |
| --- | --- | --- |
| Workspace crate | `crates/forge` | Neutral domain name covering GitHub first, extensible to GitLab, Forgejo, Gitea, Gitee, Bitbucket |
| Shared DTO module | `crates/core/src/forge.rs` | Canonical DTOs (`ForgeKind`, `ForgeCapabilities`, `ForgeRepoRef`, `ChangeRequest`, `ForgeIssue`, etc.) |
| Backend trait | `ForgeBackend` (`crates/vibex-backend/src/forge.rs`) | Local and Remote RPC abstraction matching `GitBackend` |
| Runtime service | `ForgeService` (`crates/desktop-runtime`) | Owns caches, `CliRunner`, ledger, polling/watch loop, and Bot hooks |
| UI navigation entry (`en`) | **Repo Hub** | Desktop left-sidebar top entry; Mobile left-page header circular icon button opening in center page |
| UI navigation entry (`zh-CN` / `zh-TW`) | **仓库中心** / **倉庫中心** | Never translate "Forge" literally as "熔炉" |
| Dynamic entity nouns | `capabilities.change_request_plural` (`"Pull Requests"` / `"Merge Requests"`), `capabilities.ci_label` (`"Actions"` / `"Pipelines"`) | UI tabs and headings bind to `ForgeCapabilities` instead of hardcoding GitHub-only strings |
| Copy rule (Vibex GPUI Kit override) | No trailing ellipsis (`…` or `...`) | Every button, menu item, and dropdown label omits trailing ellipsis (e.g., `"Create PR"`, `"Fix CI with Agent"`, `"Merge PR"`) |

---

## 3. Crate Architecture, Shared DTOs & Trait Signatures

### 3.1 Dependency Direction

```text
crates/core (src/forge.rs)
  ├── crates/forge (CliRunner, ForgeProvider traits, github::GhForgeProvider)
  ├── crates/db (forge_* tables & repositories)
  ├── crates/vibex-backend (ForgeBackend trait & MutationRequest wrappers)
  ├── crates/desktop-runtime (ForgeService: cache, ledger, session links, bot bridge)
  ├── crates/bot (watch_pr, items Close Guard, offers, today integration)
  ├── crates/operator (read-first / approval-gated MCP forge tools)
  └── crates/vibex-ui (default-features = false shared view projections)
        ├── apps/desktop (Repo Hub view + Right Git Rail compact PR/CI card)
        └── apps/mobile (crates/vibex-mobile-ui: center-page Repo Hub, Changes PR/CI card, Bot offers)
```

### 3.2 Canonical DTOs (`crates/core/src/forge.rs`)

All structs derive `Debug, Clone, Serialize, Deserialize, PartialEq, Eq` and use camelCase wire encoding consistent with `crates/core`.

```rust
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
    /// UI-facing nouns driven by the active forge adapter.
    pub change_request_singular: String, // e.g. "Pull Request" / "Merge Request"
    pub change_request_plural: String,   // e.g. "Pull Requests" / "Merge Requests"
    pub change_request_short: String,    // e.g. "PR" / "MR"
    pub ci_label: String,                // e.g. "Actions" / "Pipelines"
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub struct ForgeRepoRef {
    pub kind: ForgeKind,
    pub host: String,          // normalized lowercase host, e.g. "github.com" or GHES host
    pub owner: String,         // org / user / group path
    pub name: String,          // repository name
    pub remote_name: String,   // local git remote name, e.g. "origin" or "upstream"
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReadiness {
    pub kind: ForgeKind,
    pub host: String,
    pub binary_present: bool,
    pub cli_version: Option<String>,
    pub version_supported: bool,
    pub authenticated: bool,
    pub active_login: Option<String>,
    pub missing_scopes: Vec<String>,
    pub rate_limit_reset_at_ms: Option<i64>,
    pub diagnostic: Option<String>,
}
```

#### Change Requests, Reviews, Issues, CI, Releases

```rust
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChangeRequestState {
    Draft,
    Open,
    Merged,
    Closed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckRollupState {
    None,
    Pending,
    Passing,
    Failing,
    Cancelled,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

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
    pub review_decision: Option<String>,
    pub check_rollup: CheckRollupState,
    pub mergeable: Option<String>,
    pub comment_count: u32,
    pub unresolved_thread_count: u32,
    pub additions: u32,
    pub deletions: u32,
    pub changed_files: u32,
    pub html_url: String,
    pub updated_at_ms: i64,
    pub linked_session_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestDetail {
    pub summary: ChangeRequestSummary,
    pub body: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub requested_reviewers: Vec<String>,
    pub commits_count: u32,
    pub checks: Vec<ForgeCheckRun>,
    pub timeline_comments: Vec<ForgeComment>,
    pub review_threads: Vec<ForgeReviewThread>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeCheckRun {
    pub id: String,
    pub name: String,
    pub workflow_name: Option<String>,
    pub run_id: Option<u64>,
    pub job_id: Option<u64>,
    pub status: CheckRollupState,
    pub conclusion: Option<String>,
    pub details_url: Option<String>,
    pub started_at_ms: Option<i64>,
    pub completed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeIssueSummary {
    pub repo: ForgeRepoRef,
    pub number: u64,
    pub title: String,
    pub state: String, // "open" | "closed"
    pub author_login: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub comment_count: u32,
    pub html_url: String,
    pub updated_at_ms: i64,
    pub linked_session_ids: Vec<String>,
    pub linked_bot_item_ids: Vec<String>,
    pub linked_pr_numbers: Vec<u64>,
}

/// External issue reference attached to a `BotItem` (`crates/core/src/bot.rs`),
/// symmetric to `BotPrRef`. Added with `#[serde(default)]` for backwards compatibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotIssueRef {
    pub repo: String,
    pub number: u64,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
}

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
    pub published_at_ms: Option<i64>,
}
```

### 3.3 Provider Sub-Traits (`crates/forge`)

Instead of one monolithic trait, `crates/forge` decomposes provider responsibilities so adapters only implement the modules their platform supports while `ForgeCapabilities` advertises them accurately:

```rust
#[async_trait]
pub trait ForgeProvider: Send + Sync {
    fn kind(&self) -> ForgeKind;
    fn capabilities(&self) -> ForgeCapabilities;
    async fn probe_readiness(
        &self,
        host: &str,
        account_override: Option<&ForgeAccountBinding>,
    ) -> Result<ForgeReadiness, ForgeError>;

    fn change_requests(&self) -> Option<&dyn ChangeRequestProvider> { None }
    fn issues(&self) -> Option<&dyn IssueProvider> { None }
    fn ci_runs(&self) -> Option<&dyn CiRunProvider> { None }
    fn releases(&self) -> Option<&dyn ReleaseProvider> { None }
}
```

Core sub-traits:
- `ChangeRequestProvider`: `list`, `get_detail`, `get_diff_files`, `get_for_branch`, `create`, `update_draft_state`, `add_comment`, `submit_review`, `reply_thread`, `resolve_thread`, `mark_file_viewed`, `merge` (requires `expected_head_sha`), `close`, `reopen`.
- `IssueProvider`: `list`, `get_detail`, `create`, `add_comment`, `update_state`, `update_labels_and_assignees`.
- `CiRunProvider`: `list_runs`, `get_run_jobs`, `get_failed_log_tail` (redacted & byte-capped), `rerun_failed_jobs`, `cancel_run`.
- `ReleaseProvider`: `list_releases`, `get_release`, `create_release`.

### 3.4 Backend Trait (`crates/vibex-backend/src/forge.rs`)

`ForgeBackend` mirrors `GitBackend` (`crates/vibex-backend/src/git.rs`) using `BackendBound`, `BackendFuture<'a, T>`, and `MutationRequest<T>` for idempotent write calls across both local `DesktopRuntime` and remote clients:

```rust
pub trait ForgeBackend: BackendBound {
    fn probe_readiness(&self, workspace_id: &str) -> BackendFuture<'_, ForgeReadiness>;
    fn resolve_workspace_repo(&self, workspace_id: &str) -> BackendFuture<'_, Option<ForgeRepoRef>>;
    fn get_branch_status(&self, workspace_id: &str, branch: &str) -> BackendFuture<'_, BranchForgeStatus>;

    fn list_change_requests(&self, query: ChangeRequestListQuery) -> BackendFuture<'_, ChangeRequestPage>;
    fn get_change_request(&self, repo: ForgeRepoRef, number: u64) -> BackendFuture<'_, ChangeRequestDetail>;
    fn create_change_request(&self, req: MutationRequest<CreateChangeRequestInput>) -> BackendFuture<'_, ChangeRequestSummary>;
    fn submit_review(&self, req: MutationRequest<SubmitReviewInput>) -> BackendFuture<'_, ForgeActionReceipt>;
    fn post_comment(&self, req: MutationRequest<PostCommentInput>) -> BackendFuture<'_, ForgeActionReceipt>;
    fn merge_change_request(&self, req: MutationRequest<MergeChangeRequestInput>) -> BackendFuture<'_, ForgeActionReceipt>;

    fn list_issues(&self, query: IssueListQuery) -> BackendFuture<'_, IssuePage>;
    fn get_issue(&self, repo: ForgeRepoRef, number: u64) -> BackendFuture<'_, ForgeIssueDetail>;
    fn create_issue(&self, req: MutationRequest<CreateIssueInput>) -> BackendFuture<'_, ForgeIssueSummary>;

    fn list_ci_runs(&self, query: CiRunListQuery) -> BackendFuture<'_, CiRunPage>;
    fn get_failed_ci_log(&self, repo: ForgeRepoRef, run_id: u64, max_bytes: usize) -> BackendFuture<'_, RedactedLogTail>;
    fn rerun_failed_ci(&self, req: MutationRequest<RerunCiInput>) -> BackendFuture<'_, ForgeActionReceipt>;

    fn list_releases(&self, repo: ForgeRepoRef, limit: u32) -> BackendFuture<'_, Vec<ForgeReleaseSummary>>;

    fn link_session_to_forge(&self, req: MutationRequest<LinkSessionForgeInput>) -> BackendFuture<'_, SessionForgeLink>;
    fn dispatch_issue_to_bot(&self, req: MutationRequest<DispatchIssueToBotInput>) -> BackendFuture<'_, BotItemSummary>;
    fn respond_merge_cleanup_offer(&self, req: MutationRequest<MergeCleanupDecisionInput>) -> BackendFuture<'_, MergeCleanupOffer>;
}
```

---

## 4. `CliRunner` Execution, Rate-Limit & GitHub (`gh`) Adapter Contract

### 4.1 `CliRunner` Abstraction (`crates/forge/src/cli_runner.rs`)

All CLI invocations go through a single injectable `CliRunner` trait so tests can exercise every error, retry, rate-limit, and parser path without spawning real processes or hitting the network.

1. **Process Hygiene (matching `crates/git`)**:
   - Spawn directly with argument arrays (`tokio::process::Command::new(bin).args(...)`) — never invoke a shell (`sh -c` / `cmd /c`).
   - Always pass non-interactive environment variables: `GH_PROMPT_DISABLED=1`, `NO_COLOR=1`, `CLICOLOR=0`, `GIT_TERMINAL_PROMPT=0`, `PAGER=cat`, `GH_PAGER=cat`.
   - On Windows, apply `CREATE_NO_WINDOW` (`creation_flags(0x0800_0000)`) identically to `crates/git/src/lib.rs` to prevent flashing console windows.
   - Enforce per-command hard timeout (default `20s` for reads, `45s` for writes/log fetches) and bounded stdout/stderr capture (`4 MiB` cap for structured JSON, `256 KiB` cap for failed log tails).
   - Never log `GH_TOKEN`, Authorization headers, or raw token values in `tracing` spans, error payloads, or spill logs.
2. **Concurrency Limiting & In-Flight Deduplication**:
   - A per-host `tokio::sync::Semaphore` bounds concurrent `gh` child processes (default `4` per host) to avoid saturating local file descriptors or triggering GitHub secondary rate limits.
   - Identical concurrent read requests (keyed by `(host, account_key, command_fingerprint)`) coalesce onto a single in-flight future and fan out the result to all waiters.
3. **Rate-Limit Circuit Breaker & Graceful Degradation**:
   - Parse GitHub primary (`X-RateLimit-Remaining == 0`, `X-RateLimit-Reset`) and secondary (`HTTP 403/429` / `API rate limit exceeded` / `secondary rate limit`) signals from `gh` stderr and GraphQL `rateLimit` fields.
   - When tripped, open a per-`(host, account)` circuit breaker until `reset_at` (or exponential backoff `30s → 60s → 120s` when no reset header is present).
   - While the breaker is open, read APIs serve stale cached snapshots from SQLite annotated with `stale: true` and `rate_limit_reset_at_ms`, while interactive writes return a typed `ForgeError::RateLimited { reset_at_ms }` without hammering the remote API.
4. **GraphQL Batch Consolidation**:
   - Use `gh api graphql` for composite views (PR list with review decision + check rollup + thread counts, PR detail with timeline + review threads, and multi-branch status batches across open worktrees) to minimize request count and subprocess overhead.
   - Reserve subcommands (`gh pr create`, `gh pr merge`, `gh run view --log-failed`, `gh auth status`) where CLI ergonomics or binary streaming are simpler and more stable.
5. **Remote Parsing & Host Resolution**:
   - Parse `origin` and `upstream` git remotes supporting HTTPS, `ssh://`, SCP-style `git@host:owner/repo.git`, and SSH config host aliases (resolving `HostName` when mapping to `GH_HOST`).
   - Support GitHub Enterprise Server (GHES) by always forwarding `--hostname <host>` / `GH_HOST=<host>` when `host != "github.com"`.
6. **Per-Project Account Binding (Optional)**:
   - Default behavior uses the host's default `gh` account for `host`.
   - When a workspace binds a specific `{ host, login }`, `ForgeService` calls `gh auth token --hostname <host> --user <login>` in memory, caches the handle only for the process lifetime (cleared on auth error), and passes `GH_TOKEN` strictly to that child process.
7. **Guided Readiness Diagnostics**:
   - Distinguish actionable states cleanly so UI can render a single guided recovery panel:
     - `CliNotInstalled` (show platform install command, e.g. `brew install gh` / `winget install GitHub.cli` / package manager)
     - `CliVersionTooOld` (minimum supported `gh` version: `2.40.0`)
     - `NotAuthenticated` (launch interactive terminal `gh auth login --hostname <host>` or copy command)
     - `MissingScopes { missing }` (e.g., `repo`, `read:org`, `workflow`; provide `gh auth refresh -s <scopes>`)
     - `NotAForkOrUnsupportedHost` (non-GitHub remote without an enabled adapter)

---

## 5. Durable Storage, Write-Operation Ledger & Safety Invariants

### 5.1 SQLite Schema (`crates/db`)

All Forge durable tables live in Vibex's existing SQLite WAL database (`crates/db`), following `docs/specs/runtime/database.md`:

| Table | Purpose | Key Columns |
| --- | --- | --- |
| `forge_workspace_bindings` | Per-workspace remote repo & optional account handle | `workspace_id PK`, `forge_kind`, `host`, `owner`, `repo_name`, `remote_name`, `account_login NULL`, `updated_at_ms` |
| `forge_snapshot_cache` | Short-TTL read cache & offline/rate-limit fallback | `cache_key PK`, `host`, `repo_key`, `payload_json`, `etag NULL`, `fetched_at_ms`, `expires_at_ms` |
| `forge_session_links` | Explicit & suggested Session ↔ PR/Issue bindings | `id PK`, `session_id`, `repo_key`, `entity_kind` (`pr` \| `issue`), `entity_number`, `strength` (`strong` \| `suggested`), `source` (`branch` \| `cli_intercept` \| `created_by_vibex` \| `manual` \| `transcript_scan`), `dismissed_at_ms NULL`, `created_at_ms` |
| `forge_pr_cleanup_offers` | Server-persisted post-merge worktree cleanup offers | `repo_key`, `pr_number`, `worktree_path`, `status` (`pending` \| `cleaned` \| `kept`), `decided_at_ms NULL`, `decided_by_client NULL` |
| `forge_review_drafts` | Local uncommitted PR review comment queue & file viewed flags | `id PK`, `repo_key`, `pr_number`, `head_sha`, `file_path`, `line_number NULL`, `side NULL`, `body`, `created_at_ms` |
| `forge_action_ledger` | Atomic idempotency & crash-recovery ledger for all Forge writes | `idempotency_key PK`, `action_kind`, `repo_key`, `entity_number NULL`, `expected_head_sha NULL`, `op_marker`, `state` (`prepared` \| `attempted` \| `committed` \| `not_executed` \| `unknown`), `remote_ref_json NULL`, `last_error NULL`, `created_at_ms`, `updated_at_ms` |

### 5.2 Write-Operation Ledger & Crash Recovery

Every external Forge write (create PR, comment, review submission, merge, rerun, close/reopen) runs through a 4-stage state machine:

```text
prepared ──▶ attempted ──▶ committed
                │
                ├──▶ not_executed   (deterministic pre-flight or 4xx validation rejection)
                └──▶ unknown        (timeout, process kill, or transport drop mid-flight)
```

1. **Atomic Claim (`prepared`)**: Insert into `forge_action_ledger` with caller's `idempotency_key` before spawning `gh`. If a row already exists:
   - `committed`: return stored `remote_ref_json` immediately (idempotent replay).
   - `prepared` or `attempted`: return `ForgeError::ActionInFlight` (mutual exclusion).
   - `unknown`: run the **Recheck Protocol** before allowing retry.
   - `not_executed`: allow retry only with a new `idempotency_key` or explicit user retry.
2. **Invisible Op-Marker for Comment/Review Idempotency**:
   - Automated and ledger-tracked comments/reviews may embed a compact HTML comment marker `<!-- vibex-op:<short-hash> -->` at the bottom of the body.
   - On startup recovery or retry of an `unknown` write, `ForgeService` queries recent comments/reviews or current PR state (`state`, `mergedAt`, `headRefOid`) to reconcile `unknown → committed` or `unknown → not_executed` without creating duplicate posts.
3. **Nullable Rollback Preservation**:
   - When an optional workspace override (`account_login`) fails validation, rollback restores the previous persisted value (including `NULL` default account) while keeping the actionable error on the status response.

### 5.3 Hard Safety Invariants

| Invariant | Rule |
| --- | --- |
| **`head_sha` Merge Pinning** | Every `merge_change_request` MUST pass `expected_head_sha` (the exact commit SHA inspected by the user or verified green by CI). `gh pr merge --match-head-commit <expected_head_sha>` rejects the merge atomically if new commits landed after review. |
| **Non-Destructive Conflict Repair** | Automated conflict resolution ALWAYS merges the base branch (`git fetch && git merge origin/<base>`) rather than rebasing and force-pushing (`git push --force` is forbidden in automated flows). |
| **No Automated Approval** | AI code review flows may save local drafts or submit `--comment` reviews only. Automated `--approve` is prohibited; approval requires explicit human confirmation. |
| **Untrusted Fork Isolation** | PRs with `is_cross_repository == true` (external forks) are excluded from automatic code checkout, local build/test execution, and CI auto-fix unless a human explicitly authorizes and checks out the PR. |
| **Self-Comment Loop Prevention** | Bot watchers filter out comments authored by the active Vibex/GitHub login or bearing a `vibex-op` marker so the Bot never reacts to its own posts. |
| **Log Secret Redaction** | Failed CI logs fetched via `gh run view --log-failed` pass through Vibex's redaction filter (stripping Bearer tokens, GitHub `ghp_`/`gho_`/`ghs_`/`github_pat_` tokens, AWS/generic API keys, and PEM blocks) before storing in session context or rendering in UI. |

---

## 6. Surface Layout, Interaction & Multi-Client Boundaries

Design complies with Vibex's GPUI Kit Design Guides: semantic `cx.theme()` tokens only, no card-in-card nesting, single primary CTA per decision zone, progressive disclosure for metadata, and full keyboard accessibility.

### 6.1 Dual-Entry Desktop Information Architecture (`apps/desktop`)

Forge surfaces in **two coordinated places** without cluttering the existing Code Workbench:

#### Entry A: **Repo Hub** (`仓库中心`) — Primary Full-Width Workspace View
- **Placement**: Top navigation section of the left sidebar alongside **Config Center** and **Usage**, keeping the project/session tree untouched below.
- **Top Scope Bar (1 compact row, 40px)**:
  - Workspace scope selector: `Current Project` / `All Projects` / specific bound workspace.
  - Dynamic platform & account pill (`GitHub · @login · owner/repo` or readiness badge).
  - Capability-driven tabs: `Pull Requests` (`capabilities.change_request_plural`), `Issues`, `Actions` (`capabilities.ci_label`), `Releases` (plus `Projects` in P3 when enabled).
  - Search/filter input + manual `Refresh` action + primary create action (`Create PR` / `New Issue`).
- **Master–Detail Body (`flex_row`, `flex_1 min_w_0`)**:
  - **Master List (300–340px, `VirtualList`)**: Compact 2-line rows showing `#number`, title, state badge, check dot (`passing` / `failing` / `pending`), review indicator, author, relative time, and linked session/bot pill. Quick filter pills (`Open`, `Mine`, `Review Requested`, `Draft`, `Merged`).
  - **Detail Pane (`flex_1 min_w_0`)**:
    - Sticky header: `#number` + title, branch badge (`head → base`), CI/review summary chips, linked session / Bot item / PR jump chips, and **one primary CTA** (`Merge PR` when ready / `Fix CI with Agent` when failing / `Start Session` on an issue) plus secondary action dropdown (`Hand Off to Bot` on issues, `Checkout Worktree`, `Copy URL`, `Open in Browser`, `Mark Ready`, `Close`).
    - Sub-tabs for PR detail:
      1. **Overview & Discussion**: Rendered description, linked sessions/bot items, review threads with inline `Reply`, `Resolve`, and **`Quote to Composer`** (sends file/line/comment context into the linked coding session).
      2. **Files Changed**: Side-by-side / unified diff reusing Vibex's existing diff viewer, file tree with per-file **`Viewed` checkbox**, inline comment composer that queues comments into `forge_review_drafts`, and a sticky `Submit Review (N drafts)` bar (`Comment` / `Approve` / `Request Changes`).
      3. **Checks**: Grouped workflow jobs with status, duration, inline redacted `--log-failed` tail viewer, `Rerun Failed Jobs`, and `Fix CI with Agent` (creates/opens a session seeded with the classified failure summary).
- **Keyboard Navigation**: `J`/`K` or `↑`/`↓` move master selection, `Enter` focuses detail, `R` refreshes, `V` toggles file `Viewed` in diff mode, `Cmd/Ctrl+Enter` submits comment/review, `Esc` clears search or closes sheet.

#### Entry B: **Compact Branch PR & CI Card** inside `RightRailMode::Git`
- **Placement**: Embedded directly inside the existing `RightRailMode::Git` panel (`apps/desktop/src/code_workbench.rs`), positioned **immediately below** the branch/sync header bar and **above** the `Changes | History` segmented control. Do **not** add a third top-level tab to `RightRailMode`.
- **5 Lifecycle States** (single quiet surface, max 1 primary CTA + 1 secondary link):

| State | Visual Summary | Primary CTA | Secondary Action |
| --- | --- | --- | --- |
| `NotReady` | `gh` missing or unauthenticated | `Set Up GitHub` | `Dismiss` |
| `DefaultBranch` | Collapsed 1-line link (`owner/repo · N open PRs`) | `Open Repo Hub` | — |
| `NoPr` | Branch pushed/ahead with no open PR | `Create PR` | `Draft with Agent` |
| `OpenFailing` | `#123 · Checks failing (2/8)` | `Fix CI with Agent` | `Full Review` (jumps to Repo Hub detail) |
| `ReadyToMerge` | `#123 · Approved · Checks passing` | `Merge PR` (pinned to `head_sha`) | `Full Review` |
| `Merged` | `#123 · Merged · Worktree still active` | `Clean Up Worktree` | `Keep` / `View PR` |

### 6.2 Native Mobile (`apps/mobile` & `crates/vibex-mobile-ui`) Design

Mobile (`nsh` native UIKit / Android views) focuses on **triage, PR/CI tracking, agent dispatch, approvals, and lightweight diff inspection** over Remote Domain RPCs (`ForgeBackend`), adhering strictly to [Mobile Native](../surfaces/mobile-native.md) and [UI Architecture Boundary](../../architecture/ui-boundary.md):

- **TUI exclusion**: `apps/tui` is out of scope and does not render Forge surfaces.
- **Shared projection boundary**: View-state projections (`BranchForgeStatus`, `ChangeRequestSummary`, `ForgeOfferCard`) live in `crates/vibex-ui` (`default-features = false`). `crates/vibex-mobile-ui` adds a pure-view module (`screens/forge.rs`) and `ForgeHost` signal/callback contract with zero transport or GPUI dependencies, sourcing all colors from `crates/vibex-ui/theme/tokens.json` → `apps/mobile/theme.json`.

#### Three Coordinated Native Entries (Respecting the 3-Page Horizontal Pager)

1. **Entry 1 — Left Page (`ShellPage::Sessions`) Top Header Circular Tinted Icon Button → Opens Repo Hub in Center Page (`ShellPage::Home`)**:
   - **Placement**: Mounted in the `sessions-page` top header row beside the existing trailing controls (`ellipsis` sidebar options and `chevron-right` return button), keeping **zero extra vertical rows** in the Bot / Search / Projects list.
   - **Visual**: Circular filled/tinted icon button (`theme::ROUND_CONTROL` inside a `>= 44pt` touch target, semantic tinted fill such as `theme::tint(theme::accent_purple())` or `theme::accent_blue()` with a Repo/PR glyph and an optional compact corner status dot: red for failing CI > amber for review requested; omitted when healthy).
   - **Navigation & State Preservation**: Pressing the button sets `repo_hub_open = true` and calls `pager.close()`, sliding smoothly back to the center page (`ShellPage::Home` / `conversation-page`) to display the mobile **Repo Hub** view. Following the same mounting pattern as `new_session_page`, the underlying active conversation `column` remains mounted and hidden (`.hidden()`), preserving scroll offset and draft state.
   - **Gesture & Back Behavior**: While Repo Hub is active in the center page, swiping right (or tapping the top-left menu button) still reveals `ShellPage::Sessions` to switch sessions (selecting a session clears `repo_hub_open`); swiping left to the session workbench is disabled while Repo Hub is open. System back unwinds Repo Hub detail → list first, then closes `repo_hub_open` back to the conversation.
2. **Entry 2 — Right Page (`WorkbenchTab::Changes`) Top Compact PR/CI Card**:
   - Keeps the existing 3-segment `WorkbenchTab::{Files, Changes, Terminal}` track unchanged (never adding a 4th tab or horizontal tab scroller).
   - Embeds the same 5-state branch PR/CI card directly below the branch bar and above the changed-files list inside `screens/git.rs` (collapsing to a single link on the default branch). Opening PR detail unwinds locally via `WorkbenchTab::Changes::back` before closing the workbench.
3. **Entry 3 — Bot `NeedsYouInbox` & Push Approval Cards**:
   - Reuses `screens/needs_you_inbox.rs` and `BotOfferSpec` for mobile's highest-frequency actions: CI failures past retry cap, external-reviewer or external-issue comment routing (`Let Agent Fix` / `Later` — never auto-editing without user decision), Bot-drafted Issue/PR reply approvals, green PR merge approval (opening the `head_sha`-pinned confirmation sheet), and post-merge worktree cleanup (`Clean Up Worktree` / `Keep`).

#### Mobile Repo Hub Three-Level Vertical Flow

| Level | Surface | Mobile Layout & Ergonomics |
| --- | --- | --- |
| **L1 List** | `RepoHubScreen` (mounted in `ShellPage::Home`) | Max 2 chrome rows: Row 1 (`52pt` header: left menu/back + workspace scope Bottom Sheet selector + manual refresh); Row 2 (`ForgeCapabilities`-driven 3-segment track: `PR` / `Issues` / `Actions`, with `Releases` in overflow sheet). Horizontal filter chips yield sideways pans without triggering pager back-swipe. |
| **L2 Detail** | `ChangeRequestDetailScreen` / `IssueDetailScreen` | PR detail has 3 sub-tabs: **Overview** (summary, linked session/Bot item jump, review threads with `Quote to Session`), **Files** (reuses `screens/git_diff.rs` collapsible per-file diff + per-file `Viewed` toggle; omits heavy line-by-line draft editor), **Checks** (failed jobs pinned first, PC-redacted log tail capped at `32 KiB`, one-tap `Fix CI with Agent` / `Rerun`). Issue detail displays linked Bot item status, linked sessions, and linked PRs with sticky actions (`Start Session` / `Hand Off to Bot`). Safe-area sticky footer holds at most 1 primary CTA + 1 secondary action/overflow button. |
| **L3 Action Sheets** | `ConfirmMergeSheet` / `CreatePrSheet` / `SubmitReviewSheet` | Bottom sheets claiming vertical drag only (`>= 1.6x` vertical ratio). `ConfirmMergeSheet` explicitly displays merge method (`Squash`/`Merge`/`Rebase`) and the pinned 7-char `head_sha`; `SubmitReviewSheet` submits whole-PR `Comment` / `Approve` / `Request Changes`. |

#### Mobile Payload, Offline & Rate-Limit Rules

- Remote list RPCs default to `limit: 20` with cursor pagination; diffs and CI logs load lazily on tab entry (`32 KiB` mobile log tail cap vs `256 KiB` desktop cap).
- When the PC host is offline or rate-limited, mobile renders the last cached snapshot with a quiet non-blocking banner and explicit `disabled` write controls; all mutations carry `idempotency_key` so cellular retries never double-merge or double-post.

---

## 7. Project Session, Vibex Bot & IM Channel Linkages

Forge integrates directly with Vibex's existing session, worktree, Bot, and IM subsystems rather than inventing parallel workflows.

### 7.1 Project Session & Worktree Linkages

1. **Two-Tier Session ↔ Forge Linking (`forge_session_links`)**:
   - **Strong auto-link** (bound automatically):
     - Active session worktree branch matches an open PR's `head_ref`.
     - PR or Issue was created via Vibex UI or Operator tool from that session.
     - Terminal/agent command interception detects `gh pr create`, `gh pr checkout`, `gh pr edit`, or `gh pr view` executed in the session's PTY/tool runner.
     - Session was launched via `Work on Issue` or `Fix CI with Agent` from Repo Hub.
   - **Suggested link** (shown as a dismissible chip, never silently bound):
     - Lightweight scan of user messages (excluding tool output, code blocks, and machine-generated stack traces) detects `#123` or a full repository PR/Issue URL.
2. **One-Click Workflows**:
   - **Work on Issue**: Provisions a managed worktree via `WorktreeCoordinator` (`docs/specs/runtime/worktree-coordinator.md`), opens a new Project Session with structured issue title/body/labels context, and creates a strong `entity_kind = "issue"` link.
   - **Create PR with Agent**: Generates a structured PR title/summary from branch commits and diff; if the session has a linked Issue `#N`, automatically appends `Closes #N` to the PR body to form the `Issue ↔ Session ↔ PR` triangle; previews in a confirmation sheet, creates the PR via `ForgeService`, binds the session, and optionally attaches a Bot `watch_pr` monitor.
   - **Fix CI with Agent**: Fetches failed job logs (`gh run view --log-failed`), classifies failure categories (build/test/lint/typecheck/infra), redacts secrets, and dispatches a targeted prompt into the linked session (or spawns a new session on that PR's worktree).
   - **Quote Review Comment to Composer**: Injects `{ file_path, line_range, author, comment_body, thread_id }` as a structured context attachment in the linked session's composer.
   - **Post-Merge Worktree Cleanup Offer**: When a linked PR transitions to `Merged`, `ForgeService` creates a durable `forge_pr_cleanup_offers` record (`status = pending`). Desktop and Mobile render the offer (`Clean Up Worktree` / `Keep`); accepting runs `WorktreeCoordinator` destructive preflights before deleting the worktree and marks the offer `cleaned` across all connected clients.
3. **Workbench & Productivity Linkages**:
   - **Composer `#` / `@pr` / `@issue` / `@ci` Structured References & Live Status Chips**: Typing `#<number>`, `@pr`, `@issue`, or `@ci` in the composer opens an autocomplete picker backed by `forge_snapshot_cache` and attaches bounded PR diff summaries, issue details, or redacted failed CI logs as structured prompt context. `#<number>` references inside timelines and sidebar metadata resolve into clickable live status chips (state + check dot) that jump directly into Repo Hub detail.
   - **PR / Issue-Level AI Token & Cost Attribution**: Joins `forge_session_links` (including delegated child sessions) with Vibex's existing usage snapshots (`docs/specs/runtime/agent-usage-statistics.md`) to project cumulative token volume, estimated cost, session count, and CI auto-fix attempts directly onto PR and Issue detail headers.
   - **Repository Convention Awareness (`CODEOWNERS` & Templates)**: When drafting a PR or Issue, `ForgeService` reads workspace templates (`.github/PULL_REQUEST_TEMPLATE.md`, `.github/ISSUE_TEMPLATE/`) to pre-seed structured descriptions and parses `CODEOWNERS` against the PR's changed paths to suggest reviewers automatically.
   - **One-Click Ephemeral Worktree PR Preview**: From any open or review-requested PR, tapping `Preview PR` checks out the PR into an isolated ephemeral worktree via `WorktreeCoordinator` (leaving the user's active working tree untouched), optionally launches the project's preview inside Embedded Browser (`docs/specs/runtime/embedded-browser.md`), and offers one-click teardown once review finishes. For cross-repository forks (`is_cross_repository == true`), checkout and local preview always require explicit human confirmation in line with §5.3.

### 7.2 Vibex Bot Integration (`crates/bot`)

`crates/core/src/bot.rs` and `crates/bot` already define PR-watch (`BotPrWatchTrigger`) and work-item (`BotItem`, `BotSessionLink`) primitives; `ForgeService` becomes their authoritative event producer and extends `BotItem` symmetrically so both **Issues** and **PRs** close the full `Issue ↔ BotItem ↔ Worker Session ↔ PR` loop:

1. **Issue ↔ `BotItem` Data Contract (`crates/core/src/bot.rs`, `crates/bot/src/items.rs`)**:
   - Add `BotIssueRef { repo, number, url, state }` (symmetric to `BotPrRef`) and `#[serde(default)] pub linked_issue_refs: Vec<BotIssueRef>` on `BotItem` so existing persisted items deserialize cleanly with an empty list.
   - Add `pub linked_issue_count: usize` on `BotItemDetail` alongside `linked_pr_count`.
   - Store canonical external keys on `BotSessionLink.external_ref` (e.g., `forge:issue:<host>/<owner>/<name>#<number>` and `forge:pr:<host>/<owner>/<name>#<number>`) so Bot sessions, `BotItem`s, and `forge_session_links` join without fragile string matching.
2. **Issue → Bot End-to-End Loops**:
   - **Hand Off Issue to Bot (`dispatch_issue_to_bot`)**: From Desktop or Mobile Repo Hub, tapping `Hand Off to Bot` creates or reuses a `BotItem` bound to `linked_issue_refs`. The Bot plans the fix, delegates a worker session in a managed worktree, opens a PR referencing `Closes #<number>` (binding `linked_pr_refs`), and transitions into `watch_pr` until merge.
   - **Bidirectional Status Projection**: Repo Hub's Issue list and detail display linked `BotItem` status (`Working` / `NeedsYou` / `Done`), linked project sessions, and linked PRs; Bot's `Items` drawer and `today.rs` display source Issue `#N` alongside output PR `#M`.
   - **Issue Triage Watch & External-Author Boundary**: Optional polling for assigned or designated-label issues creates `Planned`/`NeedsYou` items or notifies on new comments. **Strict safety rule**: comments from non-owners on a tracked Issue ONLY escalate to `NeedsYou` and NEVER trigger automated code edits, branch checkout, or shell execution.
   - **Approval-Gated Issue Replies**: When a Bot finishes investigation or opens a fix PR, it drafts a reply via `BotOfferSpec::ApproveIssueComment { repo, issue_number, draft_hash }`; once approved, `ForgeService` posts it through `forge_action_ledger` with the `vibex-op` marker to prevent duplicate posts and self-comment loops.
3. **PR Watch Loop (`crates/bot/src/watch_pr.rs` & `crates/core/src/bot.rs`)**:
   - `ForgeService` polls active `BotPrWatchTrigger` records (`repo`, `pr_number`, `pr_url`, `owner_login`, `worker_session_id`, `delegation_id`, `head_sha`) on an adaptive schedule (backoff when idle, immediate refresh on local push or user action, paused on rate-limit breaker).
   - State deltas emit typed `BotPrWatchSignal` variants (`CiPassed`, `CiFailed { summary }`, `MergeConflict { summary }`, `ReviewComment { author_login, body }`, `Merged`, `Closed`, `TimedOut`) directly into `evaluate_pr_watch_signal`.
   - Preserves existing Bot invariants in `crates/bot/src/watch_pr.rs`:
     - Maximum `BOT_WATCH_PR_DEFAULT_MAX_ATTEMPTS` (`2`) automatic fix attempts before escalating to `NeedsYou`.
     - **Strict Owner-vs-External Reviewer boundary**: Comments from `owner_login` may trigger worker follow-up; comments from external reviewers NEVER auto-edit code and escalate immediately to `NeedsYou` for user direction.
     - Review feedback fixes follow one-commit-per-comment hygiene and never force-push.
     - Watch timeout emits `PrWatchDecision::EmitWaitEndedCard`.
4. **Lifecycle Sync & Extended Close Guard (`crates/bot/src/items.rs`, `crates/bot/src/tidy_up.rs`)**:
   - Populate both `BotItemDetail.linked_pr_count` and `BotItemDetail.linked_issue_count` from `BotItem` refs and `forge_session_links`.
   - **Remote-Close Sync**: When a linked PR merges and closes its remote Issue, `ForgeService` refreshes the linked `BotItem` so it can advance cleanly toward `Done` (or emit a final confirmation/cleanup card).
   - **Close Guard**: Before `tidy_up` closes or archives a `BotItem`, query live/cached states for both linked PRs and linked Issues. If any linked PR is still `Open`/`Draft` (or has failing checks / unresolved threads) or any linked Issue remains `open` without an active resolution, block silent closure and present a confirmation/keep option explaining which PRs or Issues remain open.
5. **Idempotent Offer Cards (`crates/bot/src/offers.rs`) & Today Digest (`crates/bot/src/today.rs`)**:
   - Extend `BotOfferSpec` with Forge approval and handoff cards (`ApprovePrMerge { repo, pr_number, head_sha }`, `ApprovePrComment { repo, pr_number, draft_hash }`, `ApproveIssueComment { repo, issue_number, draft_hash }`, `CleanupMergedWorktree { repo, pr_number, worktree_path }`) keyed deterministically so repeated polls never duplicate cards.
   - Surface "Assigned open Issues", "PRs awaiting your review", "Your PRs ready to merge", and "Failing CI on active work" in `crates/bot/src/today.rs`.
6. **Scheduled Automation (`crates/agent/src/scheduler.rs`)**:
   - Support opt-in scheduled recipes (e.g., daily review-requested pre-review triage creating local drafts or `--comment` notes only, skipping external forks and honoring rate-limit budgets).

### 7.3 IM Channel Synchronization (`crates/im-channel`)

- When a Bot `NeedsYou` escalation or high-impact `BotOfferSpec` fires (CI failed after max attempts, external reviewer or external issue comment arrived, Bot-drafted Issue/PR reply awaits approval, or PR is green and ready to merge with pinned `head_sha`), `crates/im-channel` mirrors the actionable card to bound Telegram / Lark channels using the existing `service_approvals` and `service_events` pipelines.
- Approving a merge or comment from Telegram/Lark submits the same `MutationRequest` with `idempotency_key` and `expected_head_sha` to `ForgeService`, synchronizing completion state back to Desktop and Mobile.

### 7.4 Operator MCP Tool Policy (`crates/operator`)

Expose Forge capabilities to coding agents and delegated subagents via structured MCP tools under a strict read-first / write-gated policy:

| Category | Tools | Default Policy |
| --- | --- | --- |
| **Read (Auto-Allowed)** | `forge_get_status`, `forge_list_prs`, `forge_get_pr`, `forge_get_pr_diff`, `forge_list_issues`, `forge_get_issue`, `forge_get_ci_runs`, `forge_get_failed_ci_log` | Allowed for authorized workspace repos; responses are bounded and secret-redacted |
| **Low-Risk Local / Draft Writes** | `forge_stage_review_draft`, `forge_link_session` | Allowed locally; does not publish externally |
| **External Writes (Approval-Gated)** | `forge_create_pr`, `forge_post_comment`, `forge_submit_review`, `forge_create_issue`, `forge_rerun_ci` | Requires user approval (or explicit session/bot policy grant); recorded in `forge_action_ledger` |
| **High-Impact Destructive / Merge** | `forge_merge_pr`, `forge_close_pr` | ALWAYS requires explicit human approval with pinned `head_sha` (for merge) and ledger idempotency key |

---

## 8. Phased Delivery Plan (P0–P3) & Verification Matrix

### 8.1 Delivery Phases

| Phase | Scope | Exit Criteria |
| --- | --- | --- |
| **P0 — Core & GitHub `gh` Foundation** | `crates/core/src/forge.rs`, `BotIssueRef` / `BotItem.linked_issue_refs` in `crates/core/src/bot.rs`, `crates/forge` (`CliRunner`, `GhForgeProvider`, readiness probe, GraphQL reads, rate-limit breaker, concurrency/dedup), `crates/db` schema & `forge_action_ledger`, `crates/vibex-backend` `ForgeBackend`, `ForgeService` in `DesktopRuntime` | Full mock-`CliRunner` unit/contract suite green; `gh` readiness & rate-limit degradation verified; zero credential storage |
| **P1 — Desktop Dual-Entry UI & Session Workflows** | Right Git Rail compact 5-state PR/CI card; Left-sidebar top **Repo Hub** (`Pull Requests`, `Issues`, `Actions`, `Releases`) Master–Detail view; diff `Viewed` state, local draft review queue, `Quote to Composer`, Composer `#` / `@pr` / `@issue` / `@ci` structured references & live timeline status chips, `CODEOWNERS` reviewer suggestions & PR/Issue template pre-fill, `Work on Issue` + auto `Closes #N` PR linkage, `Create PR`, `Fix CI with Agent`, two-tier session linking, post-merge worktree cleanup offer | Desktop UI passes GPUI Kit checklist (semantic tokens, keyboard navigation, no trailing ellipsis); Remote Domain APIs expose `ForgeBackend` |
| **P2 — Bot, IM Channel, Operator MCP, Analytics & Native Mobile Loop** | Wire `ForgeService` polling into `crates/bot/src/watch_pr.rs`, `dispatch_issue_to_bot` (`Issue ↔ BotItem ↔ Session ↔ PR` loop), `items.rs` extended Close Guard (PR + Issue), `offers.rs` (`ApproveIssueComment` / `ApprovePrMerge` / cleanup), `today.rs`, PR/Issue-level AI token & cost attribution rollup, one-click ephemeral Worktree PR preview (with Embedded Browser + fork confirmation guard), `crates/im-channel` Telegram/Lark approval cards, `crates/operator` read/write MCP tools, and Native Mobile (`crates/vibex-mobile-ui/src/screens/forge.rs`: left-header circular icon button → center-page Repo Hub, `WorkbenchTab::Changes` 5-state PR/CI card, Bot `NeedsYouInbox` approval & cleanup cards) | End-to-end Bot PR-watch & Issue-handoff state machine tests (max attempts, owner vs external boundary on PR & Issue comments, `head_sha` mismatch refusal, self-comment filtering, crash recovery of `unknown` ledger entries); usage attribution rollup & `CODEOWNERS` matcher tests green; `pnpm check:mobile-native` and headless mobile UI tests pass |
| **P3 — Multi-Forge & Advanced Workflows** | GitLab (`glab`) / Forgejo / Gitea adapters implementing `ForgeProvider` + `ForgeCapabilities`; GitHub Projects V2 board view; Stacked PR visualization; scheduled review-triage automation | Capability-driven Desktop & Mobile UI adapt nouns (`Merge Requests`, `Pipelines`) without branching in components |

### 8.2 Verification Matrix

| Layer | Required Automated Verification |
| --- | --- |
| `crates/forge` | Mock `CliRunner` unit tests covering: remote URL & SSH alias parsing, GraphQL response decoding, concurrency semaphore & in-flight dedup, primary/secondary rate-limit breaker + stale fallback, Windows `CREATE_NO_WINDOW` arg safety, secret redaction in `--log-failed` tails, `CODEOWNERS` path-matching & template discovery |
| `crates/db` & `crates/desktop-runtime` | SQLite migration & repository tests; `forge_action_ledger` idempotency replay, concurrent claim mutual exclusion, and `unknown → committed/not_executed` crash recheck; `head_sha` mismatch refusal; nullable `account_login` rollback preservation; two-tier transcript link exclusion of code/machine blocks; `Closes #N` PR-from-Issue triangular linkage; PR/Issue usage-attribution rollup across linked & delegated sessions; ephemeral PR preview worktree cleanup & fork confirmation guard |
| `crates/bot` & `crates/im-channel` | `watch_pr` & Issue-handoff integration tests (`BotItem.linked_issue_refs` backward-compatible deserialization, `dispatch_issue_to_bot` idempotency, `CiFailed` retry cap, external PR/Issue comment immediate `NeedsYou` with zero auto-execution, `Merged` cleanup offer emission, Close Guard blocking tidy-up on open PR or unresolved Issue, self-comment loop suppression) |
| `crates/vibex-mobile-ui` & `apps/mobile` | Headless `nsh` view tests for left-header circular icon entry → center-page Repo Hub mount/unmount (preserving hidden conversation), `WorkbenchTab::Changes` 5-state PR/CI card & `back()` unwinding, `ConfirmMergeSheet` `head_sha` binding, and `pnpm check:mobile-native` + `cargo test -p vibex-mobile --locked` |
| Live Integration (`smoke:forge`) | Opt-in smoke target against a disposable test repository exercising `gh` readiness probe, GraphQL PR/Issue/CI reads, and ledger-tracked comment/review round-trips |
| Repository Quality Gates | `pnpm check:rust`, `pnpm check:licenses`, `pnpm check:mobile-native`, and targeted `cargo test -p vibex-core -p vibex-forge -p vibex-db -p vibex-backend -p vibex-bot -p vibex-desktop-runtime -p vibex-mobile` |
