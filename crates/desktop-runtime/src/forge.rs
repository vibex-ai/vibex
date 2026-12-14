//! Authoritative runtime service for Vibex Forge & Repository Hub (`ForgeHandle`).
//!
//! Coordinates Forge CLI providers (`vibex-forge`), SQLite persistence &
//! idempotency ledger (`vibex-db`), stale-while-revalidate caching, two-tier
//! session linking, AI usage attribution rollups, post-merge worktree cleanup
//! offers, and Bot Issue/PR orchestration.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use vibex_core::{
    BotId, BotIssueRef, BotItem, BotItemStatus, BotPrWatchSignal, BranchForgeLifecycle,
    BranchForgeStatus, ChangeRequestDetail, ChangeRequestListQuery, ChangeRequestPage,
    ChangeRequestState, ChangeRequestSummary, CheckRollupState, CiRunListQuery, CiRunPage,
    CreateChangeRequestInput, CreateIssueInput, DispatchIssueToBotInput, DispatchedBotItemSummary,
    ForgeActionReceipt, ForgeActionState, ForgeCapabilities, ForgeDiffFile, ForgeEntityKind,
    ForgeIssueDetail, ForgeKind, ForgeLinkSource, ForgeLinkStrength, ForgeReadiness,
    ForgeReleaseSummary, ForgeRepoConventions, ForgeRepoRef, ForgeReviewDraft,
    ForgeWorkspaceBinding, IssueListQuery, IssuePage, LinkSessionForgeInput,
    MergeChangeRequestInput, MergeCleanupDecisionInput, MergeCleanupOffer, PostCommentInput,
    RedactedLogTail, RerunCiInput, SessionForgeLink, SubmitReviewInput, VibexError, VibexResult,
    VibexSessionId, WorkspaceId, unix_timestamp_ms,
};
use vibex_db::{
    BotItemRepository, BotRepository, ForgeActionClaimOutcome, ForgeRepository,
    WorkspaceRepository, open_database,
};
use vibex_forge::{
    CliRequest, CliRunner, ForgeCallContext, ForgeError, ForgeRegistry, RateLimitBreaker,
    RemoteWriteOutcome, TokioCliRunner, build_default_registry, build_op_marker,
    discover_repo_conventions, parse_git_remote_v, read_default_ssh_config,
    select_preferred_remote,
};

const LIST_CACHE_TTL_MS: i64 = 30_000;
const DETAIL_CACHE_TTL_MS: i64 = 20_000;
const BRANCH_CACHE_TTL_MS: i64 = 15_000;

/// Clonable handle mounted on `DesktopRuntime` and exposed to local/remote
/// backends, Bot orchestration, IM channels, and Operator MCP tools.
#[derive(Clone)]
pub struct ForgeHandle {
    inner: Arc<ForgeService>,
}

struct ForgeService {
    db_path: PathBuf,
    runner: Arc<dyn CliRunner>,
    breaker: Arc<RateLimitBreaker>,
    registry: ForgeRegistry,
}

impl ForgeHandle {
    pub fn new(db_path: PathBuf) -> Self {
        let runner: Arc<dyn CliRunner> = Arc::new(TokioCliRunner::new());
        let breaker = Arc::new(RateLimitBreaker::new());
        Self::with_runner(db_path, runner, breaker)
    }

    pub fn with_runner(
        db_path: PathBuf,
        runner: Arc<dyn CliRunner>,
        breaker: Arc<RateLimitBreaker>,
    ) -> Self {
        let registry = build_default_registry(runner.clone(), breaker.clone());
        Self {
            inner: Arc::new(ForgeService {
                db_path,
                runner,
                breaker,
                registry,
            }),
        }
    }

    // -----------------------------------------------------------------------
    // Workspace Resolution & Account Binding
    // -----------------------------------------------------------------------

    pub async fn resolve_workspace_binding(
        &self,
        workspace_id: &WorkspaceId,
    ) -> VibexResult<ForgeWorkspaceBinding> {
        {
            let conn = open_database(&self.inner.db_path)?;
            if let Some(binding) = ForgeRepository::get_workspace_binding(&conn, workspace_id)? {
                return Ok(binding);
            }
        }

        let workspace_path = {
            let conn = open_database(&self.inner.db_path)?;
            WorkspaceRepository::get(&conn, workspace_id)?
                .map(|(_, ws)| PathBuf::from(ws.root_path))
                .ok_or_else(|| {
                    VibexError::storage(
                        "workspace_not_found",
                        format!("workspace '{}' not found", workspace_id.as_str()),
                    )
                })?
        };

        let out = self
            .inner
            .runner
            .run(
                CliRequest::new("git", vec!["remote".into(), "-v".into()])
                    .with_cwd(&workspace_path)
                    .with_timeout_ms(5_000),
            )
            .await
            .map_err(ForgeError::into_vibex_error)?;
        if !out.success() {
            return Err(VibexError::process(
                "forge_remote_discovery_failed",
                format!("git remote -v failed: {}", out.stderr.trim()),
            ));
        }

        let remotes = parse_git_remote_v(&out.stdout);
        let ssh_cfg = read_default_ssh_config();
        let repo = select_preferred_remote(&remotes, None, ssh_cfg.as_deref())
            .map_err(ForgeError::into_vibex_error)?;

        let binding = ForgeWorkspaceBinding {
            workspace_id: workspace_id.clone(),
            repo,
            account_login: None,
            updated_at_ms: unix_timestamp_ms(),
        };
        let conn = open_database(&self.inner.db_path)?;
        ForgeRepository::upsert_workspace_binding(&conn, &binding)?;
        Ok(binding)
    }

    pub async fn bind_workspace_account(
        &self,
        workspace_id: &WorkspaceId,
        account_login: Option<String>,
    ) -> VibexResult<ForgeWorkspaceBinding> {
        let mut binding = self.resolve_workspace_binding(workspace_id).await?;
        let normalized = account_login
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let conn = open_database(&self.inner.db_path)?;
        ForgeRepository::set_workspace_account_login(&conn, workspace_id, normalized.as_deref())?;
        binding.account_login = normalized;
        binding.updated_at_ms = unix_timestamp_ms();
        Ok(binding)
    }

    pub async fn discover_conventions(
        &self,
        workspace_id: &WorkspaceId,
        changed_paths: &[String],
    ) -> VibexResult<ForgeRepoConventions> {
        let workspace_path = {
            let conn = open_database(&self.inner.db_path)?;
            WorkspaceRepository::get(&conn, workspace_id)?
                .map(|(_, ws)| PathBuf::from(ws.root_path))
                .ok_or_else(|| {
                    VibexError::storage(
                        "workspace_not_found",
                        format!("workspace '{}' not found", workspace_id.as_str()),
                    )
                })?
        };
        Ok(discover_repo_conventions(&workspace_path, changed_paths))
    }

    // -----------------------------------------------------------------------
    // Readiness & Branch Compact Card
    // -----------------------------------------------------------------------

    pub async fn probe_readiness(
        &self,
        workspace_id: &WorkspaceId,
    ) -> VibexResult<(ForgeReadiness, ForgeCapabilities, Option<ForgeRepoRef>)> {
        let binding = match self.resolve_workspace_binding(workspace_id).await {
            Ok(b) => b,
            Err(_) => {
                let provider = self
                    .inner
                    .registry
                    .get(ForgeKind::GitHub)
                    .map_err(ForgeError::into_vibex_error)?;
                let readiness = provider
                    .probe_readiness("github.com", None)
                    .await
                    .map_err(ForgeError::into_vibex_error)?;
                return Ok((readiness, provider.capabilities(), None));
            }
        };

        let provider = self
            .inner
            .registry
            .get(binding.repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let readiness = provider
            .probe_readiness(&binding.repo.host, binding.account_login.as_deref())
            .await
            .map_err(ForgeError::into_vibex_error)?;
        Ok((readiness, provider.capabilities(), Some(binding.repo)))
    }

    pub async fn get_branch_status(
        &self,
        workspace_id: &WorkspaceId,
        branch_override: Option<String>,
    ) -> VibexResult<BranchForgeStatus> {
        let (ws_path, is_worktree) = {
            let conn = open_database(&self.inner.db_path)?;
            let (_, ws) = WorkspaceRepository::get(&conn, workspace_id)?.ok_or_else(|| {
                VibexError::storage(
                    "workspace_not_found",
                    format!("workspace '{}' not found", workspace_id.as_str()),
                )
            })?;
            let is_wt = ws.mode == vibex_core::WorkspaceMode::VibexWorktree;
            (PathBuf::from(ws.root_path), is_wt)
        };

        let branch = match branch_override.filter(|b| !b.trim().is_empty()) {
            Some(b) => b,
            None => self
                .detect_current_branch(&ws_path)
                .await
                .unwrap_or_default(),
        };

        let (readiness, capabilities, maybe_repo) = self.probe_readiness(workspace_id).await?;
        let Some(repo) = maybe_repo else {
            return Ok(BranchForgeStatus {
                workspace_id: workspace_id.clone(),
                branch,
                lifecycle: BranchForgeLifecycle::NotReady,
                repo: None,
                capabilities: Some(capabilities),
                readiness: Some(readiness),
                active_pr: None,
                open_pr_count: 0,
                cleanup_offer: None,
                stale: false,
                rate_limit_reset_at_ms: None,
            });
        };

        if !readiness.is_ready() {
            return Ok(BranchForgeStatus {
                workspace_id: workspace_id.clone(),
                branch,
                lifecycle: BranchForgeLifecycle::NotReady,
                repo: Some(repo),
                capabilities: Some(capabilities),
                readiness: Some(readiness),
                active_pr: None,
                open_pr_count: 0,
                cleanup_offer: None,
                stale: false,
                rate_limit_reset_at_ms: None,
            });
        }

        let is_default_branch = matches!(branch.as_str(), "main" | "master" | "trunk" | "");
        let ctx = self.call_context_for_workspace(workspace_id).await;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;

        let mut stale = false;
        let mut rate_limit_reset_at_ms = self
            .inner
            .breaker
            .active_reset_at_ms(&repo.host, ctx.account_login.as_deref());

        let active_pr = if is_default_branch {
            None
        } else if let Some(cr) = provider.change_requests() {
            let cache_key = format!("branch:{branch}");
            match cr.get_change_request_for_branch(&repo, &branch, &ctx).await {
                Ok(pr) => {
                    if let Ok(json) = serde_json::to_string(&pr)
                        && let Ok(conn) = open_database(&self.inner.db_path)
                    {
                        let _ = ForgeRepository::put_snapshot(
                            &conn,
                            &repo.repo_key(),
                            "branch_pr",
                            &cache_key,
                            &json,
                            BRANCH_CACHE_TTL_MS,
                        );
                    }
                    pr
                }
                Err(ForgeError::RateLimited { reset_at_ms, .. }) => {
                    rate_limit_reset_at_ms = reset_at_ms;
                    stale = true;
                    self.load_cached::<Option<ChangeRequestSummary>>(
                        &repo.repo_key(),
                        "branch_pr",
                        &cache_key,
                    )
                    .flatten()
                }
                Err(_) => {
                    stale = true;
                    self.load_cached::<Option<ChangeRequestSummary>>(
                        &repo.repo_key(),
                        "branch_pr",
                        &cache_key,
                    )
                    .flatten()
                }
            }
        } else {
            None
        };

        let mut cleanup_offer = None;
        let lifecycle = if is_default_branch {
            BranchForgeLifecycle::DefaultBranch
        } else if let Some(pr) = active_pr.as_ref() {
            match pr.state {
                ChangeRequestState::Merged => {
                    if is_worktree && let Ok(conn) = open_database(&self.inner.db_path) {
                        cleanup_offer = ForgeRepository::ensure_cleanup_offer(
                            &conn,
                            &repo.repo_key(),
                            pr.number,
                            &ws_path.to_string_lossy(),
                        )
                        .ok();
                    }
                    BranchForgeLifecycle::Merged
                }
                ChangeRequestState::Closed => BranchForgeLifecycle::NoPr,
                ChangeRequestState::Open | ChangeRequestState::Draft => match pr.check_rollup {
                    CheckRollupState::Failing => BranchForgeLifecycle::OpenFailing,
                    CheckRollupState::Pending => BranchForgeLifecycle::OpenPending,
                    CheckRollupState::Passing | CheckRollupState::None => {
                        let approved = pr
                            .review_decision
                            .as_deref()
                            .is_none_or(|d| d.eq_ignore_ascii_case("APPROVED"));
                        let mergeable = pr
                            .mergeable
                            .as_deref()
                            .is_none_or(|m| !m.eq_ignore_ascii_case("CONFLICTING"));
                        if pr.state == ChangeRequestState::Open && approved && mergeable {
                            BranchForgeLifecycle::ReadyToMerge
                        } else {
                            BranchForgeLifecycle::OpenPending
                        }
                    }
                    CheckRollupState::Cancelled => BranchForgeLifecycle::OpenFailing,
                },
            }
        } else {
            BranchForgeLifecycle::NoPr
        };

        Ok(BranchForgeStatus {
            workspace_id: workspace_id.clone(),
            branch,
            lifecycle,
            repo: Some(repo),
            capabilities: Some(capabilities),
            readiness: Some(readiness),
            active_pr,
            open_pr_count: 0,
            cleanup_offer,
            stale,
            rate_limit_reset_at_ms,
        })
    }

    // -----------------------------------------------------------------------
    // Read APIs with SWR Snapshot Cache & Link / Attribution Enrichment
    // -----------------------------------------------------------------------

    pub async fn list_change_requests(
        &self,
        query: ChangeRequestListQuery,
    ) -> VibexResult<ChangeRequestPage> {
        let (repo, ctx) = self
            .resolve_repo_and_ctx(query.workspace_id.as_ref(), query.repo.clone())
            .await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let cr = provider
            .change_requests()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "PRs not supported"))?;

        let cache_key = format!(
            "list:{:?}:{:?}:{}:{:?}:{:?}",
            query.state, query.author, query.review_requested, query.search, query.cursor
        );

        let mut page = match cr.list_change_requests(&repo, &query, &ctx).await {
            Ok(p) => {
                if let Ok(json) = serde_json::to_string(&p)
                    && let Ok(conn) = open_database(&self.inner.db_path)
                {
                    let _ = ForgeRepository::put_snapshot(
                        &conn,
                        &repo.repo_key(),
                        "pr_list",
                        &cache_key,
                        &json,
                        LIST_CACHE_TTL_MS,
                    );
                }
                p
            }
            Err(ForgeError::RateLimited { reset_at_ms, .. }) => {
                if let Some(mut cached) =
                    self.load_cached::<ChangeRequestPage>(&repo.repo_key(), "pr_list", &cache_key)
                {
                    cached.stale = true;
                    cached.rate_limit_reset_at_ms = reset_at_ms;
                    cached
                } else {
                    return Err(ForgeError::RateLimited {
                        host: repo.host,
                        reset_at_ms,
                        detail: "rate limited with no cached snapshot".to_string(),
                    }
                    .into_vibex_error());
                }
            }
            Err(err) => {
                if let Some(mut cached) =
                    self.load_cached::<ChangeRequestPage>(&repo.repo_key(), "pr_list", &cache_key)
                {
                    cached.stale = true;
                    cached
                } else {
                    return Err(err.into_vibex_error());
                }
            }
        };

        if let Ok(conn) = open_database(&self.inner.db_path) {
            for item in &mut page.items {
                if let Ok(links) = ForgeRepository::list_links_for_entity(
                    &conn,
                    &item.repo.repo_key(),
                    ForgeEntityKind::Pr,
                    item.number,
                ) {
                    item.linked_session_ids = links
                        .into_iter()
                        .map(|l| l.session_id.as_str().to_string())
                        .collect();
                }
            }
        }
        Ok(page)
    }

    pub async fn get_change_request_detail(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        number: u64,
    ) -> VibexResult<ChangeRequestDetail> {
        let (repo, ctx) = self.resolve_repo_and_ctx(workspace_id, repo).await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let cr = provider
            .change_requests()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "PRs not supported"))?;

        let cache_key = format!("pr:{number}");
        let mut detail = match cr.get_change_request_detail(&repo, number, &ctx).await {
            Ok(d) => {
                if let Ok(json) = serde_json::to_string(&d)
                    && let Ok(conn) = open_database(&self.inner.db_path)
                {
                    let _ = ForgeRepository::put_snapshot(
                        &conn,
                        &repo.repo_key(),
                        "pr_detail",
                        &cache_key,
                        &json,
                        DETAIL_CACHE_TTL_MS,
                    );
                }
                d
            }
            Err(err) => self
                .load_cached::<ChangeRequestDetail>(&repo.repo_key(), "pr_detail", &cache_key)
                .ok_or_else(|| err.into_vibex_error())?,
        };

        if let Ok(conn) = open_database(&self.inner.db_path) {
            if let Ok(links) = ForgeRepository::list_links_for_entity(
                &conn,
                &repo.repo_key(),
                ForgeEntityKind::Pr,
                number,
            ) {
                detail.summary.linked_session_ids = links
                    .into_iter()
                    .map(|l| l.session_id.as_str().to_string())
                    .collect();
            }
            if let Ok(usage) = ForgeRepository::rollup_usage_for_entity(
                &conn,
                &repo.repo_key(),
                ForgeEntityKind::Pr,
                number,
            ) && usage.linked_session_count > 0
            {
                detail.usage_attribution = Some(usage);
            }
        }
        Ok(detail)
    }

    pub async fn get_change_request_diff(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        number: u64,
        head_sha: Option<String>,
    ) -> VibexResult<Vec<ForgeDiffFile>> {
        let (repo, ctx) = self.resolve_repo_and_ctx(workspace_id, repo).await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let cr = provider
            .change_requests()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "PRs not supported"))?;
        let mut files = cr
            .get_change_request_diff(&repo, number, &ctx)
            .await
            .map_err(ForgeError::into_vibex_error)?;

        if let Some(sha) = head_sha.as_deref().filter(|s| !s.is_empty())
            && let Ok(conn) = open_database(&self.inner.db_path)
            && let Ok(viewed_list) =
                ForgeRepository::list_viewed_files(&conn, &repo.repo_key(), number, sha)
        {
            let viewed: HashSet<String> = viewed_list.into_iter().collect();
            for f in &mut files {
                f.viewed = viewed.contains(&f.path);
            }
        }
        Ok(files)
    }

    pub async fn list_issues(&self, query: IssueListQuery) -> VibexResult<IssuePage> {
        let (repo, ctx) = self
            .resolve_repo_and_ctx(query.workspace_id.as_ref(), query.repo.clone())
            .await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let issue_provider = provider
            .issues()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "Issues not supported"))?;

        let cache_key = format!(
            "issues:{:?}:{:?}:{:?}:{:?}:{:?}",
            query.state, query.assignee, query.label, query.search, query.cursor
        );

        let mut page = match issue_provider.list_issues(&repo, &query, &ctx).await {
            Ok(p) => {
                if let Ok(json) = serde_json::to_string(&p)
                    && let Ok(conn) = open_database(&self.inner.db_path)
                {
                    let _ = ForgeRepository::put_snapshot(
                        &conn,
                        &repo.repo_key(),
                        "issue_list",
                        &cache_key,
                        &json,
                        LIST_CACHE_TTL_MS,
                    );
                }
                p
            }
            Err(err) => {
                if let Some(mut cached) =
                    self.load_cached::<IssuePage>(&repo.repo_key(), "issue_list", &cache_key)
                {
                    cached.stale = true;
                    cached
                } else {
                    return Err(err.into_vibex_error());
                }
            }
        };

        if let Ok(conn) = open_database(&self.inner.db_path) {
            for item in &mut page.items {
                if let Ok(links) = ForgeRepository::list_links_for_entity(
                    &conn,
                    &item.repo.repo_key(),
                    ForgeEntityKind::Issue,
                    item.number,
                ) {
                    item.linked_session_ids = links
                        .into_iter()
                        .map(|l| l.session_id.as_str().to_string())
                        .collect();
                }
            }
        }
        Ok(page)
    }

    pub async fn get_issue_detail(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        number: u64,
    ) -> VibexResult<ForgeIssueDetail> {
        let (repo, ctx) = self.resolve_repo_and_ctx(workspace_id, repo).await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let issue_provider = provider
            .issues()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "Issues not supported"))?;
        let mut detail = issue_provider
            .get_issue_detail(&repo, number, &ctx)
            .await
            .map_err(ForgeError::into_vibex_error)?;

        if let Ok(conn) = open_database(&self.inner.db_path) {
            if let Ok(links) = ForgeRepository::list_links_for_entity(
                &conn,
                &repo.repo_key(),
                ForgeEntityKind::Issue,
                number,
            ) {
                detail.summary.linked_session_ids = links
                    .into_iter()
                    .map(|l| l.session_id.as_str().to_string())
                    .collect();
            }
            if let Ok(usage) = ForgeRepository::rollup_usage_for_entity(
                &conn,
                &repo.repo_key(),
                ForgeEntityKind::Issue,
                number,
            ) && usage.linked_session_count > 0
            {
                detail.usage_attribution = Some(usage);
            }
        }
        Ok(detail)
    }

    pub async fn list_ci_runs(&self, query: CiRunListQuery) -> VibexResult<CiRunPage> {
        let (repo, ctx) = self
            .resolve_repo_and_ctx(query.workspace_id.as_ref(), query.repo.clone())
            .await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let ci = provider
            .ci_runs()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "CI runs not supported"))?;
        ci.list_ci_runs(&repo, &query, &ctx)
            .await
            .map_err(ForgeError::into_vibex_error)
    }

    pub async fn get_failed_log_tail(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        run_id: u64,
        max_bytes: usize,
    ) -> VibexResult<RedactedLogTail> {
        let (repo, ctx) = self.resolve_repo_and_ctx(workspace_id, repo).await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let ci = provider
            .ci_runs()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "CI logs not supported"))?;
        ci.get_failed_log_tail(&repo, run_id, max_bytes, &ctx)
            .await
            .map_err(ForgeError::into_vibex_error)
    }

    pub async fn list_releases(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        limit: u32,
    ) -> VibexResult<Vec<ForgeReleaseSummary>> {
        let (repo, ctx) = self.resolve_repo_and_ctx(workspace_id, repo).await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let rel = provider
            .releases()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "Releases not supported"))?;
        rel.list_releases(&repo, limit, &ctx)
            .await
            .map_err(ForgeError::into_vibex_error)
    }

    // -----------------------------------------------------------------------
    // Ledger-Backed Idempotent Write APIs
    // -----------------------------------------------------------------------

    pub async fn create_change_request(
        &self,
        idempotency_key: &str,
        input: CreateChangeRequestInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let ws_id = input.workspace_id.clone();
        let session_id = input.session_id.clone();
        let ctx_base = self.call_context_for_workspace(&ws_id).await;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let cr = provider
            .change_requests()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "PRs not supported"))?;

        let receipt = self
            .execute_ledger_write(
                idempotency_key,
                "create_pr",
                &repo,
                None,
                None,
                ForgeEntityKind::Pr,
                &ctx_base,
                |ctx| {
                    let input_ref = &input;
                    Box::pin(async move { cr.create_change_request(input_ref, &ctx).await })
                },
            )
            .await?;

        if let (Some(sid), Some(pr_num)) = (session_id, receipt.entity_number)
            && let Ok(conn) = open_database(&self.inner.db_path)
        {
            let _ = ForgeRepository::upsert_session_link(
                &conn,
                &sid,
                &repo.repo_key(),
                ForgeEntityKind::Pr,
                pr_num,
                ForgeLinkStrength::Strong,
                ForgeLinkSource::CreatedByVibex,
            );
        }
        Ok(receipt)
    }

    pub async fn submit_review(
        &self,
        idempotency_key: &str,
        mut input: SubmitReviewInput,
    ) -> VibexResult<ForgeActionReceipt> {
        if input.include_local_drafts
            && let Ok(conn) = open_database(&self.inner.db_path)
            && let Ok(drafts) =
                ForgeRepository::list_review_drafts(&conn, &input.repo.repo_key(), input.pr_number)
            && !drafts.is_empty()
        {
            let mut appendix = String::new();
            for d in &drafts {
                let loc = match d.line_number {
                    Some(l) => format!("{}:{l}", d.file_path),
                    None => d.file_path.clone(),
                };
                appendix.push_str(&format!("\n- **`{loc}`**: {}", d.body.trim()));
            }
            if input.body.trim().is_empty() {
                input.body = format!("Review comments:{appendix}");
            } else {
                input.body = format!("{}\n\nReview comments:{appendix}", input.body.trim_end());
            }
        }

        let repo = input.repo.clone();
        let pr_number = input.pr_number;
        let include_drafts = input.include_local_drafts;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let cr = provider
            .change_requests()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "PRs not supported"))?;

        let receipt = self
            .execute_ledger_write(
                idempotency_key,
                "submit_review",
                &repo,
                Some(pr_number),
                None,
                ForgeEntityKind::Pr,
                &ForgeCallContext::default(),
                |ctx| {
                    let input_ref = &input;
                    Box::pin(async move { cr.submit_review(input_ref, &ctx).await })
                },
            )
            .await?;

        if include_drafts
            && receipt.state == ForgeActionState::Committed
            && let Ok(conn) = open_database(&self.inner.db_path)
        {
            let _ = ForgeRepository::clear_review_drafts(&conn, &repo.repo_key(), pr_number);
        }
        Ok(receipt)
    }

    pub async fn merge_change_request(
        &self,
        idempotency_key: &str,
        input: MergeChangeRequestInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let pr_number = input.pr_number;
        let sha = input.expected_head_sha.clone();
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let cr = provider
            .change_requests()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "PRs not supported"))?;

        self.execute_ledger_write(
            idempotency_key,
            "merge_pr",
            &repo,
            Some(pr_number),
            Some(sha.as_str()),
            ForgeEntityKind::Pr,
            &ForgeCallContext::default(),
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { cr.merge_change_request(input_ref, &ctx).await })
            },
        )
        .await
    }

    pub async fn post_comment(
        &self,
        idempotency_key: &str,
        input: PostCommentInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let kind = input.entity_kind;
        let number = input.entity_number;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let cr = provider
            .change_requests()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "Comments not supported"))?;

        self.execute_ledger_write(
            idempotency_key,
            "post_comment",
            &repo,
            Some(number),
            None,
            kind,
            &ForgeCallContext::default(),
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { cr.post_comment(input_ref, &ctx).await })
            },
        )
        .await
    }

    pub async fn create_issue(
        &self,
        idempotency_key: &str,
        input: CreateIssueInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let session_id = input.session_id.clone();
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let issue_provider = provider
            .issues()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "Issues not supported"))?;

        let receipt = self
            .execute_ledger_write(
                idempotency_key,
                "create_issue",
                &repo,
                None,
                None,
                ForgeEntityKind::Issue,
                &ForgeCallContext::default(),
                |ctx| {
                    let input_ref = &input;
                    Box::pin(async move { issue_provider.create_issue(input_ref, &ctx).await })
                },
            )
            .await?;

        if let (Some(sid), Some(issue_num)) = (session_id, receipt.entity_number)
            && let Ok(conn) = open_database(&self.inner.db_path)
        {
            let _ = ForgeRepository::upsert_session_link(
                &conn,
                &sid,
                &repo.repo_key(),
                ForgeEntityKind::Issue,
                issue_num,
                ForgeLinkStrength::Strong,
                ForgeLinkSource::CreatedByVibex,
            );
        }
        Ok(receipt)
    }

    pub async fn rerun_ci(
        &self,
        idempotency_key: &str,
        input: RerunCiInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let run_id = input.run_id;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let ci = provider
            .ci_runs()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "CI rerun not supported"))?;

        self.execute_ledger_write(
            idempotency_key,
            "rerun_ci",
            &repo,
            Some(run_id),
            None,
            ForgeEntityKind::Pr,
            &ForgeCallContext::default(),
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { ci.rerun_ci(input_ref, &ctx).await })
            },
        )
        .await
    }

    // -----------------------------------------------------------------------
    // Local Review Drafts, Viewed Files, Session Links & Cleanup Offers
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn add_review_draft(
        &self,
        repo_key: &str,
        pr_number: u64,
        head_sha: &str,
        file_path: &str,
        line_number: Option<u32>,
        side: Option<&str>,
        body: &str,
    ) -> VibexResult<ForgeReviewDraft> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeRepository::add_review_draft(
            &conn,
            repo_key,
            pr_number,
            head_sha,
            file_path,
            line_number,
            side,
            body,
        )
    }

    pub fn list_review_drafts(
        &self,
        repo_key: &str,
        pr_number: u64,
    ) -> VibexResult<Vec<ForgeReviewDraft>> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeRepository::list_review_drafts(&conn, repo_key, pr_number)
    }

    pub fn delete_review_draft(&self, draft_id: &str) -> VibexResult<bool> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeRepository::delete_review_draft(&conn, draft_id)
    }

    pub fn set_file_viewed(
        &self,
        repo_key: &str,
        pr_number: u64,
        head_sha: &str,
        file_path: &str,
        viewed: bool,
    ) -> VibexResult<()> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeRepository::set_file_viewed(&conn, repo_key, pr_number, head_sha, file_path, viewed)
    }

    pub fn link_session(&self, input: LinkSessionForgeInput) -> VibexResult<SessionForgeLink> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeRepository::upsert_session_link(
            &conn,
            &input.session_id,
            &input.repo_key,
            input.entity_kind,
            input.entity_number,
            input.strength,
            input.source,
        )
    }

    pub fn list_session_links(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<Vec<SessionForgeLink>> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeRepository::list_links_for_session(&conn, session_id, false)
    }

    pub fn dismiss_session_link(&self, link_id: &str) -> VibexResult<bool> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeRepository::dismiss_session_link(&conn, link_id)
    }

    /// Scans human prose from a session transcript for `#123` or PR/Issue URLs,
    /// stripping fenced code blocks and inline code spans first so tool logs and
    /// code snippets never pollute session links.
    pub fn scan_prose_for_suggested_links(
        &self,
        session_id: &VibexSessionId,
        repo_key: &str,
        prose: &str,
    ) -> VibexResult<Vec<SessionForgeLink>> {
        let cleaned = strip_code_segments(prose);
        let refs = extract_forge_references(&cleaned);
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        let conn = open_database(&self.inner.db_path)?;
        let mut created = Vec::new();
        for (kind, number) in refs {
            let link = ForgeRepository::upsert_session_link(
                &conn,
                session_id,
                repo_key,
                kind,
                number,
                ForgeLinkStrength::Suggested,
                ForgeLinkSource::TranscriptScan,
            )?;
            if link.dismissed_at_ms.is_none() {
                created.push(link);
            }
        }
        Ok(created)
    }

    pub fn list_pending_cleanup_offers(&self) -> VibexResult<Vec<MergeCleanupOffer>> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeRepository::list_pending_cleanup_offers(&conn)
    }

    pub fn decide_cleanup_offer(
        &self,
        input: MergeCleanupDecisionInput,
    ) -> VibexResult<MergeCleanupOffer> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeRepository::decide_cleanup_offer(
            &conn,
            &input.repo_key,
            input.pr_number,
            &input.worktree_path,
            input.decision,
            input.client_id.as_deref(),
        )
    }

    // -----------------------------------------------------------------------
    // Bot Integration: Dispatch Issue to Bot & Extended Close Guard
    // -----------------------------------------------------------------------

    /// Hands off a Forge Issue to a Vibex Bot, reusing an existing open `BotItem`
    /// if the same `(repo, issue_number)` is already tracked, or creating one with
    /// a durable `BotIssueRef`.
    pub async fn dispatch_issue_to_bot(
        &self,
        input: DispatchIssueToBotInput,
    ) -> VibexResult<DispatchedBotItemSummary> {
        let detail = self
            .get_issue_detail(
                Some(&input.workspace_id),
                Some(input.repo.clone()),
                input.issue_number,
            )
            .await
            .ok();

        let title = detail
            .as_ref()
            .map(|d| format!("#{} {}", d.summary.number, d.summary.title))
            .unwrap_or_else(|| {
                format!("Issue #{} ({})", input.issue_number, input.repo.full_name())
            });
        let url = detail
            .as_ref()
            .map(|d| d.summary.html_url.clone())
            .unwrap_or_else(|| {
                format!(
                    "https://{}/{}/issues/{}",
                    input.repo.host,
                    input.repo.full_name(),
                    input.issue_number
                )
            });

        let mut conn = open_database(&self.inner.db_path)?;
        let target_bot = match input.bot_id.as_deref() {
            Some(id) => {
                let parsed = BotId::parse(id)?;
                BotRepository::get(&conn, &parsed)?
            }
            None => BotRepository::list(&conn, false)?.into_iter().next(),
        }
        .ok_or_else(|| {
            VibexError::storage(
                "bot_not_found",
                "no active Vibex Bot available for issue handoff",
            )
        })?;

        if let Some(existing) = BotItemRepository::find_open_by_issue(
            &conn,
            &target_bot.id,
            &input.repo.full_name(),
            input.issue_number,
        )? {
            return Ok(DispatchedBotItemSummary {
                item_id: existing.id,
                bot_id: existing.bot_id.as_str().to_string(),
                number: existing.number,
                title: existing.title,
                status: existing.status,
                reused_existing: true,
            });
        }

        let issue_ref = BotIssueRef {
            repo: input.repo.full_name(),
            number: input.issue_number,
            url: Some(url),
            state: detail.as_ref().map(|d| d.summary.state.clone()),
        };
        let summary = input
            .instruction
            .filter(|s| !s.trim().is_empty())
            .or_else(|| detail.as_ref().map(|d| truncate_summary(&d.body, 280)));

        let created = BotItemRepository::create_with_issues(
            &mut conn,
            &target_bot.id,
            title,
            summary,
            BotItemStatus::Planned,
            target_bot.home_session_id.clone(),
            Vec::new(),
            Vec::new(),
            vec![issue_ref],
            None,
        )?;

        Ok(DispatchedBotItemSummary {
            item_id: created.id,
            bot_id: created.bot_id.as_str().to_string(),
            number: created.number,
            title: created.title,
            status: created.status,
            reused_existing: false,
        })
    }

    /// Evaluates the extended Close Guard for a `BotItem`: an item with linked PRs
    /// or Issues can only auto-close when every linked PR is `merged` and every
    /// linked Issue is `closed`.
    pub fn close_guard_allows_done(item: &BotItem) -> bool {
        let all_prs_merged = item.linked_pr_refs.iter().all(|pr| {
            pr.state
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case("merged"))
        });
        let all_issues_closed = item.linked_issue_refs.iter().all(|issue| {
            issue
                .state
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case("closed"))
        });
        all_prs_merged && all_issues_closed
    }

    /// Converts a live `ChangeRequestSummary` snapshot into a `BotPrWatchSignal`
    /// consumed by `vibex_bot::evaluate_pr_watch_signal`.
    pub fn build_pr_watch_signal(
        pr: &ChangeRequestSummary,
        ci_failures_tail: Option<String>,
    ) -> Option<BotPrWatchSignal> {
        let summary =
            ci_failures_tail.unwrap_or_else(|| format!("PR #{}: {}", pr.number, pr.title));
        match pr.state {
            ChangeRequestState::Merged => Some(BotPrWatchSignal::Merged),
            ChangeRequestState::Closed => Some(BotPrWatchSignal::Closed),
            ChangeRequestState::Open | ChangeRequestState::Draft => {
                if pr.check_rollup == CheckRollupState::Failing {
                    Some(BotPrWatchSignal::CiFailed { summary })
                } else if pr
                    .mergeable
                    .as_deref()
                    .is_some_and(|m| m.eq_ignore_ascii_case("CONFLICTING"))
                {
                    Some(BotPrWatchSignal::MergeConflict { summary })
                } else if pr
                    .review_decision
                    .as_deref()
                    .is_some_and(|r| r.eq_ignore_ascii_case("CHANGES_REQUESTED"))
                {
                    Some(BotPrWatchSignal::ReviewComment {
                        author_login: pr.author_login.clone(),
                        body: summary,
                    })
                } else if pr.check_rollup == CheckRollupState::Passing
                    && pr
                        .review_decision
                        .as_deref()
                        .is_some_and(|r| r.eq_ignore_ascii_case("APPROVED"))
                {
                    Some(BotPrWatchSignal::CiPassed)
                } else {
                    None
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Internal Helpers
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    async fn execute_ledger_write<'a, F>(
        &self,
        idempotency_key: &str,
        action_kind: &str,
        repo: &ForgeRepoRef,
        entity_number: Option<u64>,
        expected_head_sha: Option<&str>,
        entity_kind: ForgeEntityKind,
        ctx_base: &ForgeCallContext,
        exec: F,
    ) -> VibexResult<ForgeActionReceipt>
    where
        F: FnOnce(
            ForgeCallContext,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<RemoteWriteOutcome, ForgeError>>
                    + Send
                    + 'a,
            >,
        >,
    {
        let op_marker = build_op_marker(idempotency_key);
        let claim = {
            let mut conn = open_database(&self.inner.db_path)?;
            ForgeRepository::claim_action_prepared(
                &mut conn,
                idempotency_key,
                action_kind,
                &repo.repo_key(),
                entity_number,
                expected_head_sha,
                &op_marker,
            )?
        };

        match claim {
            ForgeActionClaimOutcome::AlreadyCommitted(entry) => {
                let html_url = entry
                    .remote_ref_json
                    .as_deref()
                    .and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok())
                    .and_then(|v| v["htmlUrl"].as_str().map(String::from));
                return Ok(ForgeActionReceipt {
                    idempotency_key: entry.idempotency_key,
                    state: ForgeActionState::Committed,
                    replayed: true,
                    entity_number: entry.entity_number,
                    html_url,
                    message: Some("Replayed committed forge operation".to_string()),
                });
            }
            ForgeActionClaimOutcome::InFlight(_) => {
                return Err(VibexError::conflict(
                    "forge_action_in_flight",
                    "an identical forge write operation is already in progress",
                ));
            }
            ForgeActionClaimOutcome::NeedsReconcile(entry) => {
                if let Ok(provider) = self.inner.registry.get(repo.kind)
                    && let Some(cr) = provider.change_requests()
                    && let Ok(Some(reconciled)) = cr
                        .reconcile_marker(
                            repo,
                            entity_kind,
                            entry.entity_number,
                            &entry.op_marker,
                            ctx_base,
                        )
                        .await
                {
                    let ref_json =
                        serde_json::json!({ "htmlUrl": reconciled.html_url }).to_string();
                    let conn = open_database(&self.inner.db_path)?;
                    ForgeRepository::mark_action_committed(
                        &conn,
                        idempotency_key,
                        reconciled.entity_number,
                        Some(&ref_json),
                    )?;
                    return Ok(ForgeActionReceipt {
                        idempotency_key: idempotency_key.to_string(),
                        state: ForgeActionState::Committed,
                        replayed: true,
                        entity_number: reconciled.entity_number,
                        html_url: reconciled.html_url,
                        message: reconciled.message,
                    });
                }
                return Err(VibexError::conflict(
                    "forge_action_unknown_outcome",
                    "previous attempt had an unknown outcome; verify remote state before retrying",
                ));
            }
            ForgeActionClaimOutcome::Claimed(_) => {}
        }

        {
            let conn = open_database(&self.inner.db_path)?;
            ForgeRepository::mark_action_attempted(&conn, idempotency_key)?;
        }

        let mut call_ctx = ctx_base.clone();
        call_ctx.op_marker = Some(op_marker);

        match exec(call_ctx).await {
            Ok(outcome) => {
                let ref_json = serde_json::json!({ "htmlUrl": outcome.html_url }).to_string();
                let conn = open_database(&self.inner.db_path)?;
                ForgeRepository::mark_action_committed(
                    &conn,
                    idempotency_key,
                    outcome.entity_number,
                    Some(&ref_json),
                )?;
                Ok(ForgeActionReceipt {
                    idempotency_key: idempotency_key.to_string(),
                    state: ForgeActionState::Committed,
                    replayed: false,
                    entity_number: outcome.entity_number,
                    html_url: outcome.html_url,
                    message: outcome.message,
                })
            }
            Err(err) => {
                let conn = open_database(&self.inner.db_path)?;
                let msg = err.to_string();
                if err.is_definitely_not_executed() {
                    let _ = ForgeRepository::mark_action_not_executed(&conn, idempotency_key, &msg);
                } else {
                    let _ = ForgeRepository::mark_action_unknown(&conn, idempotency_key, &msg);
                }
                Err(err.into_vibex_error())
            }
        }
    }

    async fn resolve_repo_and_ctx(
        &self,
        workspace_id: Option<&WorkspaceId>,
        explicit_repo: Option<ForgeRepoRef>,
    ) -> VibexResult<(ForgeRepoRef, ForgeCallContext)> {
        if let Some(ws_id) = workspace_id {
            let binding = self.resolve_workspace_binding(ws_id).await?;
            let repo = explicit_repo.unwrap_or(binding.repo);
            let ctx = ForgeCallContext {
                account_login: binding.account_login,
                op_marker: None,
            };
            return Ok((repo, ctx));
        }
        let repo = explicit_repo.ok_or_else(|| {
            VibexError::validation(
                "forge_repo_required",
                "either workspace_id or explicit repo reference must be provided",
            )
        })?;
        Ok((repo, ForgeCallContext::default()))
    }

    async fn call_context_for_workspace(&self, workspace_id: &WorkspaceId) -> ForgeCallContext {
        if let Ok(conn) = open_database(&self.inner.db_path)
            && let Ok(Some(binding)) = ForgeRepository::get_workspace_binding(&conn, workspace_id)
        {
            return ForgeCallContext {
                account_login: binding.account_login,
                op_marker: None,
            };
        }
        ForgeCallContext::default()
    }

    async fn detect_current_branch(&self, ws_path: &PathBuf) -> Option<String> {
        let out = self
            .inner
            .runner
            .run(
                CliRequest::new(
                    "git",
                    vec!["rev-parse".into(), "--abbrev-ref".into(), "HEAD".into()],
                )
                .with_cwd(ws_path)
                .with_timeout_ms(3_000),
            )
            .await
            .ok()?;
        if out.success() {
            let b = out.stdout.trim();
            if !b.is_empty() && b != "HEAD" {
                return Some(b.to_string());
            }
        }
        None
    }

    fn load_cached<T: serde::de::DeserializeOwned>(
        &self,
        repo_key: &str,
        entity_kind: &str,
        entity_key: &str,
    ) -> Option<T> {
        let conn = open_database(&self.inner.db_path).ok()?;
        let snap =
            ForgeRepository::get_snapshot(&conn, repo_key, entity_kind, entity_key).ok()??;
        serde_json::from_str(&snap.payload_json).ok()
    }
}

/// Strips Markdown fenced code blocks (` ```...``` `) and inline code spans (`` `...` ``)
/// before scanning session prose for Forge references.
fn strip_code_segments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut in_fence = false;
    let mut in_inline = false;

    while i < bytes.len() {
        if !in_inline && bytes[i..].starts_with(b"```") {
            in_fence = !in_fence;
            out.push(' ');
            i += 3;
            continue;
        }
        if !in_fence && bytes[i] == b'`' {
            in_inline = !in_inline;
            out.push(' ');
            i += 1;
            continue;
        }
        if !in_fence && !in_inline {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        } else {
            if bytes[i] == b'\n' && in_inline {
                in_inline = false;
                out.push('\n');
            }
            let ch = input[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }
    }
    out
}

fn extract_forge_references(cleaned: &str) -> Vec<(ForgeEntityKind, u64)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    // 1. Scan `/pull/<num>` and `/issues/<num>` URLs.
    for (needle, kind) in [
        ("/pull/", ForgeEntityKind::Pr),
        ("/issues/", ForgeEntityKind::Issue),
    ] {
        let mut rest = cleaned;
        while let Some(idx) = rest.find(needle) {
            let after = &rest[idx + needle.len()..];
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty()
                && digits.len() <= 9
                && let Ok(num) = digits.parse::<u64>()
                && seen.insert((kind, num))
            {
                out.push((kind, num));
            }
            rest = after;
        }
    }

    // 2. Scan bare `#<num>` tokens bounded by whitespace or `(` / `[`.
    let chars: Vec<char> = cleaned.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '#' {
            let prev_ok =
                i == 0 || chars[i - 1].is_whitespace() || matches!(chars[i - 1], '(' | '[');
            if prev_ok {
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    j += 1;
                }
                let len = j - (i + 1);
                let next_ok = j == chars.len() || !chars[j].is_ascii_alphanumeric();
                if (1..=7).contains(&len) && next_ok {
                    let digits: String = chars[i + 1..j].iter().collect();
                    if let Ok(num) = digits.parse::<u64>()
                        && !seen.contains(&(ForgeEntityKind::Pr, num))
                        && seen.insert((ForgeEntityKind::Issue, num))
                    {
                        out.push((ForgeEntityKind::Issue, num));
                    }
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }

    out
}

fn truncate_summary(body: &str, max_chars: usize) -> String {
    let trimmed = body.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    format!("{prefix}...")
}

#[async_trait::async_trait]
impl vibex_remote::RemoteForgeService for ForgeHandle {
    async fn execute_forge_action(
        &self,
        action: vibex_core::RemoteForgeAction,
        _sender_label: String,
    ) -> VibexResult<serde_json::Value> {
        use vibex_core::RemoteForgeAction as A;
        let encode = |res: Result<serde_json::Value, serde_json::Error>| {
            res.map_err(|err| VibexError::validation("forge_rpc_encode_failed", err.to_string()))
        };
        match action {
            A::ProbeReadiness { workspace_id } => encode(serde_json::to_value(
                self.probe_readiness(&workspace_id).await?,
            )),
            A::BindWorkspaceAccount {
                workspace_id,
                account_login,
            } => encode(serde_json::to_value(
                self.bind_workspace_account(&workspace_id, account_login)
                    .await?,
            )),
            A::DiscoverConventions {
                workspace_id,
                changed_paths,
            } => encode(serde_json::to_value(
                self.discover_conventions(&workspace_id, &changed_paths)
                    .await?,
            )),
            A::GetBranchStatus {
                workspace_id,
                branch_override,
            } => encode(serde_json::to_value(
                self.get_branch_status(&workspace_id, branch_override)
                    .await?,
            )),
            A::ListChangeRequests { query } => encode(serde_json::to_value(
                self.list_change_requests(query).await?,
            )),
            A::GetChangeRequestDetail {
                workspace_id,
                repo,
                number,
            } => encode(serde_json::to_value(
                self.get_change_request_detail(workspace_id.as_ref(), repo, number)
                    .await?,
            )),
            A::GetChangeRequestDiff {
                workspace_id,
                repo,
                number,
                head_sha,
            } => encode(serde_json::to_value(
                self.get_change_request_diff(workspace_id.as_ref(), repo, number, head_sha)
                    .await?,
            )),
            A::ListIssues { query } => encode(serde_json::to_value(self.list_issues(query).await?)),
            A::GetIssueDetail {
                workspace_id,
                repo,
                number,
            } => encode(serde_json::to_value(
                self.get_issue_detail(workspace_id.as_ref(), repo, number)
                    .await?,
            )),
            A::ListCiRuns { query } => {
                encode(serde_json::to_value(self.list_ci_runs(query).await?))
            }
            A::GetFailedLogTail {
                workspace_id,
                repo,
                run_id,
                max_bytes,
            } => encode(serde_json::to_value(
                self.get_failed_log_tail(workspace_id.as_ref(), repo, run_id, max_bytes)
                    .await?,
            )),
            A::ListReleases {
                workspace_id,
                repo,
                limit,
            } => encode(serde_json::to_value(
                self.list_releases(workspace_id.as_ref(), repo, limit)
                    .await?,
            )),
            A::CreateChangeRequest {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.create_change_request(&idempotency_key, input).await?,
            )),
            A::SubmitReview {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.submit_review(&idempotency_key, input).await?,
            )),
            A::MergeChangeRequest {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.merge_change_request(&idempotency_key, input).await?,
            )),
            A::PostComment {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.post_comment(&idempotency_key, input).await?,
            )),
            A::CreateIssue {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.create_issue(&idempotency_key, input).await?,
            )),
            A::RerunCi {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.rerun_ci(&idempotency_key, input).await?,
            )),
            A::AddReviewDraft {
                repo_key,
                pr_number,
                head_sha,
                file_path,
                line_number,
                side,
                body,
            } => encode(serde_json::to_value(self.add_review_draft(
                &repo_key,
                pr_number,
                &head_sha,
                &file_path,
                line_number,
                side.as_deref(),
                &body,
            )?)),
            A::ListReviewDrafts {
                repo_key,
                pr_number,
            } => encode(serde_json::to_value(
                self.list_review_drafts(&repo_key, pr_number)?,
            )),
            A::DeleteReviewDraft { draft_id } => {
                encode(serde_json::to_value(self.delete_review_draft(&draft_id)?))
            }
            A::SetFileViewed {
                repo_key,
                pr_number,
                head_sha,
                file_path,
                viewed,
            } => {
                self.set_file_viewed(&repo_key, pr_number, &head_sha, &file_path, viewed)?;
                Ok(serde_json::Value::Null)
            }
            A::LinkSession { input } => encode(serde_json::to_value(self.link_session(input)?)),
            A::ListSessionLinks { session_id } => {
                encode(serde_json::to_value(self.list_session_links(&session_id)?))
            }
            A::DismissSessionLink { link_id } => {
                encode(serde_json::to_value(self.dismiss_session_link(&link_id)?))
            }
            A::ListPendingCleanupOffers => {
                encode(serde_json::to_value(self.list_pending_cleanup_offers()?))
            }
            A::DecideCleanupOffer { input } => {
                encode(serde_json::to_value(self.decide_cleanup_offer(input)?))
            }
            A::DispatchIssueToBot { input } => encode(serde_json::to_value(
                self.dispatch_issue_to_bot(input).await?,
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_forge::MockCliRunner;

    #[test]
    fn prose_scanner_ignores_code_blocks_and_inline_code() {
        let prose = r#"
Let's fix #399 and check https://github.com/vibex-ai/vibex/pull/418.
```rust
// ignore #999 inside code fence
let url = "https://github.com/vibex-ai/vibex/issues/888";
```
Also ignore inline `#777` token.
"#;
        let cleaned = strip_code_segments(prose);
        let refs = extract_forge_references(&cleaned);
        assert!(refs.contains(&(ForgeEntityKind::Issue, 399)));
        assert!(refs.contains(&(ForgeEntityKind::Pr, 418)));
        assert!(
            !refs
                .iter()
                .any(|(_, n)| *n == 999 || *n == 888 || *n == 777)
        );
    }

    #[tokio::test]
    async fn ledger_write_replays_committed_result() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        {
            let mut conn = open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
        }

        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json(
            "comment",
            "https://github.com/vibex-ai/vibex/pull/418#issuecomment-1\n",
        );

        let forge =
            ForgeHandle::with_runner(db_path, mock.clone(), Arc::new(RateLimitBreaker::new()));
        let input = PostCommentInput {
            repo: ForgeRepoRef {
                kind: ForgeKind::GitHub,
                host: "github.com".to_string(),
                owner: "vibex-ai".to_string(),
                name: "vibex".to_string(),
                remote_name: "origin".to_string(),
            },
            entity_kind: ForgeEntityKind::Pr,
            entity_number: 418,
            body: "Ship it!".to_string(),
        };

        let first = forge
            .post_comment("comment-op-1", input.clone())
            .await
            .unwrap();
        assert!(!first.replayed);
        assert_eq!(first.state, ForgeActionState::Committed);

        // Second call with same idempotency key replays without running CLI again.
        let second = forge.post_comment("comment-op-1", input).await.unwrap();
        assert!(second.replayed);
        assert_eq!(second.state, ForgeActionState::Committed);
        assert_eq!(mock.recorded_requests().len(), 1);
    }
}
