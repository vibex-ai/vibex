//! Authoritative runtime service for Vibex Forge & Repository Hub (`ForgeHandle`).
//!
//! Coordinates Forge CLI providers (`vibex-forge`), SQLite persistence &
//! idempotency ledger (`vibex-db`), stale-while-revalidate caching, two-tier
//! session linking, AI usage attribution rollups, post-merge worktree cleanup
//! offers, and Bot Issue/PR orchestration.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use vibex_core::{
    AddForgeReactionInput, AddProjectDraftIssueInput, AiPrReviewOutcome, AutomationRuleMode,
    BindRepoStewardInput, BindRepoStewardOutcome, BotForgeRepoGrant, BotId, BotIssueRef, BotItem,
    BotItemStatus, BotPrWatchSignal, BotTodayForgeHighlights, BotTodayForgeItem,
    BranchForgeLifecycle, BranchForgeStatus, CancelCiRunInput, ChangeRequestDetail,
    ChangeRequestListQuery, ChangeRequestPage, ChangeRequestState, ChangeRequestSummary,
    CheckRollupState, CiRunListQuery, CiRunPage, CiTriageOutcome, CloseChangeRequestInput,
    CreateChangeRequestInput, CreateIssueInput, CreateReleaseDraftInput, DispatchIssueToBotInput,
    DispatchWorkflowInput, DispatchedBotItemSummary, DraftChangeRequestInput,
    DraftChangeRequestOutcome, EffectiveBotRepoAccess, ForgeActionReceipt, ForgeActionState,
    ForgeAutomationRun, ForgeCapabilities, ForgeCheckAnnotation, ForgeDiffFile, ForgeEntityKind,
    ForgeGitHubAppProfile, ForgeIssueDetail, ForgeKind, ForgeLedgerReconcileSummary,
    ForgeLinkSource, ForgeLinkStrength, ForgeProjectBoard, ForgeReactionTargetKind, ForgeReadiness,
    ForgeReleaseDetail, ForgeReleaseSummary, ForgeRepoAccessLevel, ForgeRepoConventions,
    ForgeRepoLabel, ForgeRepoRef, ForgeReviewDraft, ForgeStewardWorkflow, ForgeWorkflowDefinition,
    ForgeWorkspaceBinding, GitWorktreeCreateRequest, GitWorktreeDiscardRequest, IssueListQuery,
    IssuePage, LinkSessionForgeInput, MergeChangeRequestInput, MergeCleanupDecisionInput,
    MergeCleanupOffer, MergeCleanupStatus, PostCommentInput, PreviewPrInput, PreviewPrOutcome,
    ProviderSecretSetupState, RedactedLogTail, ReplyReviewThreadInput, RepoStewardBinding,
    RequestId, RerunCiInput, ResolveGitHubAppInstallationOutcome, ReviewStrictness,
    RunAiPrReviewInput, SaveForgeGitHubAppProfileInput, SaveForgeGitHubAppProfileOutcome,
    SessionForgeLink, SetBotRepoGrantInput, SetIssueStateInput, SetReviewThreadResolvedInput,
    StewardAuthIdentity, SubmitReviewInput, TeardownPrPreviewInput, TriageCiRunInput,
    UpdateForgeEntityInput, UpdateProjectItemStatusInput, VibexError, VibexResult, VibexSessionId,
    WorkspaceId, managed_worktree_name_slug, unix_timestamp_ms,
};
use vibex_db::{
    BotItemRepository, BotRepository, ForgeActionClaimOutcome, ForgeRepository,
    ForgeStewardRepository, WorkspaceRepository, open_database,
};
use vibex_forge::{
    CliRequest, CliRunner, ForgeCallContext, ForgeError, ForgeRegistry, GitHubAppClient,
    GitHubAppTokenCache, RateLimitBreaker, RemoteWriteOutcome, TokioCliRunner,
    build_default_registry, build_op_marker, decode_pem_rsa_key_pair, discover_repo_conventions,
    extract_op_marker, infer_forge_kind, normalize_forge_host, parse_git_remote_v,
    read_default_ssh_config, select_preferred_remote,
};

use crate::forge_review::ForgeAiCompleter;
use crate::worktree::{WorktreeCoordinator, WorktreeCreateContext};

const LIST_CACHE_TTL_MS: i64 = 30_000;
const DETAIL_CACHE_TTL_MS: i64 = 20_000;
const BRANCH_CACHE_TTL_MS: i64 = 15_000;
/// Ready CLI + auth probes rarely change; cache in-memory so every tab/filter
/// switch doesn't re-spawn `gh --version` and `gh auth status`.
const READINESS_READY_CACHE_TTL_MS: i64 = 180_000;
/// Commit-addressed PR diffs (`pr:{number}:{head_sha}`) are immutable for a
/// given commit SHA; cache persistently in SQLite for instant reopening.
const DIFF_CACHE_TTL_MS: i64 = 86_400_000;

type ReadinessCacheKey = (ForgeKind, String, Option<String>);

#[derive(Clone)]
struct CachedReadiness {
    readiness: ForgeReadiness,
    capabilities: ForgeCapabilities,
    expires_at_ms: i64,
}

/// Clonable handle mounted on `DesktopRuntime` and exposed to local/remote
/// backends, Bot orchestration, IM channels, and Operator MCP tools.
#[derive(Clone)]
pub struct ForgeHandle {
    inner: Arc<ForgeService>,
    /// When `true`, Forge calls resolve the repository Steward's configured
    /// automated identity (e.g. GitHub App `vibex-ai[bot]`) instead of the
    /// human user's personal `gh` CLI login.
    use_steward_identity: bool,
}

struct ForgeService {
    db_path: PathBuf,
    runner: Arc<dyn CliRunner>,
    breaker: Arc<RateLimitBreaker>,
    registry: ForgeRegistry,
    readiness_cache: Mutex<HashMap<ReadinessCacheKey, CachedReadiness>>,
    github_app_client: GitHubAppClient,
    github_app_cache: Arc<GitHubAppTokenCache>,
    ai_completer: OnceLock<Arc<dyn ForgeAiCompleter>>,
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
                readiness_cache: Mutex::new(HashMap::new()),
                github_app_client: GitHubAppClient::new(),
                github_app_cache: Arc::new(GitHubAppTokenCache::new()),
                ai_completer: OnceLock::new(),
            }),
            use_steward_identity: false,
        }
    }

    /// Returns a lightweight handle scoped to automated Repo Steward / Bot
    /// execution so calls authenticate via the repository's configured
    /// `StewardAuthIdentity` (e.g. GitHub App installation token) while manual
    /// human Repo Hub actions continue using the personal `gh` CLI account.
    pub fn for_steward(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
            use_steward_identity: true,
        }
    }

    /// Attaches the one-shot Helper AI completer used by M4 PR reviews and PR
    /// description drafting. Called once during `DesktopRuntime` assembly.
    pub fn attach_ai_completer(&self, completer: Arc<dyn ForgeAiCompleter>) {
        let _ = self.inner.ai_completer.set(completer);
    }

    pub(crate) fn ai_completer(&self) -> Option<Arc<dyn ForgeAiCompleter>> {
        self.inner.ai_completer.get().cloned()
    }

    pub(crate) fn cli_runner(&self) -> &Arc<dyn CliRunner> {
        &self.inner.runner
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
            if let Some(mut binding) = ForgeRepository::get_workspace_binding(&conn, workspace_id)?
            {
                let normalized_host = normalize_forge_host(&binding.repo.host);
                if normalized_host != binding.repo.host {
                    binding.repo.host = normalized_host;
                    binding.repo.kind = infer_forge_kind(&binding.repo.host);
                    binding.updated_at_ms = unix_timestamp_ms();
                    ForgeRepository::upsert_workspace_binding(&conn, &binding)?;
                }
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
        let previous_login = binding.account_login.clone();
        let normalized = account_login
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        {
            let conn = open_database(&self.inner.db_path)?;
            ForgeRepository::set_workspace_account_login(
                &conn,
                workspace_id,
                normalized.as_deref(),
            )?;
        }

        // Validate explicit non-null override against provider readiness; if
        // authentication fails, roll back to the previous persisted value (including NULL).
        if let Some(target_login) = normalized.as_deref() {
            let validation = async {
                let provider = self
                    .inner
                    .registry
                    .get(binding.repo.kind)
                    .map_err(ForgeError::into_vibex_error)?;
                let readiness = provider
                    .probe_readiness(&binding.repo.host, Some(target_login))
                    .await
                    .map_err(ForgeError::into_vibex_error)?;
                if !readiness.authenticated {
                    return Err(VibexError::validation(
                        "forge_account_not_authenticated",
                        readiness.diagnostic.unwrap_or_else(|| {
                            format!(
                                "account '{target_login}' is not authenticated for host '{}'",
                                binding.repo.host
                            )
                        }),
                    ));
                }
                Ok(())
            }
            .await;

            if let Err(err) = validation {
                if let Ok(conn) = open_database(&self.inner.db_path) {
                    let _ = ForgeRepository::set_workspace_account_login(
                        &conn,
                        workspace_id,
                        previous_login.as_deref(),
                    );
                }
                return Err(err);
            }
        }

        binding.account_login = normalized;
        binding.updated_at_ms = unix_timestamp_ms();
        self.invalidate_readiness_for_host(&binding.repo.host);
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
        let (kind, host, account_login, repo) =
            match self.resolve_workspace_binding(workspace_id).await {
                Ok(b) => (
                    b.repo.kind,
                    b.repo.host.clone(),
                    b.account_login,
                    Some(b.repo),
                ),
                Err(_) => (ForgeKind::GitHub, "github.com".to_string(), None, None),
            };

        let cache_key: ReadinessCacheKey = (kind, host.clone(), account_login.clone());
        let now_ms = unix_timestamp_ms();
        {
            let guard = self
                .inner
                .readiness_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(cached) = guard.get(&cache_key)
                && now_ms < cached.expires_at_ms
            {
                return Ok((cached.readiness.clone(), cached.capabilities.clone(), repo));
            }
        }

        let provider = self
            .inner
            .registry
            .get(kind)
            .map_err(ForgeError::into_vibex_error)?;
        let readiness = provider
            .probe_readiness(&host, account_login.as_deref())
            .await
            .map_err(ForgeError::into_vibex_error)?;
        let capabilities = provider.capabilities();

        if readiness.is_ready() {
            let mut guard = self
                .inner
                .readiness_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.insert(
                cache_key,
                CachedReadiness {
                    readiness: readiness.clone(),
                    capabilities: capabilities.clone(),
                    expires_at_ms: unix_timestamp_ms() + READINESS_READY_CACHE_TTL_MS,
                },
            );
        }

        Ok((readiness, capabilities, repo))
    }

    fn invalidate_readiness_for_host(&self, host: &str) {
        self.inner
            .readiness_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|(_, h, _), _| !h.eq_ignore_ascii_case(host));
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
        self.get_change_request_detail_inner(workspace_id, repo, number, true)
            .await
    }

    /// Fetches live PR/MR detail without falling back to stale cached snapshots
    /// on provider errors, so state-transition watchers (e.g. polling merge
    /// detection) never mistake a transient/rate-limit failure for a stale
    /// `Open` state.
    pub(crate) async fn get_change_request_detail_live(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        number: u64,
    ) -> VibexResult<ChangeRequestDetail> {
        self.get_change_request_detail_inner(workspace_id, repo, number, false)
            .await
    }

    async fn get_change_request_detail_inner(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        number: u64,
        allow_stale_fallback: bool,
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
            Err(err) if allow_stale_fallback => self
                .load_cached::<ChangeRequestDetail>(&repo.repo_key(), "pr_detail", &cache_key)
                .ok_or_else(|| err.into_vibex_error())?,
            Err(err) => return Err(err.into_vibex_error()),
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
        let repo_key = repo.repo_key();
        let clean_sha = head_sha.as_deref().map(str::trim).filter(|s| !s.is_empty());

        let mut files = if let Some(sha) = clean_sha
            && let Some(cached) = self.load_fresh_cached::<Vec<ForgeDiffFile>>(
                &repo_key,
                "pr_diff",
                &format!("pr:{number}:{sha}"),
            ) {
            cached
        } else {
            let provider = self
                .inner
                .registry
                .get(repo.kind)
                .map_err(ForgeError::into_vibex_error)?;
            let cr = provider
                .change_requests()
                .ok_or_else(|| VibexError::capability("forge_unsupported", "PRs not supported"))?;
            let fetched = cr
                .get_change_request_diff(&repo, number, &ctx)
                .await
                .map_err(ForgeError::into_vibex_error)?;
            if let Some(sha) = clean_sha {
                self.save_snapshot(
                    &repo_key,
                    "pr_diff",
                    &format!("pr:{number}:{sha}"),
                    &fetched,
                    DIFF_CACHE_TTL_MS,
                );
            }
            fetched
        };

        if let Some(sha) = clean_sha
            && let Ok(conn) = open_database(&self.inner.db_path)
            && let Ok(viewed_list) =
                ForgeRepository::list_viewed_files(&conn, &repo_key, number, sha)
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
            "issues:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}",
            query.state, query.author, query.assignee, query.label, query.search, query.cursor
        );

        let mut page = match issue_provider.list_issues(&repo, &query, &ctx).await {
            Ok(p) => {
                self.save_snapshot(
                    &repo.repo_key(),
                    "issue_list",
                    &cache_key,
                    &p,
                    LIST_CACHE_TTL_MS,
                );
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
        let cache_key = format!("issue:{number}");
        let mut detail = match issue_provider.get_issue_detail(&repo, number, &ctx).await {
            Ok(d) => {
                self.save_snapshot(
                    &repo.repo_key(),
                    "issue_detail",
                    &cache_key,
                    &d,
                    DETAIL_CACHE_TTL_MS,
                );
                d
            }
            Err(err) => self
                .load_cached::<ForgeIssueDetail>(&repo.repo_key(), "issue_detail", &cache_key)
                .ok_or_else(|| err.into_vibex_error())?,
        };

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
        let cache_key = format!("ci:{:?}:{}:{:?}", query.branch, query.limit, query.cursor);
        match ci.list_ci_runs(&repo, &query, &ctx).await {
            Ok(page) => {
                self.save_snapshot(
                    &repo.repo_key(),
                    "ci_runs",
                    &cache_key,
                    &page,
                    LIST_CACHE_TTL_MS,
                );
                Ok(page)
            }
            Err(err) => {
                if let Some(mut cached) =
                    self.load_cached::<CiRunPage>(&repo.repo_key(), "ci_runs", &cache_key)
                {
                    cached.stale = true;
                    Ok(cached)
                } else {
                    Err(err.into_vibex_error())
                }
            }
        }
    }

    pub async fn list_ci_run_jobs(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        run_id: u64,
    ) -> VibexResult<Vec<vibex_core::ForgeCiJob>> {
        let (repo, ctx) = self.resolve_repo_and_ctx(workspace_id, repo).await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let ci = provider
            .ci_runs()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "CI runs not supported"))?;
        let cache_key = format!("ci_jobs:{run_id}");
        match ci.list_ci_run_jobs(&repo, run_id, &ctx).await {
            Ok(jobs) => {
                self.save_snapshot(
                    &repo.repo_key(),
                    "ci_run_jobs",
                    &cache_key,
                    &jobs,
                    DETAIL_CACHE_TTL_MS,
                );
                Ok(jobs)
            }
            Err(err) => self
                .load_cached::<Vec<vibex_core::ForgeCiJob>>(
                    &repo.repo_key(),
                    "ci_run_jobs",
                    &cache_key,
                )
                .ok_or_else(|| err.into_vibex_error()),
        }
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
        let cache_key = format!("releases:{limit}");
        match rel.list_releases(&repo, limit, &ctx).await {
            Ok(list) => {
                self.save_snapshot(
                    &repo.repo_key(),
                    "releases",
                    &cache_key,
                    &list,
                    LIST_CACHE_TTL_MS,
                );
                Ok(list)
            }
            Err(err) => self
                .load_cached::<Vec<ForgeReleaseSummary>>(&repo.repo_key(), "releases", &cache_key)
                .ok_or_else(|| err.into_vibex_error()),
        }
    }

    pub async fn get_release(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        tag_name: &str,
    ) -> VibexResult<ForgeReleaseDetail> {
        let (repo, ctx) = self.resolve_repo_and_ctx(workspace_id, repo).await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let rel = provider
            .releases()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "Releases not supported"))?;
        let cache_key = format!("release_detail:{tag_name}");
        match rel.get_release(&repo, tag_name, &ctx).await {
            Ok(detail) => {
                self.save_snapshot(
                    &repo.repo_key(),
                    "release_detail",
                    &cache_key,
                    &detail,
                    DETAIL_CACHE_TTL_MS,
                );
                Ok(detail)
            }
            Err(err) => self
                .load_cached::<ForgeReleaseDetail>(&repo.repo_key(), "release_detail", &cache_key)
                .ok_or_else(|| err.into_vibex_error()),
        }
    }

    pub async fn list_project_boards(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        limit: u32,
    ) -> VibexResult<Vec<ForgeProjectBoard>> {
        let (repo, ctx) = self.resolve_repo_and_ctx(workspace_id, repo).await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let Some(boards) = provider.project_boards() else {
            return Ok(Vec::new());
        };
        boards
            .list_project_boards(&repo, limit, &ctx)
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
        let ctx_base = if let Some(steward_ctx) = self.resolve_steward_call_context(&repo).await? {
            steward_ctx
        } else {
            self.call_context_for_workspace(&ws_id).await
        };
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

        let call_ctx = self.call_context_for_repo(&repo).await?;
        let receipt = self
            .execute_ledger_write(
                idempotency_key,
                "submit_review",
                &repo,
                Some(pr_number),
                None,
                ForgeEntityKind::Pr,
                &call_ctx,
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
        let sha = input.expected_head_sha.trim().to_string();
        if sha.is_empty() {
            return Err(VibexError::validation(
                "forge_merge_head_sha_required",
                "merge requires an explicit expected_head_sha lock to prevent merging unreviewed commits",
            ));
        }
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let cr = provider
            .change_requests()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "PRs not supported"))?;
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            "merge_pr",
            &repo,
            Some(pr_number),
            Some(sha.as_str()),
            ForgeEntityKind::Pr,
            &call_ctx,
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { cr.merge_change_request(input_ref, &ctx).await })
            },
        )
        .await
    }

    pub async fn close_change_request(
        &self,
        idempotency_key: &str,
        input: CloseChangeRequestInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let pr_number = input.pr_number;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let cr = provider
            .change_requests()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "PRs not supported"))?;
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            "close_pr",
            &repo,
            Some(pr_number),
            None,
            ForgeEntityKind::Pr,
            &call_ctx,
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { cr.close_change_request(input_ref, &ctx).await })
            },
        )
        .await
    }

    pub async fn reply_review_thread(
        &self,
        idempotency_key: &str,
        input: ReplyReviewThreadInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let pr_number = input.pr_number;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let cr = provider
            .change_requests()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "PRs not supported"))?;
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            "reply_review_thread",
            &repo,
            Some(pr_number),
            None,
            ForgeEntityKind::Pr,
            &call_ctx,
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { cr.reply_review_thread(input_ref, &ctx).await })
            },
        )
        .await
    }

    pub async fn set_review_thread_resolved(
        &self,
        idempotency_key: &str,
        input: SetReviewThreadResolvedInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let pr_number = input.pr_number;
        let action_name = if input.resolved {
            "resolve_review_thread"
        } else {
            "unresolve_review_thread"
        };
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let cr = provider
            .change_requests()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "PRs not supported"))?;
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            action_name,
            &repo,
            Some(pr_number),
            None,
            ForgeEntityKind::Pr,
            &call_ctx,
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { cr.set_review_thread_resolved(input_ref, &ctx).await })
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
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            "post_comment",
            &repo,
            Some(number),
            None,
            kind,
            &call_ctx,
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
        let call_ctx = self.call_context_for_repo(&repo).await?;

        let receipt = self
            .execute_ledger_write(
                idempotency_key,
                "create_issue",
                &repo,
                None,
                None,
                ForgeEntityKind::Issue,
                &call_ctx,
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
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            "rerun_ci",
            &repo,
            Some(run_id),
            None,
            ForgeEntityKind::Pr,
            &call_ctx,
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { ci.rerun_ci(input_ref, &ctx).await })
            },
        )
        .await
    }

    pub(crate) async fn resolve_repo(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
    ) -> VibexResult<ForgeRepoRef> {
        let (resolved, _) = self.resolve_repo_and_ctx(workspace_id, repo).await?;
        Ok(resolved)
    }

    pub async fn list_workflows(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
    ) -> VibexResult<Vec<ForgeWorkflowDefinition>> {
        let (repo, ctx) = self.resolve_repo_and_ctx(workspace_id, repo).await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let ci = provider
            .ci_runs()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "CI not supported"))?;
        ci.list_workflows(&repo, &ctx)
            .await
            .map_err(ForgeError::into_vibex_error)
    }

    pub async fn list_check_annotations(
        &self,
        workspace_id: Option<&WorkspaceId>,
        repo: Option<ForgeRepoRef>,
        run_id: u64,
    ) -> VibexResult<Vec<ForgeCheckAnnotation>> {
        let (repo, ctx) = self.resolve_repo_and_ctx(workspace_id, repo).await?;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let ci = provider
            .ci_runs()
            .ok_or_else(|| VibexError::capability("forge_unsupported", "CI not supported"))?;
        ci.list_check_annotations(&repo, run_id, &ctx)
            .await
            .map_err(ForgeError::into_vibex_error)
    }

    pub async fn dispatch_workflow(
        &self,
        idempotency_key: &str,
        input: DispatchWorkflowInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        if !input.human_confirmed {
            let mode = self
                .get_repo_steward(&repo.repo_key())
                .ok()
                .flatten()
                .map(|b| b.policy.workflow_dispatch)
                .unwrap_or(AutomationRuleMode::DraftOrAsk);
            match mode {
                AutomationRuleMode::Off => {
                    return Err(VibexError::permission(
                        "forge_workflow_dispatch_disabled",
                        "workflow_dispatch is disabled by repository automation policy",
                    ));
                }
                AutomationRuleMode::DraftOrAsk => {
                    return Err(VibexError::permission(
                        "forge_workflow_dispatch_requires_approval",
                        "workflow_dispatch requires explicit owner confirmation under DraftOrAsk policy",
                    ));
                }
                AutomationRuleMode::Auto => {}
            }
        }
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let ci = provider.ci_runs().ok_or_else(|| {
            VibexError::capability("forge_unsupported", "workflow dispatch not supported")
        })?;
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            "dispatch_workflow",
            &repo,
            None,
            None,
            ForgeEntityKind::Pr,
            &call_ctx,
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { ci.dispatch_workflow(input_ref, &ctx).await })
            },
        )
        .await
    }

    pub async fn cancel_ci_run(
        &self,
        idempotency_key: &str,
        input: CancelCiRunInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let run_id = input.run_id;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let ci = provider.ci_runs().ok_or_else(|| {
            VibexError::capability("forge_unsupported", "CI cancel not supported")
        })?;
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            "cancel_ci_run",
            &repo,
            Some(run_id),
            None,
            ForgeEntityKind::Pr,
            &call_ctx,
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { ci.cancel_ci_run(input_ref, &ctx).await })
            },
        )
        .await
    }

    pub async fn triage_ci_run(&self, input: TriageCiRunInput) -> VibexResult<CiTriageOutcome> {
        crate::forge_ci::triage_failed_ci_run(self, input).await
    }

    pub async fn create_release_draft(
        &self,
        idempotency_key: &str,
        mut input: CreateReleaseDraftInput,
    ) -> VibexResult<ForgeActionReceipt> {
        // Automated release creation always remains a draft until a human publishes it.
        input.draft = true;
        let repo = input.repo.clone();
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let rel = provider.releases().ok_or_else(|| {
            VibexError::capability("forge_unsupported", "release drafts not supported")
        })?;
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            "create_release_draft",
            &repo,
            None,
            None,
            ForgeEntityKind::Issue,
            &call_ctx,
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { rel.create_release_draft(input_ref, &ctx).await })
            },
        )
        .await
    }

    pub async fn update_forge_entity(
        &self,
        idempotency_key: &str,
        input: UpdateForgeEntityInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let entity_kind = input.entity_kind;
        let number = input.number;
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let call_ctx = self.call_context_for_repo(&repo).await?;

        match entity_kind {
            ForgeEntityKind::Pr => {
                let cr = provider.change_requests().ok_or_else(|| {
                    VibexError::capability(
                        "forge_unsupported",
                        "Pull request editing not supported",
                    )
                })?;
                self.execute_ledger_write(
                    idempotency_key,
                    "update_change_request",
                    &repo,
                    Some(number),
                    None,
                    ForgeEntityKind::Pr,
                    &call_ctx,
                    |ctx| {
                        let input_ref = &input;
                        Box::pin(async move { cr.update_change_request(input_ref, &ctx).await })
                    },
                )
                .await
            }
            ForgeEntityKind::Issue => {
                let issues = provider.issues().ok_or_else(|| {
                    VibexError::capability("forge_unsupported", "Issue editing not supported")
                })?;
                self.execute_ledger_write(
                    idempotency_key,
                    "update_issue",
                    &repo,
                    Some(number),
                    None,
                    ForgeEntityKind::Issue,
                    &call_ctx,
                    |ctx| {
                        let input_ref = &input;
                        Box::pin(async move { issues.update_issue(input_ref, &ctx).await })
                    },
                )
                .await
            }
        }
    }

    pub async fn set_issue_state(
        &self,
        idempotency_key: &str,
        input: SetIssueStateInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let number = input.number;
        let action_name = if input.closed {
            "close_issue"
        } else {
            "reopen_issue"
        };
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let issues = provider.issues().ok_or_else(|| {
            VibexError::capability("forge_unsupported", "Issue state update not supported")
        })?;
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            action_name,
            &repo,
            Some(number),
            None,
            ForgeEntityKind::Issue,
            &call_ctx,
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { issues.set_issue_state(input_ref, &ctx).await })
            },
        )
        .await
    }

    pub async fn update_project_item_status(
        &self,
        idempotency_key: &str,
        input: UpdateProjectItemStatusInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let projects = provider.project_boards().ok_or_else(|| {
            VibexError::capability("forge_unsupported", "Project boards not supported")
        })?;
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            "update_project_item_status",
            &repo,
            None,
            None,
            ForgeEntityKind::Issue,
            &call_ctx,
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { projects.update_project_item_status(input_ref, &ctx).await })
            },
        )
        .await
    }

    pub async fn add_project_draft_issue(
        &self,
        idempotency_key: &str,
        input: AddProjectDraftIssueInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let projects = provider.project_boards().ok_or_else(|| {
            VibexError::capability("forge_unsupported", "Project boards not supported")
        })?;
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            "add_project_draft_issue",
            &repo,
            None,
            None,
            ForgeEntityKind::Issue,
            &call_ctx,
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { projects.add_project_draft_issue(input_ref, &ctx).await })
            },
        )
        .await
    }

    pub async fn list_repo_labels(
        &self,
        workspace_id: Option<&WorkspaceId>,
        explicit_repo: Option<ForgeRepoRef>,
    ) -> VibexResult<Vec<ForgeRepoLabel>> {
        let (repo, ctx) = self
            .resolve_repo_and_ctx(workspace_id, explicit_repo)
            .await?;
        let repo_key = repo.repo_key();
        if let Some(cached) =
            self.load_fresh_cached::<Vec<ForgeRepoLabel>>(&repo_key, "repo_labels", "all")
        {
            return Ok(cached);
        }
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let issues = provider.issues().ok_or_else(|| {
            VibexError::capability("forge_unsupported", "Repository labels not supported")
        })?;
        match issues.list_repo_labels(&repo, &ctx).await {
            Ok(labels) => {
                self.save_snapshot(&repo_key, "repo_labels", "all", &labels, 120_000);
                Ok(labels)
            }
            Err(err) => {
                if let Some(stale) =
                    self.load_cached::<Vec<ForgeRepoLabel>>(&repo_key, "repo_labels", "all")
                {
                    return Ok(stale);
                }
                Err(err.into_vibex_error())
            }
        }
    }

    pub async fn add_reaction(
        &self,
        idempotency_key: &str,
        input: AddForgeReactionInput,
    ) -> VibexResult<ForgeActionReceipt> {
        let repo = input.repo.clone();
        let target_id = input.target_id;
        let entity_kind = match input.target_kind {
            ForgeReactionTargetKind::PullRequestReviewComment => ForgeEntityKind::Pr,
            ForgeReactionTargetKind::Issue | ForgeReactionTargetKind::IssueComment => {
                ForgeEntityKind::Issue
            }
        };
        let provider = self
            .inner
            .registry
            .get(repo.kind)
            .map_err(ForgeError::into_vibex_error)?;
        let issues = provider.issues().ok_or_else(|| {
            VibexError::capability("forge_unsupported", "Reactions not supported")
        })?;
        let call_ctx = self.call_context_for_repo(&repo).await?;

        self.execute_ledger_write(
            idempotency_key,
            "add_reaction",
            &repo,
            Some(target_id),
            None,
            entity_kind,
            &call_ctx,
            |ctx| {
                let input_ref = &input;
                Box::pin(async move { issues.add_reaction(input_ref, &ctx).await })
            },
        )
        .await
    }

    // -----------------------------------------------------------------------
    // 3-Tier Bot Repository Authorization (L1/L2/L3) & Steward Management
    // -----------------------------------------------------------------------

    pub(crate) fn db_path(&self) -> &std::path::Path {
        &self.inner.db_path
    }

    pub(crate) fn is_rate_limited(&self, host: &str, account_login: Option<&str>) -> bool {
        self.inner
            .breaker
            .active_reset_at_ms(host, account_login)
            .is_some()
    }

    pub fn list_repo_stewards(&self) -> VibexResult<Vec<RepoStewardBinding>> {
        let conn = open_database(&self.inner.db_path)?;
        if let Ok((pruned_stewards, pruned_grants)) =
            ForgeStewardRepository::prune_orphaned_bot_records(&conn)
            && (pruned_stewards > 0 || pruned_grants > 0)
        {
            tracing::warn!(
                target: "vibex_forge",
                pruned_stewards,
                pruned_grants,
                "pruned orphaned forge steward records referencing deleted bots"
            );
        }
        ForgeStewardRepository::list_steward_bindings(&conn, false)
    }

    pub fn get_repo_steward(&self, repo_key: &str) -> VibexResult<Option<RepoStewardBinding>> {
        let conn = open_database(&self.inner.db_path)?;
        let Some(binding) = ForgeStewardRepository::get_steward_binding(&conn, repo_key)? else {
            return Ok(None);
        };
        if BotRepository::get(&conn, &binding.bot_id)?.is_none() {
            let _ = ForgeStewardRepository::delete_all_for_bot(&conn, &binding.bot_id);
            tracing::warn!(
                target: "vibex_forge",
                repo_key = %binding.repo_key,
                bot_id = %binding.bot_id,
                "pruned orphaned forge steward binding referencing deleted bot"
            );
            return Ok(None);
        }
        Ok(Some(binding))
    }

    /// Binds (or transfers) a repository's unique L3 primary steward Bot,
    /// performing forward linkage to L1 (`allowed_project_ids`) and L2
    /// (`forge_bot_repo_grants`) or downgrading local coding rules to
    /// remote-only mode when no local project is attached.
    pub fn bind_repo_steward(
        &self,
        input: BindRepoStewardInput,
    ) -> VibexResult<BindRepoStewardOutcome> {
        let mut repo = input.repo;
        let normalized_host = normalize_forge_host(&repo.host);
        if normalized_host != repo.host {
            repo.host = normalized_host;
            repo.kind = infer_forge_kind(&repo.host);
        }
        let repo_key = repo.repo_key();
        let conn = open_database(&self.inner.db_path)?;
        let mut bot = BotRepository::get(&conn, &input.bot_id)?.ok_or_else(|| {
            VibexError::validation(
                "bot_not_found",
                format!("bot '{}' was not found", input.bot_id.as_str()),
            )
        })?;

        let mut primary_project_id = input.primary_project_id;
        let mut primary_workspace_id = input.primary_workspace_id;

        if let Some(ws_id) = primary_workspace_id.as_ref()
            && primary_project_id.is_none()
            && let Some((proj, _)) = WorkspaceRepository::get(&conn, ws_id)?
        {
            primary_project_id = Some(proj.id);
        }

        if let Some(proj_id) = primary_project_id.as_ref()
            && primary_workspace_id.is_none()
        {
            let candidates = WorkspaceRepository::list(&conn)?;
            let mut fallback_ws: Option<WorkspaceId> = None;
            for (proj, ws) in candidates {
                if &proj.id != proj_id || ws.id == bot.home_workspace_id {
                    continue;
                }
                if fallback_ws.is_none() {
                    fallback_ws = Some(ws.id.clone());
                }
                if let Some(wb) = ForgeRepository::get_workspace_binding(&conn, &ws.id)?
                    && wb.repo.repo_key().eq_ignore_ascii_case(&repo_key)
                {
                    primary_workspace_id = Some(ws.id);
                    break;
                }
            }
            if primary_workspace_id.is_none() {
                primary_workspace_id = fallback_ws;
            }
        }

        let now = unix_timestamp_ms();
        let mut granted_local_project = false;
        if input.also_grant_project
            && let Some(proj_id) = primary_project_id.as_ref()
            && !bot.allowed_project_ids.contains(proj_id)
        {
            bot.allowed_project_ids.push(proj_id.clone());
            bot.updated_at_ms = now;
            BotRepository::update(&conn, &bot)?;
            granted_local_project = true;
        }

        let has_local_access = primary_project_id
            .as_ref()
            .is_some_and(|pid| bot.allowed_project_ids.contains(pid));
        let remote_only_mode = !has_local_access;

        let mut policy = input.policy.unwrap_or_default();
        if remote_only_mode {
            policy.downgrade_to_remote_only();
        }

        let existing_binding = ForgeStewardRepository::get_steward_binding(&conn, &repo_key)?;
        let account_login = input
            .account_login
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                existing_binding
                    .as_ref()
                    .and_then(|b| b.account_login.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .or_else(|| {
                ForgeRepository::find_account_login_for_repo(
                    &conn,
                    &repo.host,
                    &repo.owner,
                    &repo.name,
                )
                .ok()
                .flatten()
            });

        let auth_identity = match input.auth_identity {
            Some(StewardAuthIdentity::GitHubApp {
                ref app_profile_id, ..
            }) => {
                if ForgeStewardRepository::get_github_app_profile(&conn, app_profile_id)?.is_none()
                {
                    return Err(VibexError::validation(
                        "forge_github_app_profile_not_found",
                        format!("GitHub App profile '{app_profile_id}' was not found"),
                    ));
                }
                input.auth_identity.unwrap()
            }
            Some(identity) => identity,
            None => existing_binding
                .as_ref()
                .map(|b| b.auth_identity.clone())
                .unwrap_or_default(),
        };

        let binding = RepoStewardBinding {
            repo_key: repo_key.clone(),
            repo,
            primary_project_id,
            primary_workspace_id,
            account_login,
            auth_identity,
            bot_id: input.bot_id.clone(),
            enabled: true,
            policy,
            poll_interval_secs: input.poll_interval_secs.unwrap_or(120).max(15),
            daily_budget_micro_usd: input.daily_budget_micro_usd,
            max_concurrent_workers: input.max_concurrent_workers.unwrap_or(2).max(1),
            webhook_secret_ref: None,
            created_at_ms: now,
            updated_at_ms: now,
        };

        let (saved, previous_steward_bot_id) =
            ForgeStewardRepository::upsert_steward_binding(&conn, &binding)?;
        ForgeStewardRepository::upsert_bot_repo_grant(
            &conn,
            &input.bot_id,
            &saved.repo_key,
            ForgeRepoAccessLevel::PolicyAutoWrite,
        )?;

        Ok(BindRepoStewardOutcome {
            binding: saved,
            previous_steward_bot_id,
            granted_local_project,
            remote_only_mode,
        })
    }

    pub fn unbind_repo_steward(&self, repo_key: &str) -> VibexResult<bool> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeStewardRepository::unbind_steward(&conn, repo_key)
    }

    // -----------------------------------------------------------------------
    // GitHub App Identity Profiles (PEM stored exclusively in host secret store)
    // -----------------------------------------------------------------------

    pub fn list_github_app_profiles(&self) -> VibexResult<Vec<ForgeGitHubAppProfile>> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeStewardRepository::list_github_app_profiles(&conn)
    }

    pub async fn save_github_app_profile(
        &self,
        input: SaveForgeGitHubAppProfileInput,
    ) -> VibexResult<SaveForgeGitHubAppProfileOutcome> {
        if input.app_id == 0 {
            return Err(VibexError::validation(
                "forge_github_app_id_invalid",
                "GitHub App ID must be a positive integer",
            ));
        }
        let host = {
            let trimmed = input.host.trim();
            if trimmed.is_empty() {
                "github.com".to_string()
            } else {
                normalize_forge_host(trimmed)
            }
        };

        let existing = {
            let conn = open_database(&self.inner.db_path)?;
            ForgeStewardRepository::get_github_app_profile_by_app_id(&conn, &host, input.app_id)?
        };

        let supplied_pem = if let Some(raw) = input
            .private_key_pem
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw.to_string())
        } else if let Some(path_raw) = input
            .private_key_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let expanded = expand_tilde_path(path_raw);
            let content = read_github_app_pem_file_bounded(&expanded, MAX_PEM_FILE_BYTES as usize)?;
            Some(content)
        } else {
            None
        };

        let (pem, pem_updated) = match supplied_pem {
            Some(pem) => {
                decode_pem_rsa_key_pair(&pem).map_err(ForgeError::into_vibex_error)?;
                (pem, true)
            }
            None => {
                let Some(ref prev) = existing else {
                    return Err(VibexError::validation(
                        "forge_github_app_pem_required",
                        "provide either a GitHub App private key (.pem) file path or PEM contents",
                    ));
                };
                let loaded = load_github_app_pem_secret(prev)?;
                (loaded, false)
            }
        };

        let meta = self
            .inner
            .github_app_client
            .fetch_app_info(&host, input.app_id, &pem)
            .await
            .map_err(ForgeError::into_vibex_error)?;
        let bot_user_id = self
            .inner
            .github_app_client
            .fetch_bot_user_id(&host, &meta.bot_login)
            .await
            .or_else(|| existing.as_ref().and_then(|p| p.bot_user_id));

        let (installation_id, installed_on_repo, permissions) =
            if let Some(ref repo) = input.verify_repo {
                match self
                    .inner
                    .github_app_client
                    .find_repo_installation(&host, meta.app_id, &pem, &repo.owner, &repo.name)
                    .await
                {
                    Ok(info) => (Some(info.installation_id), true, info.permissions),
                    Err(ForgeError::CommandFailed {
                        exit_code: Some(404),
                        ..
                    }) => (None, false, std::collections::BTreeMap::new()),
                    Err(err) => return Err(err.into_vibex_error()),
                }
            } else {
                (None, false, std::collections::BTreeMap::new())
            };

        let profile_id = existing
            .as_ref()
            .map(|p| p.id.clone())
            .unwrap_or_else(|| format!("ghapp_{}", RequestId::new().as_str()));
        let secret_ref = existing
            .as_ref()
            .map(|p| p.private_key_secret_ref.clone())
            .unwrap_or_else(|| format!("forge_ghapp:{profile_id}:pem"));
        let secret_backend = if pem_updated {
            vibex_config_switch::secrets::store_provider_secret(&secret_ref, &pem)?;
            vibex_config_switch::secrets::provider_secret_write_backend()
        } else {
            existing
                .as_ref()
                .map(|p| p.secret_backend)
                .unwrap_or_else(vibex_config_switch::secrets::provider_secret_write_backend)
        };

        let now = unix_timestamp_ms();
        let profile = ForgeGitHubAppProfile {
            id: profile_id,
            host,
            app_id: meta.app_id,
            app_slug: meta.slug,
            bot_login: meta.bot_login,
            bot_user_id,
            private_key_secret_ref: secret_ref,
            secret_backend,
            created_at_ms: existing.as_ref().map(|p| p.created_at_ms).unwrap_or(now),
            updated_at_ms: now,
        };
        let saved = {
            let conn = open_database(&self.inner.db_path)?;
            ForgeStewardRepository::upsert_github_app_profile(&conn, &profile)?
        };
        self.inner
            .github_app_cache
            .invalidate_profile(&saved.id)
            .await;

        Ok(SaveForgeGitHubAppProfileOutcome {
            profile: saved,
            installation_id,
            installed_on_repo,
            permissions,
        })
    }

    pub async fn delete_github_app_profile(&self, profile_id: &str) -> VibexResult<bool> {
        let deleted = {
            let conn = open_database(&self.inner.db_path)?;
            ForgeStewardRepository::delete_github_app_profile(&conn, profile_id)?
        };
        let Some(profile) = deleted else {
            return Ok(false);
        };
        let _ =
            vibex_config_switch::secrets::delete_provider_secret(&profile.private_key_secret_ref);
        self.inner
            .github_app_cache
            .invalidate_profile(&profile.id)
            .await;
        Ok(true)
    }

    pub async fn resolve_github_app_installation(
        &self,
        profile_id: &str,
        repo: &ForgeRepoRef,
    ) -> VibexResult<ResolveGitHubAppInstallationOutcome> {
        let profile = {
            let conn = open_database(&self.inner.db_path)?;
            ForgeStewardRepository::get_github_app_profile(&conn, profile_id)?
        }
        .ok_or_else(|| {
            VibexError::validation(
                "forge_github_app_profile_not_found",
                format!("GitHub App profile '{profile_id}' was not found"),
            )
        })?;
        let pem = load_github_app_pem_secret(&profile)?;
        let info = self
            .inner
            .github_app_client
            .find_repo_installation(&profile.host, profile.app_id, &pem, &repo.owner, &repo.name)
            .await
            .map_err(ForgeError::into_vibex_error)?;
        Ok(ResolveGitHubAppInstallationOutcome {
            profile,
            installation_id: info.installation_id,
            permissions: info.permissions,
        })
    }

    pub fn set_repo_steward_enabled(
        &self,
        repo_key: &str,
        enabled: bool,
    ) -> VibexResult<Option<RepoStewardBinding>> {
        let conn = open_database(&self.inner.db_path)?;
        let Some(existing) = ForgeStewardRepository::get_steward_binding(&conn, repo_key)? else {
            return Ok(None);
        };
        if BotRepository::get(&conn, &existing.bot_id)?.is_none() {
            let _ = ForgeStewardRepository::delete_all_for_bot(&conn, &existing.bot_id);
            return Ok(None);
        }
        let updated = ForgeStewardRepository::set_steward_enabled(&conn, repo_key, enabled)?;
        if let Some(ref binding) = updated {
            let next_level = if enabled {
                ForgeRepoAccessLevel::PolicyAutoWrite
            } else {
                // Keep approval-gated write assistance working while automation is paused.
                ForgeRepoAccessLevel::AskToWrite
            };
            let _ = ForgeStewardRepository::upsert_bot_repo_grant(
                &conn,
                &binding.bot_id,
                &binding.repo_key,
                next_level,
            );
        }
        Ok(updated)
    }

    pub fn set_bot_repo_grant(
        &self,
        input: SetBotRepoGrantInput,
    ) -> VibexResult<BotForgeRepoGrant> {
        let conn = open_database(&self.inner.db_path)?;
        if BotRepository::get(&conn, &input.bot_id)?.is_none() {
            return Err(VibexError::validation(
                "bot_not_found",
                format!("bot '{}' was not found", input.bot_id.as_str()),
            ));
        }
        ForgeStewardRepository::upsert_bot_repo_grant(
            &conn,
            &input.bot_id,
            &input.repo_key,
            input.access_level,
        )
    }

    pub fn list_bot_repo_grants(
        &self,
        bot_id: Option<&BotId>,
    ) -> VibexResult<Vec<BotForgeRepoGrant>> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeStewardRepository::list_bot_repo_grants(&conn, bot_id)
    }

    pub fn list_automation_runs(
        &self,
        repo_key: Option<&str>,
        limit: u32,
    ) -> VibexResult<Vec<ForgeAutomationRun>> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeStewardRepository::list_automation_runs(&conn, repo_key, limit)
    }

    /// Resolves effective Bot repository access by combining:
    /// - L1: `bot.allowed_project_ids` mapped via `forge_workspace_bindings` -> default `ReadOnly`
    /// - L2: explicit `forge_bot_repo_grants` override (including explicit `None` deny)
    /// - L3: `forge_repo_steward_bindings` primary steward assignment
    pub fn resolve_bot_repo_access(
        &self,
        bot_id: &BotId,
        repo_key: &str,
    ) -> VibexResult<EffectiveBotRepoAccess> {
        let normalized_key = repo_key.trim().to_ascii_lowercase();
        let conn = open_database(&self.inner.db_path)?;
        let Some(bot) = BotRepository::get(&conn, bot_id)? else {
            return Ok(EffectiveBotRepoAccess {
                bot_id: bot_id.clone(),
                repo_key: normalized_key,
                access_level: ForgeRepoAccessLevel::None,
                is_primary_steward: false,
                steward_enabled: false,
                has_local_project_access: false,
                primary_project_id: None,
                primary_workspace_id: None,
            });
        };
        vibex_db::resolve_bot_forge_repo_access(&conn, &bot, &normalized_key)
    }

    /// Lists all repositories a Bot has at least `ReadOnly` effective access to
    /// across L1 (`allowed_project_ids`), L2 (`forge_bot_repo_grants`), and L3
    /// (`forge_repo_steward_bindings`).
    pub fn list_bot_accessible_repos(
        &self,
        bot_id: &BotId,
    ) -> VibexResult<Vec<EffectiveBotRepoAccess>> {
        let conn = open_database(&self.inner.db_path)?;
        let Some(bot) = BotRepository::get(&conn, bot_id)? else {
            return Ok(Vec::new());
        };
        vibex_db::list_bot_accessible_forge_repos(&conn, &bot)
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

    /// Intercepts Forge CLI commands executed in a session terminal or tool runner
    /// (`gh pr create/checkout/edit/view`, `glab mr ...`, `tea pr ...`) and binds a
    /// strong `CliIntercept` session link (§7.1.1).
    pub fn intercept_cli_command(
        &self,
        session_id: &VibexSessionId,
        workspace_id: &WorkspaceId,
        command: &str,
    ) -> VibexResult<Option<SessionForgeLink>> {
        let Some((entity_kind, number)) = parse_forge_cli_command_target(command) else {
            return Ok(None);
        };
        let conn = open_database(&self.inner.db_path)?;
        let Some(binding) = ForgeRepository::get_workspace_binding(&conn, workspace_id)? else {
            return Ok(None);
        };
        let link = ForgeRepository::upsert_session_link(
            &conn,
            session_id,
            &binding.repo.repo_key(),
            entity_kind,
            number,
            ForgeLinkStrength::Strong,
            ForgeLinkSource::CliIntercept,
        )?;
        Ok(Some(link))
    }

    pub fn list_pending_cleanup_offers(&self) -> VibexResult<Vec<MergeCleanupOffer>> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeRepository::list_pending_cleanup_offers(&conn)
    }

    /// Resolves a post-merge worktree cleanup offer. When `decision == Cleaned`,
    /// executes `WorktreeCoordinator::discard_preflight` + `discard` before marking
    /// the offer `cleaned` across clients (§7.1.2).
    pub fn decide_cleanup_offer(
        &self,
        input: MergeCleanupDecisionInput,
    ) -> VibexResult<MergeCleanupOffer> {
        if input.decision == MergeCleanupStatus::Cleaned
            && std::path::Path::new(&input.worktree_path).exists()
        {
            let ws_id = {
                let conn = open_database(&self.inner.db_path)?;
                conn.query_row(
                    "SELECT id FROM workspaces WHERE root_path = ?1 LIMIT 1",
                    [&input.worktree_path],
                    |row| row.get::<_, String>(0),
                )
                .ok()
                .and_then(|raw| WorkspaceId::parse(raw).ok())
            };
            if let Some(workspace_id) = ws_id {
                let coordinator = WorktreeCoordinator::new(self.inner.db_path.clone());
                let preflight_req = GitWorktreeDiscardRequest {
                    workspace_id: workspace_id.clone(),
                    worktree_path: input.worktree_path.clone(),
                    force: false,
                    delete_branch: false,
                    expected_head: None,
                    preflight_revision: None,
                };
                let preflight = coordinator.discard_preflight(&preflight_req)?;
                if !preflight.allowed {
                    let reasons = preflight
                        .risks
                        .iter()
                        .map(|r| r.summary.as_str())
                        .collect::<Vec<_>>()
                        .join("; ");
                    return Err(VibexError::conflict(
                        "forge_cleanup_worktree_blocked",
                        format!(
                            "worktree '{}' failed destructive cleanup preflight: {}",
                            input.worktree_path, reasons
                        ),
                    ));
                }
                let discard_req = GitWorktreeDiscardRequest {
                    workspace_id,
                    worktree_path: input.worktree_path.clone(),
                    force: false,
                    delete_branch: false,
                    expected_head: preflight.source_head.clone(),
                    preflight_revision: Some(preflight.revision),
                };
                coordinator.discard(&discard_req)?;
            }
        }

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

    /// Provisions an isolated ephemeral worktree via `WorktreeCoordinator` to preview
    /// an open PR without disturbing the user's active working tree (§7.1.3).
    /// Enforces §5.3 fork isolation: cross-repository PRs require `confirmed_external_fork == true`.
    pub async fn preview_pr(&self, input: PreviewPrInput) -> VibexResult<PreviewPrOutcome> {
        if input.is_cross_repository && !input.confirmed_external_fork {
            return Err(VibexError::validation(
                "forge_fork_confirmation_required",
                format!(
                    "external fork PR #{} requires explicit human confirmation before local checkout or preview",
                    input.pr_number
                ),
            ));
        }

        let workspace_path = {
            let conn = open_database(&self.inner.db_path)?;
            WorkspaceRepository::get(&conn, &input.workspace_id)?
                .map(|(_, ws)| PathBuf::from(ws.root_path))
                .ok_or_else(|| {
                    VibexError::storage(
                        "workspace_not_found",
                        format!("workspace '{}' not found", input.workspace_id.as_str()),
                    )
                })?
        };

        let remote_name = if input.repo.remote_name.trim().is_empty() {
            "origin".to_string()
        } else {
            input.repo.remote_name.clone()
        };
        let local_preview_branch = format!(
            "pr-preview-{}-{}",
            input.pr_number,
            managed_worktree_name_slug(&input.head_ref)
        );
        let fetch_refspec = match input.repo.kind {
            ForgeKind::GitLab => format!("merge-requests/{}/head", input.pr_number),
            _ => format!("pull/{}/head", input.pr_number),
        };
        let fetch_out = self
            .inner
            .runner
            .run(CliRequest {
                program: "git".to_string(),
                args: vec![
                    "fetch".to_string(),
                    remote_name.clone(),
                    format!("+{fetch_refspec}:refs/heads/{local_preview_branch}"),
                ],
                cwd: Some(workspace_path),
                extra_env: Vec::new(),
                stdin: None,
                timeout_ms: 30_000,
                max_stdout_bytes: 128 * 1024,
                max_stderr_bytes: 64 * 1024,
                host_key: None,
                dedup_key: None,
            })
            .await
            .map_err(ForgeError::into_vibex_error)?;
        if !fetch_out.success() {
            return Err(VibexError::process(
                "forge_preview_fetch_failed",
                format!(
                    "failed to fetch PR #{} ref '{}' from remote '{}': {}",
                    input.pr_number,
                    fetch_refspec,
                    remote_name,
                    fetch_out.stderr.trim()
                ),
            ));
        }

        let coordinator = WorktreeCoordinator::new(self.inner.db_path.clone());
        let create_req = GitWorktreeCreateRequest {
            workspace_id: input.workspace_id.clone(),
            branch_name: local_preview_branch.clone(),
            base_ref: Some(local_preview_branch.clone()),
            name: Some(format!("pr-{}", input.pr_number)),
            worktree_path: None,
            target_workspace_id: None,
            target_branch: None,
        };
        let created = coordinator.create(
            &create_req,
            WorktreeCreateContext::new(
                RequestId::new(),
                Some(format!(
                    "forge-preview:{}:{}:{}",
                    input.workspace_id.as_str(),
                    input.repo.repo_key(),
                    input.pr_number
                )),
            ),
        )?;

        Ok(PreviewPrOutcome {
            workspace_id: created.workspace.id,
            pr_number: input.pr_number,
            branch_name: created.worktree.branch.unwrap_or(local_preview_branch),
            worktree_path: created.worktree.path,
            preview_url: input.preview_url,
        })
    }

    /// Tears down an ephemeral PR preview worktree provisioned by `preview_pr`.
    pub fn teardown_pr_preview(&self, input: TeardownPrPreviewInput) -> VibexResult<()> {
        let coordinator = WorktreeCoordinator::new(self.inner.db_path.clone());
        let preflight_req = GitWorktreeDiscardRequest {
            workspace_id: input.workspace_id.clone(),
            worktree_path: input.worktree_path.clone(),
            force: input.force,
            delete_branch: true,
            expected_head: None,
            preflight_revision: None,
        };
        let preflight = coordinator.discard_preflight(&preflight_req)?;
        if !preflight.allowed && !input.force {
            let reasons = preflight
                .risks
                .iter()
                .map(|r| r.summary.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            return Err(VibexError::conflict(
                "forge_preview_teardown_blocked",
                format!(
                    "preview worktree '{}' has uncommitted changes: {}",
                    input.worktree_path, reasons
                ),
            ));
        }
        let discard_req = GitWorktreeDiscardRequest {
            workspace_id: input.workspace_id,
            worktree_path: input.worktree_path,
            force: input.force,
            delete_branch: true,
            expected_head: preflight.source_head,
            preflight_revision: Some(preflight.revision),
        };
        let _ = coordinator.discard(&discard_req)?;
        Ok(())
    }

    /// Runs the §5.2 Recheck Protocol across all `Unknown` rows in `forge_action_ledger`
    /// (called on startup recovery or explicitly via RPC).
    pub async fn reconcile_unknown_ledger_entries(
        &self,
    ) -> VibexResult<ForgeLedgerReconcileSummary> {
        let entries = {
            let conn = open_database(&self.inner.db_path)?;
            ForgeRepository::list_unknown_actions(&conn)?
        };
        let mut summary = ForgeLedgerReconcileSummary {
            inspected: entries.len() as u32,
            ..Default::default()
        };
        for entry in entries {
            let Some(repo) = parse_repo_key_for_reconcile(&entry.repo_key) else {
                summary.still_unknown += 1;
                continue;
            };
            let entity_kind = if entry.action_kind.contains("issue") {
                ForgeEntityKind::Issue
            } else {
                ForgeEntityKind::Pr
            };
            let call_ctx = self.call_context_for_repo(&repo).await?;
            match self
                .try_reconcile_ledger_entry(&entry, &repo, entity_kind, &call_ctx)
                .await
            {
                ReconcileOutcome::Committed(_) => summary.reconciled_committed += 1,
                ReconcileOutcome::NotExecuted => summary.reconciled_not_executed += 1,
                ReconcileOutcome::StillUnknown => summary.still_unknown += 1,
            }
        }
        Ok(summary)
    }

    /// Collects cached Forge highlights for `BotTodayDigest` (`forge.md` §7.2.5)
    /// without blocking on external CLI/network calls.
    pub fn collect_today_forge_highlights(
        &self,
        owner_login: Option<&str>,
    ) -> VibexResult<BotTodayForgeHighlights> {
        let conn = open_database(&self.inner.db_path)?;
        let mut stmt = conn
            .prepare(
                "SELECT entity_kind, payload_json
                 FROM forge_snapshot_cache
                 WHERE entity_kind IN ('pr_list', 'issue_list')
                 ORDER BY fetched_at_ms DESC
                 LIMIT 64",
            )
            .map_err(|e| VibexError::storage("forge_today_cache_query_failed", e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| VibexError::storage("forge_today_cache_query_failed", e.to_string()))?;

        let mut highlights = BotTodayForgeHighlights::default();
        let mut seen_prs: HashSet<(String, u64)> = HashSet::new();
        let mut seen_issues: HashSet<(String, u64)> = HashSet::new();

        for row in rows.flatten() {
            let (entity_kind, payload) = row;
            if entity_kind == "pr_list" {
                if let Ok(page) = serde_json::from_str::<ChangeRequestPage>(&payload) {
                    for pr in page.items {
                        if !matches!(
                            pr.state,
                            ChangeRequestState::Open | ChangeRequestState::Draft
                        ) {
                            continue;
                        }
                        let repo_name = pr.repo.full_name();
                        if !seen_prs.insert((repo_name.clone(), pr.number)) {
                            continue;
                        }
                        let item = BotTodayForgeItem {
                            repo: repo_name,
                            number: pr.number,
                            title: pr.title.clone(),
                            html_url: Some(pr.html_url.clone()),
                            status: Some(format!("{:?}", pr.check_rollup)),
                        };
                        if pr.check_rollup == CheckRollupState::Failing {
                            highlights.failing_ci_prs.push(item.clone());
                        }
                        let is_owner =
                            owner_login.is_some_and(|l| l.eq_ignore_ascii_case(&pr.author_login));
                        let approved = pr
                            .review_decision
                            .as_deref()
                            .is_some_and(|r| r.eq_ignore_ascii_case("APPROVED"));
                        if approved
                            && pr.check_rollup == CheckRollupState::Passing
                            && pr.state == ChangeRequestState::Open
                        {
                            highlights.prs_ready_to_merge.push(item.clone());
                        }
                        if !is_owner
                            && pr.state == ChangeRequestState::Open
                            && pr
                                .review_decision
                                .as_deref()
                                .is_none_or(|r| r.eq_ignore_ascii_case("REVIEW_REQUIRED"))
                        {
                            highlights.prs_awaiting_review.push(item);
                        }
                    }
                }
            } else if entity_kind == "issue_list"
                && let Ok(page) = serde_json::from_str::<IssuePage>(&payload)
            {
                for issue in page.items {
                    if !issue.state.eq_ignore_ascii_case("open") {
                        continue;
                    }
                    let repo_name = issue.repo.full_name();
                    if !seen_issues.insert((repo_name.clone(), issue.number)) {
                        continue;
                    }
                    let assigned = match owner_login {
                        Some(login) => {
                            issue.assignees.is_empty()
                                || issue
                                    .assignees
                                    .iter()
                                    .any(|a| a.eq_ignore_ascii_case(login))
                        }
                        None => true,
                    };
                    if assigned {
                        highlights.assigned_open_issues.push(BotTodayForgeItem {
                            repo: repo_name,
                            number: issue.number,
                            title: issue.title,
                            html_url: Some(issue.html_url),
                            status: Some(issue.state),
                        });
                    }
                }
            }
        }

        highlights.assigned_open_issues.truncate(10);
        highlights.prs_awaiting_review.truncate(10);
        highlights.prs_ready_to_merge.truncate(10);
        highlights.failing_ci_prs.truncate(10);
        Ok(highlights)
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
        Self::close_guard_blocking_reasons(item).is_empty()
    }

    /// Returns human-readable descriptions of any open linked PRs or Issues
    /// blocking silent closure of a `BotItem` (§7.2.4).
    pub fn close_guard_blocking_reasons(item: &BotItem) -> Vec<String> {
        let mut reasons = Vec::new();
        for pr in &item.linked_pr_refs {
            let state = pr.state.as_deref().unwrap_or("open");
            if !state.eq_ignore_ascii_case("merged") {
                reasons.push(format!("PR {}#{} is still {}", pr.repo, pr.number, state));
            }
        }
        for issue in &item.linked_issue_refs {
            let state = issue.state.as_deref().unwrap_or("open");
            if !state.eq_ignore_ascii_case("closed") {
                reasons.push(format!(
                    "Issue {}#{} is still {}",
                    issue.repo, issue.number, state
                ));
            }
        }
        reasons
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
                    // Conservatively attribute CHANGES_REQUESTED without an explicit
                    // comment author to an external reviewer so `watch_pr` escalates
                    // to `NeedsYou` rather than misclassifying it as an owner comment.
                    Some(BotPrWatchSignal::ReviewComment {
                        author_login: "external-reviewer".to_string(),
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

    /// Rich detail-level PR watch evaluator (§7.2.3 & §5.3):
    /// detects newly arrived timeline/review comments newer than `since_ms` while
    /// strictly filtering out comments carrying a `vibex-op` marker (self-comment loop
    /// prevention) and preserving the true `author_login` so `watch_pr` enforces the
    /// Owner-vs-External reviewer boundary.
    pub fn evaluate_pr_watch_detail(
        detail: &ChangeRequestDetail,
        active_bot_login: Option<&str>,
        since_ms: i64,
        ci_failures_tail: Option<String>,
    ) -> Option<BotPrWatchSignal> {
        // Terminal or hard-failure states take priority.
        if matches!(
            detail.summary.state,
            ChangeRequestState::Merged | ChangeRequestState::Closed
        ) {
            return Self::build_pr_watch_signal(&detail.summary, ci_failures_tail);
        }

        // Check for newly arrived review thread comments or timeline comments after `since_ms`.
        let mut newest_comment: Option<(i64, String, String)> = None;
        for c in &detail.timeline_comments {
            if c.created_at_ms <= since_ms {
                continue;
            }
            if extract_op_marker(&c.body).is_some() {
                continue;
            }
            if active_bot_login.is_some_and(|bot| bot.eq_ignore_ascii_case(&c.author_login)) {
                continue;
            }
            if newest_comment
                .as_ref()
                .is_none_or(|(ts, _, _)| c.created_at_ms > *ts)
            {
                newest_comment = Some((c.created_at_ms, c.author_login.clone(), c.body.clone()));
            }
        }
        for thread in &detail.review_threads {
            if thread.is_resolved {
                continue;
            }
            for c in &thread.comments {
                if c.created_at_ms <= since_ms {
                    continue;
                }
                if extract_op_marker(&c.body).is_some() {
                    continue;
                }
                if active_bot_login.is_some_and(|bot| bot.eq_ignore_ascii_case(&c.author_login)) {
                    continue;
                }
                let loc = match thread.line {
                    Some(l) => format!("{}:{l}", thread.path),
                    None => thread.path.clone(),
                };
                if newest_comment
                    .as_ref()
                    .is_none_or(|(ts, _, _)| c.created_at_ms > *ts)
                {
                    newest_comment = Some((
                        c.created_at_ms,
                        c.author_login.clone(),
                        format!("[{loc}] {}", c.body),
                    ));
                }
            }
        }

        if let Some((_, author_login, body)) = newest_comment {
            return Some(BotPrWatchSignal::ReviewComment { author_login, body });
        }

        Self::build_pr_watch_signal(&detail.summary, ci_failures_tail)
    }

    /// Runs an opt-in scheduled pre-review triage pass (§7.2.6) for open
    /// review-requested PRs in `workspace_id`.
    ///
    /// Safety invariants:
    /// - Strictly skips external forks (`is_cross_repository == true`) per §5.3.
    /// - Honors the rate-limit breaker: aborts gracefully without retrying when
    ///   stale/rate-limited.
    /// - Creates **local review drafts only** (`add_review_draft`) — NEVER submits
    ///   `--approve` or posts externally.
    /// - Idempotent per `(repo_key, pr_number, head_sha)`.
    pub async fn run_pre_review_triage(
        &self,
        workspace_id: &WorkspaceId,
        max_prs: usize,
    ) -> VibexResult<PreReviewTriageReport> {
        let (readiness, _caps, repo_opt) = self.probe_readiness(workspace_id).await?;
        let Some(repo) = repo_opt else {
            return Ok(PreReviewTriageReport {
                repo_key: String::new(),
                repo_full_name: String::new(),
                triaged: Vec::new(),
                skipped_external_forks: 0,
                skipped_drafts: 0,
                skipped_already_triaged: 0,
                rate_limited: false,
                skipped_reason: Some("no forge repository bound to workspace".to_string()),
            });
        };
        let repo_key = repo.repo_key();
        let repo_full_name = repo.full_name();
        if !readiness.is_ready() {
            return Ok(PreReviewTriageReport {
                repo_key,
                repo_full_name,
                triaged: Vec::new(),
                skipped_external_forks: 0,
                skipped_drafts: 0,
                skipped_already_triaged: 0,
                rate_limited: false,
                skipped_reason: Some(format!("forge provider not ready: {:?}", readiness)),
            });
        }

        let limit = max_prs.clamp(1, 20) as u32;
        let page = match self
            .list_change_requests(ChangeRequestListQuery {
                workspace_id: Some(workspace_id.clone()),
                repo: Some(repo.clone()),
                state: Some("open".to_string()),
                author: None,
                review_requested: true,
                search: None,
                limit,
                cursor: None,
            })
            .await
        {
            Ok(page) => page,
            Err(err) if is_rate_limit_error(&err) => {
                return Ok(PreReviewTriageReport {
                    repo_key,
                    repo_full_name,
                    triaged: Vec::new(),
                    skipped_external_forks: 0,
                    skipped_drafts: 0,
                    skipped_already_triaged: 0,
                    rate_limited: true,
                    skipped_reason: Some(err.message),
                });
            }
            Err(err) => return Err(err),
        };

        if page.stale {
            return Ok(PreReviewTriageReport {
                repo_key,
                repo_full_name,
                triaged: Vec::new(),
                skipped_external_forks: 0,
                skipped_drafts: 0,
                skipped_already_triaged: 0,
                rate_limited: true,
                skipped_reason: Some(
                    "skipped pre-review triage while rate-limit breaker / stale fallback is active"
                        .to_string(),
                ),
            });
        }

        let mut report = PreReviewTriageReport {
            repo_key: repo_key.clone(),
            repo_full_name: repo_full_name.clone(),
            triaged: Vec::new(),
            skipped_external_forks: 0,
            skipped_drafts: 0,
            skipped_already_triaged: 0,
            rate_limited: false,
            skipped_reason: None,
        };

        for pr in page.items.into_iter().take(limit as usize) {
            if let Some(skip_reason) = should_skip_pr_for_pre_review_triage(&pr) {
                match skip_reason {
                    PreReviewTriageSkip::ExternalFork => report.skipped_external_forks += 1,
                    PreReviewTriageSkip::Draft => report.skipped_drafts += 1,
                }
                continue;
            }

            let existing_drafts = self
                .list_review_drafts(&repo_key, pr.number)
                .unwrap_or_default();
            if has_existing_pre_review_triage_draft(&existing_drafts, &pr.head_sha) {
                report.skipped_already_triaged += 1;
                continue;
            }

            let review_outcome = match self
                .run_ai_pr_review(RunAiPrReviewInput {
                    workspace_id: Some(workspace_id.clone()),
                    repo: Some(repo.clone()),
                    pr_number: pr.number,
                    strictness: Some(ReviewStrictness::Standard),
                    publish_mode: Some(AutomationRuleMode::DraftOrAsk),
                    force_re_review: false,
                    changed_files_filter: Vec::new(),
                })
                .await
            {
                Ok(outcome) => outcome,
                Err(err) if is_rate_limit_error(&err) => {
                    report.rate_limited = true;
                    report.skipped_reason = Some(err.message);
                    break;
                }
                Err(_) => continue,
            };

            if review_outcome.skipped_reason.as_deref() == Some("already_reviewed_head_sha") {
                report.skipped_already_triaged += 1;
                continue;
            }

            let draft_id = review_outcome
                .staged_draft_ids
                .first()
                .cloned()
                .unwrap_or_default();

            report.triaged.push(PreReviewTriageItem {
                pr_number: pr.number,
                title: pr.title,
                head_sha: pr.head_sha,
                html_url: pr.html_url,
                draft_id,
                changed_files: pr.changed_files as usize,
                summary_line: review_outcome.summary,
            });
        }

        Ok(report)
    }

    // -----------------------------------------------------------------------
    // M4: Real AI Deep PR Review & PR Description / Change Readiness Drafting
    // -----------------------------------------------------------------------

    pub async fn run_ai_pr_review(
        &self,
        input: RunAiPrReviewInput,
    ) -> VibexResult<AiPrReviewOutcome> {
        crate::forge_review::run_ai_pr_review(self, input).await
    }

    pub async fn draft_change_request_description(
        &self,
        input: DraftChangeRequestInput,
    ) -> VibexResult<DraftChangeRequestOutcome> {
        crate::forge_review::draft_change_request_description(self, input).await
    }

    // -----------------------------------------------------------------------
    // M5: Steward Workflow Queries
    // -----------------------------------------------------------------------

    pub fn list_steward_workflows(
        &self,
        repo_key: Option<&str>,
        active_only: bool,
        limit: u32,
    ) -> VibexResult<Vec<ForgeStewardWorkflow>> {
        let conn = open_database(&self.inner.db_path)?;
        ForgeStewardRepository::list_workflows(&conn, repo_key, active_only, limit)
    }

    // -----------------------------------------------------------------------
    // Internal Helpers
    // -----------------------------------------------------------------------

    async fn try_reconcile_ledger_entry(
        &self,
        entry: &vibex_core::ForgeActionLedgerEntry,
        repo: &ForgeRepoRef,
        entity_kind: ForgeEntityKind,
        ctx: &ForgeCallContext,
    ) -> ReconcileOutcome {
        let Ok(provider) = self.inner.registry.get(repo.kind) else {
            return ReconcileOutcome::StillUnknown;
        };
        let Some(cr) = provider.change_requests() else {
            return ReconcileOutcome::StillUnknown;
        };

        // 1. Marker-based reconciliation for comment / review / create operations.
        if let Ok(Some(reconciled)) = cr
            .reconcile_marker(
                repo,
                entity_kind,
                entry.entity_number,
                &entry.op_marker,
                ctx,
            )
            .await
        {
            let ref_json = serde_json::json!({ "htmlUrl": reconciled.html_url }).to_string();
            if let Ok(conn) = open_database(&self.inner.db_path) {
                let _ = ForgeRepository::mark_action_committed(
                    &conn,
                    &entry.idempotency_key,
                    reconciled.entity_number,
                    Some(&ref_json),
                );
            }
            return ReconcileOutcome::Committed(ForgeActionReceipt {
                idempotency_key: entry.idempotency_key.clone(),
                state: ForgeActionState::Committed,
                replayed: true,
                entity_number: reconciled.entity_number,
                html_url: reconciled.html_url,
                message: reconciled.message,
            });
        }

        // 2. State-based reconciliation for merge_pr / close_pr operations.
        if matches!(entry.action_kind.as_str(), "merge_pr" | "close_pr")
            && let Some(pr_num) = entry.entity_number
            && let Ok(detail) = cr.get_change_request_detail(repo, pr_num, ctx).await
        {
            let expected_committed = match entry.action_kind.as_str() {
                "merge_pr" => detail.summary.state == ChangeRequestState::Merged,
                "close_pr" => detail.summary.state == ChangeRequestState::Closed,
                _ => false,
            };
            if expected_committed {
                let ref_json =
                    serde_json::json!({ "htmlUrl": detail.summary.html_url }).to_string();
                if let Ok(conn) = open_database(&self.inner.db_path) {
                    let _ = ForgeRepository::mark_action_committed(
                        &conn,
                        &entry.idempotency_key,
                        Some(pr_num),
                        Some(&ref_json),
                    );
                }
                return ReconcileOutcome::Committed(ForgeActionReceipt {
                    idempotency_key: entry.idempotency_key.clone(),
                    state: ForgeActionState::Committed,
                    replayed: true,
                    entity_number: Some(pr_num),
                    html_url: Some(detail.summary.html_url),
                    message: Some(format!(
                        "Reconciled {} state from remote repository",
                        entry.action_kind
                    )),
                });
            }
            if matches!(
                detail.summary.state,
                ChangeRequestState::Open | ChangeRequestState::Draft
            ) {
                if let Ok(conn) = open_database(&self.inner.db_path) {
                    let _ = ForgeRepository::mark_action_not_executed(
                        &conn,
                        &entry.idempotency_key,
                        "reconciled as not executed: remote PR is still open",
                    );
                }
                return ReconcileOutcome::NotExecuted;
            }
        }

        ReconcileOutcome::StillUnknown
    }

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
                match self
                    .try_reconcile_ledger_entry(&entry, repo, entity_kind, ctx_base)
                    .await
                {
                    ReconcileOutcome::Committed(receipt) => return Ok(receipt),
                    ReconcileOutcome::NotExecuted => {
                        return Err(VibexError::conflict(
                            "forge_action_reconciled_not_executed",
                            "reconciled previous attempt as not executed; retry with a fresh idempotency key",
                        ));
                    }
                    ReconcileOutcome::StillUnknown => {
                        return Err(VibexError::conflict(
                            "forge_action_unknown_outcome",
                            "previous attempt had an unknown outcome; verify remote state before retrying",
                        ));
                    }
                }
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
        let explicit_repo = explicit_repo.map(|mut repo| {
            let normalized_host = normalize_forge_host(&repo.host);
            if normalized_host != repo.host {
                repo.host = normalized_host;
                repo.kind = infer_forge_kind(&repo.host);
            }
            repo
        });
        if let Some(ws_id) = workspace_id {
            let binding = self.resolve_workspace_binding(ws_id).await?;
            let repo = explicit_repo.unwrap_or(binding.repo);
            if let Some(steward_ctx) = self.resolve_steward_call_context(&repo).await? {
                return Ok((repo, steward_ctx));
            }
            let ctx = ForgeCallContext {
                account_login: binding.account_login,
                ephemeral_token: None,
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
        if let Some(steward_ctx) = self.resolve_steward_call_context(&repo).await? {
            return Ok((repo, steward_ctx));
        }
        Ok((repo, ForgeCallContext::default()))
    }

    async fn call_context_for_workspace(&self, workspace_id: &WorkspaceId) -> ForgeCallContext {
        if let Ok(conn) = open_database(&self.inner.db_path)
            && let Ok(Some(binding)) = ForgeRepository::get_workspace_binding(&conn, workspace_id)
        {
            return ForgeCallContext {
                account_login: binding.account_login,
                ephemeral_token: None,
                op_marker: None,
            };
        }
        ForgeCallContext::default()
    }

    pub fn bound_account_login_for_repo(&self, repo: &ForgeRepoRef) -> Option<String> {
        let conn = open_database(&self.inner.db_path).ok()?;
        ForgeRepository::find_account_login_for_repo(&conn, &repo.host, &repo.owner, &repo.name)
            .ok()
            .flatten()
    }

    /// Returns the effective actor login used by automated Steward actions on
    /// `repo` (`<slug>[bot]` when configured with a GitHub App, otherwise the
    /// steward/workspace `account_login`).
    pub fn effective_steward_actor_login_for_repo(&self, repo: &ForgeRepoRef) -> Option<String> {
        if let Ok(Some(steward)) = self.get_repo_steward(&repo.repo_key())
            && let Some(actor) = steward.effective_bot_actor_login()
        {
            return Some(actor.to_string());
        }
        self.bound_account_login_for_repo(repo)
    }

    /// Resolves the [`RepoStewardBinding`] governing `workspace_id`, checking
    /// both a direct workspace Forge binding and the workspace's parent project
    /// (so isolated Bot-managed worktrees inherit their project's Steward).
    pub fn steward_binding_for_workspace(
        &self,
        workspace_id: &WorkspaceId,
    ) -> VibexResult<Option<RepoStewardBinding>> {
        let conn = open_database(&self.inner.db_path)?;
        if let Some(ws_binding) = ForgeRepository::get_workspace_binding(&conn, workspace_id)?
            && let Some(steward) = self.get_repo_steward(&ws_binding.repo.repo_key())?
        {
            return Ok(Some(steward));
        }
        if let Some((_, ws)) = WorkspaceRepository::get(&conn, workspace_id)? {
            let stewards = self.list_repo_stewards()?;
            if let Some(steward) = stewards
                .into_iter()
                .find(|b| b.primary_project_id.as_ref() == Some(&ws.project_id))
            {
                return Ok(Some(steward));
            }
        }
        Ok(None)
    }

    /// Mints or returns a cached 1-hour GitHub App installation access token
    /// (`ghs_...`) for `repo`'s Repo Steward, used by the `--forge-git-credential`
    /// loopback helper for Bot worker `git push` / `git fetch`.
    pub async fn mint_steward_github_app_token_for_repo(
        &self,
        repo: &ForgeRepoRef,
    ) -> VibexResult<(String, String)> {
        let Some(ctx) = self
            .for_steward()
            .resolve_steward_call_context(repo)
            .await?
        else {
            return Err(VibexError::permission(
                "forge_steward_github_app_not_configured",
                format!(
                    "repository '{}' does not have a GitHub App Steward identity configured",
                    repo.repo_key()
                ),
            ));
        };
        let bot_login = ctx
            .account_login
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                VibexError::validation(
                    "forge_steward_bot_login_missing",
                    "GitHub App steward binding is missing bot login",
                )
            })?;
        let token = ctx
            .ephemeral_token
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                VibexError::validation(
                    "forge_steward_token_missing",
                    "GitHub App installation token could not be minted",
                )
            })?;
        Ok((bot_login, token))
    }

    #[cfg(test)]
    pub(crate) async fn seed_github_app_token_for_test(
        &self,
        app_profile_id: &str,
        installation_id: u64,
        repo_name: &str,
        token: &str,
    ) {
        self.inner
            .github_app_cache
            .put(
                app_profile_id,
                installation_id,
                Some(repo_name),
                vibex_forge::MintedInstallationToken {
                    token: token.to_string(),
                    expires_at_ms: unix_timestamp_ms() + 30 * 60 * 1_000,
                },
            )
            .await;
    }

    async fn resolve_steward_call_context(
        &self,
        repo: &ForgeRepoRef,
    ) -> VibexResult<Option<ForgeCallContext>> {
        if !self.use_steward_identity || repo.kind != ForgeKind::GitHub {
            return Ok(None);
        }
        let binding = self.get_repo_steward(&repo.repo_key())?;
        let Some(StewardAuthIdentity::GitHubApp {
            app_profile_id,
            installation_id,
            bot_login,
            ..
        }) = binding.map(|b| b.auth_identity)
        else {
            return Ok(None);
        };

        let now_ms = unix_timestamp_ms();
        let token = if let Some(cached) = self
            .inner
            .github_app_cache
            .get_valid(&app_profile_id, installation_id, Some(&repo.name), now_ms)
            .await
        {
            cached.token
        } else {
            let profile = {
                let conn = open_database(&self.inner.db_path)?;
                ForgeStewardRepository::get_github_app_profile(&conn, &app_profile_id)?
            }
            .ok_or_else(|| {
                VibexError::validation(
                    "forge_github_app_profile_missing",
                    format!(
                        "Repo Steward GitHub App profile '{app_profile_id}' is missing; reconfigure Steward identity in Repo Hub"
                    ),
                )
            })?;
            let pem = load_github_app_pem_secret(&profile)?;
            let minted = self
                .inner
                .github_app_client
                .mint_installation_token(
                    &profile.host,
                    profile.app_id,
                    &pem,
                    installation_id,
                    Some(&repo.name),
                )
                .await
                .map_err(ForgeError::into_vibex_error)?;
            let tok = minted.token.clone();
            self.inner
                .github_app_cache
                .put(&app_profile_id, installation_id, Some(&repo.name), minted)
                .await;
            tok
        };

        Ok(Some(ForgeCallContext {
            account_login: Some(bot_login),
            ephemeral_token: Some(token),
            op_marker: None,
        }))
    }

    async fn call_context_for_repo(&self, repo: &ForgeRepoRef) -> VibexResult<ForgeCallContext> {
        if let Some(steward_ctx) = self.resolve_steward_call_context(repo).await? {
            return Ok(steward_ctx);
        }
        Ok(ForgeCallContext {
            account_login: self.bound_account_login_for_repo(repo),
            ephemeral_token: None,
            op_marker: None,
        })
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

    fn load_fresh_cached<T: serde::de::DeserializeOwned>(
        &self,
        repo_key: &str,
        entity_kind: &str,
        entity_key: &str,
    ) -> Option<T> {
        let conn = open_database(&self.inner.db_path).ok()?;
        let snap =
            ForgeRepository::get_snapshot(&conn, repo_key, entity_kind, entity_key).ok()??;
        if snap.is_expired(unix_timestamp_ms()) {
            return None;
        }
        serde_json::from_str(&snap.payload_json).ok()
    }

    fn save_snapshot<T: serde::Serialize>(
        &self,
        repo_key: &str,
        entity_kind: &str,
        entity_key: &str,
        value: &T,
        ttl_ms: i64,
    ) {
        if let Ok(json) = serde_json::to_string(value)
            && let Ok(conn) = open_database(&self.inner.db_path)
        {
            let _ = ForgeRepository::put_snapshot(
                &conn,
                repo_key,
                entity_kind,
                entity_key,
                &json,
                ttl_ms,
            );
        }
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

enum ReconcileOutcome {
    Committed(ForgeActionReceipt),
    NotExecuted,
    StillUnknown,
}

/// Parses `gh pr checkout/edit/view/create <num>`, `glab mr ...`, `tea pr ...`, or
/// `gh issue view/edit <num>` commands into `(ForgeEntityKind, number)` (§7.1.1).
pub(crate) fn parse_forge_cli_command_target(command: &str) -> Option<(ForgeEntityKind, u64)> {
    let tokens: Vec<&str> = command.split_whitespace().collect();
    if tokens.len() < 3 {
        return None;
    }
    let mut i = 0;
    while i + 2 < tokens.len() {
        let bin = tokens[i]
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(tokens[i])
            .trim_end_matches(".exe");
        let group = tokens[i + 1];
        let sub = tokens[i + 2];
        let entity_kind = match (bin, group) {
            ("gh", "pr") | ("glab", "mr") | ("tea", "pr" | "pulls") => Some(ForgeEntityKind::Pr),
            ("gh", "issue") | ("glab", "issue") | ("tea", "issue" | "issues") => {
                Some(ForgeEntityKind::Issue)
            }
            _ => None,
        };
        if let Some(kind) = entity_kind
            && matches!(
                sub,
                "checkout" | "co" | "edit" | "view" | "create" | "merge" | "comment" | "review"
            )
        {
            for arg in &tokens[i + 3..] {
                if arg.starts_with('-') {
                    continue;
                }
                let cleaned = arg.trim_start_matches('#');
                if let Ok(num) = cleaned.parse::<u64>()
                    && num > 0
                {
                    return Some((kind, num));
                }
                // Also match full URLs like https://github.com/org/repo/pull/418
                if let Some(last) = arg.rsplit('/').next()
                    && let Ok(num) = last.parse::<u64>()
                    && num > 0
                {
                    return Some((kind, num));
                }
            }
        }
        i += 1;
    }
    None
}

fn parse_repo_key_for_reconcile(repo_key: &str) -> Option<ForgeRepoRef> {
    let mut parts = repo_key.splitn(3, '/');
    let host = parts.next()?.trim().to_ascii_lowercase();
    let owner = parts.next()?.trim().to_string();
    let name = parts.next()?.trim().to_string();
    if host.is_empty() || owner.is_empty() || name.is_empty() {
        return None;
    }
    let kind = vibex_forge::infer_forge_kind(&host);
    Some(ForgeRepoRef {
        kind,
        host,
        owner,
        name,
        remote_name: "origin".to_string(),
    })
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
            A::ListCiRunJobs {
                workspace_id,
                repo,
                run_id,
            } => encode(serde_json::to_value(
                self.list_ci_run_jobs(workspace_id.as_ref(), repo, run_id)
                    .await?,
            )),
            A::GetFailedLogTail {
                workspace_id,
                repo,
                run_id,
                max_bytes,
            } => encode(serde_json::to_value(
                self.get_failed_log_tail(workspace_id.as_ref(), repo, run_id, max_bytes)
                    .await?,
            )),
            A::ListWorkflows { workspace_id, repo } => encode(serde_json::to_value(
                self.list_workflows(workspace_id.as_ref(), repo).await?,
            )),
            A::ListCheckAnnotations {
                workspace_id,
                repo,
                run_id,
            } => encode(serde_json::to_value(
                self.list_check_annotations(workspace_id.as_ref(), repo, run_id)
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
            A::GetRelease {
                workspace_id,
                repo,
                tag_name,
            } => encode(serde_json::to_value(
                self.get_release(workspace_id.as_ref(), repo, &tag_name)
                    .await?,
            )),
            A::ListProjectBoards {
                workspace_id,
                repo,
                limit,
            } => encode(serde_json::to_value(
                self.list_project_boards(workspace_id.as_ref(), repo, limit)
                    .await?,
            )),
            A::ListRepoLabels { workspace_id, repo } => encode(serde_json::to_value(
                self.list_repo_labels(workspace_id.as_ref(), repo).await?,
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
            A::ReplyReviewThread {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.reply_review_thread(&idempotency_key, input).await?,
            )),
            A::SetReviewThreadResolved {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.set_review_thread_resolved(&idempotency_key, input)
                    .await?,
            )),
            A::MergeChangeRequest {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.merge_change_request(&idempotency_key, input).await?,
            )),
            A::CloseChangeRequest {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.close_change_request(&idempotency_key, input).await?,
            )),
            A::PostComment {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.post_comment(&idempotency_key, input).await?,
            )),
            A::AddReaction {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.add_reaction(&idempotency_key, input).await?,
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
            A::DispatchWorkflow {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.dispatch_workflow(&idempotency_key, input).await?,
            )),
            A::CancelCiRun {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.cancel_ci_run(&idempotency_key, input).await?,
            )),
            A::TriageCiRun { input } => {
                encode(serde_json::to_value(self.triage_ci_run(input).await?))
            }
            A::CreateReleaseDraft {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.create_release_draft(&idempotency_key, input).await?,
            )),
            A::UpdateForgeEntity {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.update_forge_entity(&idempotency_key, input).await?,
            )),
            A::SetIssueState {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.set_issue_state(&idempotency_key, input).await?,
            )),
            A::UpdateProjectItemStatus {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.update_project_item_status(&idempotency_key, input)
                    .await?,
            )),
            A::AddProjectDraftIssue {
                idempotency_key,
                input,
            } => encode(serde_json::to_value(
                self.add_project_draft_issue(&idempotency_key, input)
                    .await?,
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
            A::PreviewPr { input } => encode(serde_json::to_value(self.preview_pr(input).await?)),
            A::TeardownPrPreview { input } => {
                self.teardown_pr_preview(input)?;
                Ok(serde_json::Value::Null)
            }
            A::ReconcileUnknownLedger => encode(serde_json::to_value(
                self.reconcile_unknown_ledger_entries().await?,
            )),
            A::ListRepoStewards => encode(serde_json::to_value(self.list_repo_stewards()?)),
            A::BindRepoSteward { input } => {
                encode(serde_json::to_value(self.bind_repo_steward(input)?))
            }
            A::UnbindRepoSteward { repo_key } => {
                encode(serde_json::to_value(self.unbind_repo_steward(&repo_key)?))
            }
            A::SetRepoStewardEnabled { repo_key, enabled } => encode(serde_json::to_value(
                self.set_repo_steward_enabled(&repo_key, enabled)?,
            )),
            A::SetBotRepoGrant { input } => {
                encode(serde_json::to_value(self.set_bot_repo_grant(input)?))
            }
            A::ListBotRepoGrants { bot_id } => encode(serde_json::to_value(
                self.list_bot_repo_grants(bot_id.as_ref())?,
            )),
            A::ListAutomationRuns { repo_key, limit } => encode(serde_json::to_value(
                self.list_automation_runs(repo_key.as_deref(), limit)?,
            )),
            A::RunAiPrReview { input } => {
                encode(serde_json::to_value(self.run_ai_pr_review(input).await?))
            }
            A::DraftChangeRequestDescription { input } => encode(serde_json::to_value(
                self.draft_change_request_description(input).await?,
            )),
            A::ListStewardWorkflows {
                repo_key,
                active_only,
                limit,
            } => encode(serde_json::to_value(self.list_steward_workflows(
                repo_key.as_deref(),
                active_only,
                limit,
            )?)),
            A::ListGitHubAppProfiles => {
                encode(serde_json::to_value(self.list_github_app_profiles()?))
            }
            A::SaveGitHubAppProfile { input } => encode(serde_json::to_value(
                self.save_github_app_profile(input).await?,
            )),
            A::DeleteGitHubAppProfile { profile_id } => encode(serde_json::to_value(
                self.delete_github_app_profile(&profile_id).await?,
            )),
            A::ResolveGitHubAppInstallation { profile_id, repo } => encode(serde_json::to_value(
                self.resolve_github_app_installation(&profile_id, &repo)
                    .await?,
            )),
        }
    }
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(trimmed)
}

const MAX_PEM_FILE_BYTES: u64 = 64 * 1024;

fn pem_too_large_error(max_bytes: usize) -> VibexError {
    let message = if max_bytes as u64 == MAX_PEM_FILE_BYTES {
        "private key file exceeds 64 KiB limit".to_string()
    } else {
        format!("private key file exceeds {max_bytes} byte limit")
    };
    VibexError::validation("forge_github_app_pem_too_large", message)
}

fn read_github_app_pem_file_bounded(
    path: &std::path::Path,
    max_bytes: usize,
) -> VibexResult<String> {
    use std::io::Read as _;

    let max_bytes_u64 = max_bytes as u64;
    let pre_meta = std::fs::metadata(path).map_err(|err| {
        VibexError::validation(
            "forge_github_app_pem_read_failed",
            format!(
                "failed to read private key file '{}': {err}",
                path.display()
            ),
        )
    })?;
    if !pre_meta.is_file() {
        return Err(VibexError::validation(
            "forge_github_app_pem_not_file",
            format!(
                "private key path '{}' is not a regular file",
                path.display()
            ),
        ));
    }
    if pre_meta.len() > max_bytes_u64 {
        return Err(pem_too_large_error(max_bytes));
    }

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }

    let file = options.open(path).map_err(|err| {
        #[cfg(unix)]
        if matches!(err.raw_os_error(), Some(libc::EISDIR | libc::ENXIO)) {
            return VibexError::validation(
                "forge_github_app_pem_not_file",
                format!(
                    "private key path '{}' is not a regular file",
                    path.display()
                ),
            );
        }
        VibexError::validation(
            "forge_github_app_pem_read_failed",
            format!(
                "failed to read private key file '{}': {err}",
                path.display()
            ),
        )
    })?;

    let opened_meta = file.metadata().map_err(|err| {
        VibexError::validation(
            "forge_github_app_pem_read_failed",
            format!(
                "failed to read private key file '{}': {err}",
                path.display()
            ),
        )
    })?;
    if !opened_meta.is_file() {
        return Err(VibexError::validation(
            "forge_github_app_pem_not_file",
            format!(
                "private key path '{}' is not a regular file",
                path.display()
            ),
        ));
    }
    if opened_meta.len() > max_bytes_u64 {
        return Err(pem_too_large_error(max_bytes));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (pre_meta.dev(), pre_meta.ino()) != (opened_meta.dev(), opened_meta.ino()) {
            return Err(VibexError::validation(
                "forge_github_app_pem_read_failed",
                format!(
                    "failed to read private key file '{}': file changed while opening",
                    path.display()
                ),
            ));
        }
    }

    let initial_cap = usize::try_from(opened_meta.len().min(max_bytes_u64)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take(max_bytes_u64.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| {
            VibexError::validation(
                "forge_github_app_pem_read_failed",
                format!(
                    "failed to read private key file '{}': {err}",
                    path.display()
                ),
            )
        })?;
    if bytes.len() as u64 > max_bytes_u64 {
        return Err(pem_too_large_error(max_bytes));
    }

    String::from_utf8(bytes).map_err(|err| {
        VibexError::validation(
            "forge_github_app_pem_read_failed",
            format!(
                "failed to read private key file '{}': {err}",
                path.display()
            ),
        )
    })
}

fn load_github_app_pem_secret(profile: &ForgeGitHubAppProfile) -> VibexResult<String> {
    vibex_config_switch::secrets::resolve_provider_secret_reference(
        profile.secret_backend,
        ProviderSecretSetupState::Available,
        &profile.private_key_secret_ref,
    )?
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty())
    .ok_or_else(|| {
        VibexError::validation(
            "forge_github_app_pem_missing",
            format!(
                "private key for GitHub App '{}' is missing from the host secret store; re-import the .pem key in Repo Hub",
                profile.bot_login
            ),
        )
    })
}

pub const PRE_REVIEW_TRIAGE_DRAFT_PREFIX: &str = "[Pre-Review Triage]";

/// One PR triaged during an opt-in scheduled pre-review pass (§7.2.6).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreReviewTriageItem {
    pub pr_number: u64,
    pub title: String,
    pub head_sha: String,
    pub html_url: String,
    pub draft_id: String,
    pub changed_files: usize,
    pub summary_line: String,
}

/// Summary report returned by [`ForgeHandle::run_pre_review_triage`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreReviewTriageReport {
    pub repo_key: String,
    pub repo_full_name: String,
    pub triaged: Vec<PreReviewTriageItem>,
    pub skipped_external_forks: u32,
    pub skipped_drafts: u32,
    pub skipped_already_triaged: u32,
    pub rate_limited: bool,
    pub skipped_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreReviewTriageSkip {
    ExternalFork,
    Draft,
}

fn should_skip_pr_for_pre_review_triage(pr: &ChangeRequestSummary) -> Option<PreReviewTriageSkip> {
    if pr.is_cross_repository {
        return Some(PreReviewTriageSkip::ExternalFork);
    }
    if pr.state == ChangeRequestState::Draft {
        return Some(PreReviewTriageSkip::Draft);
    }
    None
}

fn has_existing_pre_review_triage_draft(drafts: &[ForgeReviewDraft], head_sha: &str) -> bool {
    drafts.iter().any(|draft| {
        draft.head_sha == head_sha
            && (draft.body.starts_with(PRE_REVIEW_TRIAGE_DRAFT_PREFIX)
                || draft
                    .body
                    .starts_with(crate::forge_review::AI_REVIEW_DRAFT_PREFIX))
    })
}

fn is_rate_limit_error(err: &VibexError) -> bool {
    err.code.contains("rate_limit")
        || err.message.to_ascii_lowercase().contains("rate limit")
        || err.message.to_ascii_lowercase().contains("secondary rate")
}

#[cfg(test)]
fn build_pre_review_triage_note(pr: &ChangeRequestSummary, diff_files: &[ForgeDiffFile]) -> String {
    let total_add: u32 = diff_files.iter().map(|f| f.additions).sum();
    let total_del: u32 = diff_files.iter().map(|f| f.deletions).sum();
    let short_sha: String = pr.head_sha.chars().take(7).collect();
    let ci_label = match pr.check_rollup {
        CheckRollupState::Passing => "passing",
        CheckRollupState::Failing => "failing",
        CheckRollupState::Pending => "pending",
        CheckRollupState::Cancelled => "cancelled",
        CheckRollupState::None => "none",
    };
    let mergeable_label = pr.mergeable.as_deref().unwrap_or("unknown");

    let mut lines = vec![format!(
        "{PRE_REVIEW_TRIAGE_DRAFT_PREFIX} PR #{} ({} -> {}, head `{}`): {} files (+{} / -{}), CI: {}, mergeable: {}",
        pr.number,
        pr.head_ref,
        pr.base_ref,
        short_sha,
        diff_files.len(),
        total_add,
        total_del,
        ci_label,
        mergeable_label,
    )];

    if !diff_files.is_empty() {
        let top_files: Vec<String> = diff_files
            .iter()
            .take(5)
            .map(|f| format!("- `{}` (+{} / -{})", f.path, f.additions, f.deletions))
            .collect();
        lines.push("Top modified files:".to_string());
        lines.extend(top_files);
    }

    lines.push(
        "Local pre-review note only — human review is required before commenting or approving."
            .to_string(),
    );
    lines.join("\n")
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

    #[test]
    fn pre_review_triage_skips_external_forks_drafts_and_duplicates() {
        let mut pr = ChangeRequestSummary {
            repo: ForgeRepoRef {
                kind: ForgeKind::GitHub,
                host: "github.com".to_string(),
                owner: "vibex-ai".to_string(),
                name: "vibex".to_string(),
                remote_name: "origin".to_string(),
            },
            number: 512,
            title: "Add safe pre-review triage".to_string(),
            state: ChangeRequestState::Open,
            author_login: "contributor".to_string(),
            head_ref: "feat/triage".to_string(),
            head_sha: "abcdef1234567890".to_string(),
            base_ref: "main".to_string(),
            is_cross_repository: true,
            mergeable: Some("MERGEABLE".to_string()),
            check_rollup: CheckRollupState::Passing,
            checks_passed: 0,
            checks_total: 0,
            review_decision: Some("REVIEW_REQUIRED".to_string()),
            comment_count: 0,
            unresolved_thread_count: 0,
            additions: 42,
            deletions: 5,
            changed_files: 1,
            updated_at_ms: 1_700_000_000_000,
            html_url: "https://github.com/vibex-ai/vibex/pull/512".to_string(),
            linked_session_ids: Vec::new(),
            linked_bot_item_ids: Vec::new(),
            linked_issue_numbers: Vec::new(),
        };
        assert_eq!(
            should_skip_pr_for_pre_review_triage(&pr),
            Some(PreReviewTriageSkip::ExternalFork)
        );

        pr.is_cross_repository = false;
        pr.state = ChangeRequestState::Draft;
        assert_eq!(
            should_skip_pr_for_pre_review_triage(&pr),
            Some(PreReviewTriageSkip::Draft)
        );

        pr.state = ChangeRequestState::Open;
        assert_eq!(should_skip_pr_for_pre_review_triage(&pr), None);

        let diff_files = vec![ForgeDiffFile {
            path: "crates/desktop-runtime/src/forge.rs".to_string(),
            previous_path: None,
            status: "modified".to_string(),
            additions: 42,
            deletions: 5,
            patch: Some(String::new()),
            truncated: false,
            viewed: false,
        }];
        let note = build_pre_review_triage_note(&pr, &diff_files);
        assert!(note.starts_with(PRE_REVIEW_TRIAGE_DRAFT_PREFIX));
        assert!(note.contains("PR #512"));
        assert!(note.contains("+42 / -5"));
        assert!(note.contains("human review is required"));

        let existing = vec![ForgeReviewDraft {
            id: "draft-1".to_string(),
            repo_key: pr.repo.repo_key(),
            pr_number: pr.number,
            head_sha: pr.head_sha.clone(),
            file_path: "crates/desktop-runtime/src/forge.rs".to_string(),
            line_number: None,
            side: None,
            body: note,
            created_at_ms: 1_700_000_000_000,
        }];
        assert!(has_existing_pre_review_triage_draft(
            &existing,
            &pr.head_sha
        ));
        assert!(!has_existing_pre_review_triage_draft(
            &existing,
            "different_sha"
        ));
    }

    #[tokio::test]
    async fn steward_handle_uses_github_app_token_while_human_handle_uses_cli_and_preserves_owner_trust()
     {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        {
            let mut conn = open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
        }

        let repo = ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        };
        let bot_id = BotId::new();
        let profile = ForgeGitHubAppProfile {
            id: "ghapp_test_vibex_ai".to_string(),
            host: "github.com".to_string(),
            app_id: 424242,
            app_slug: "vibex-ai".to_string(),
            bot_login: "vibex-ai[bot]".to_string(),
            bot_user_id: Some(777777),
            private_key_secret_ref: "forge_ghapp:ghapp_test_vibex_ai:pem".to_string(),
            secret_backend: vibex_core::ProviderSecretBackend::OsKeychain,
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        let identity = StewardAuthIdentity::GitHubApp {
            app_profile_id: profile.id.clone(),
            installation_id: 998877,
            bot_login: "vibex-ai[bot]".to_string(),
            bot_user_id: Some(777777),
        };
        {
            let conn = open_database(&db_path).unwrap();
            ForgeStewardRepository::upsert_github_app_profile(&conn, &profile).unwrap();
            let bot = vibex_core::BotRecord {
                id: bot_id.clone(),
                slug: "vibex-steward".to_string(),
                name: "Vibex Steward".to_string(),
                description: "Repo Steward".to_string(),
                backing_kind: vibex_core::BotBackingKind::LocalRuntime,
                cloud_assistant_account_id: None,
                avatar: vibex_core::BotAvatar {
                    kind: vibex_core::BotAvatarKind::default(),
                    tile_color: vibex_core::BotAvatarColor::Indigo,
                    outfit: None,
                    revision: 1,
                },
                reply_style: vibex_core::BotReplyStyle::Concise,
                soul: "Steward soul".to_string(),
                soul_sha256: "abc".to_string(),
                template_id: Some(vibex_core::BotTemplateId::RepoSteward),
                default_runtime: None,
                autonomy_preset: Default::default(),
                safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
                tools: vibex_core::SessionToolSettings::default(),
                execution_policy: vibex_core::BotExecutionPolicy::DelegateCodeWork,
                home_workspace_id: WorkspaceId::new(),
                home_session_id: None,
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                first_look_completed: true,
                paused: false,
                accepted_offers: Vec::new(),
                memory_config: vibex_core::BotMemoryConfig::default(),
                look_around: vibex_core::BotLookAroundConfig::default(),
                peer_link_preset: Default::default(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            };
            BotRepository::insert(&conn, &bot).unwrap();
        }

        let mock = Arc::new(vibex_forge::MockCliRunner::new());
        mock.push_ok_json(
            "comment",
            "https://github.com/vibex-ai/vibex/issues/1#issuecomment-1\n",
        );
        mock.push_ok_json(
            "comment",
            "https://github.com/vibex-ai/vibex/issues/1#issuecomment-2\n",
        );
        let forge = ForgeHandle::with_runner(
            db_path.clone(),
            mock.clone(),
            Arc::new(RateLimitBreaker::new()),
        );
        let outcome = forge
            .bind_repo_steward(BindRepoStewardInput {
                repo: repo.clone(),
                bot_id,
                primary_project_id: None,
                primary_workspace_id: None,
                account_login: Some("PeatBoy".to_string()),
                auth_identity: Some(identity),
                also_grant_project: false,
                policy: None,
                poll_interval_secs: Some(60),
                daily_budget_micro_usd: None,
                max_concurrent_workers: Some(2),
            })
            .unwrap();

        // Owner trust stays with PeatBoy while self-loop filter matches vibex-ai[bot].
        assert_eq!(outcome.binding.human_owner_login(), Some("PeatBoy"));
        assert_eq!(
            outcome.binding.effective_bot_actor_login(),
            Some("vibex-ai[bot]")
        );
        assert!(crate::forge_watcher::is_self_authored_or_vibex_comment(
            "automated triage",
            None,
            "vibex-ai[bot]",
            outcome.binding.effective_bot_actor_login(),
        ));
        assert!(!crate::forge_watcher::is_self_authored_or_vibex_comment(
            "please update this test",
            None,
            "PeatBoy",
            outcome.binding.effective_bot_actor_login(),
        ));
        assert_eq!(
            vibex_core::classify_review_comment_author(
                "PeatBoy",
                Some("vibex-ai"),
                outcome.binding.human_owner_login(),
                &[],
                &[],
            ),
            vibex_core::ReviewCommentAuthorKind::Owner
        );
        assert_eq!(
            vibex_core::classify_review_comment_author(
                "vibex-ai[bot]",
                Some("vibex-ai"),
                outcome.binding.human_owner_login(),
                &[],
                &[],
            ),
            vibex_core::ReviewCommentAuthorKind::GenericBot
        );

        // Pre-seed cached installation token so no network call is required.
        forge
            .inner
            .github_app_cache
            .put(
                &profile.id,
                998877,
                Some("vibex"),
                vibex_forge::MintedInstallationToken {
                    token: "ghs_test_steward_token_1234567890".to_string(),
                    expires_at_ms: unix_timestamp_ms() + 30 * 60 * 1_000,
                },
            )
            .await;

        // 1. Steward handle injects the GitHub App installation token.
        forge
            .for_steward()
            .post_comment(
                "steward-comment-1",
                PostCommentInput {
                    repo: repo.clone(),
                    entity_kind: ForgeEntityKind::Issue,
                    entity_number: 1,
                    body: "Posted by steward bot".to_string(),
                },
            )
            .await
            .unwrap();

        // 2. Human handle does NOT inject the GitHub App token.
        forge
            .post_comment(
                "human-comment-1",
                PostCommentInput {
                    repo,
                    entity_kind: ForgeEntityKind::Issue,
                    entity_number: 1,
                    body: "Posted by human".to_string(),
                },
            )
            .await
            .unwrap();

        let requests = mock.recorded_requests();
        assert_eq!(requests.len(), 2);
        assert!(
            requests[0]
                .extra_env
                .iter()
                .any(|(k, v)| k == "GH_TOKEN" && v == "ghs_test_steward_token_1234567890"),
            "steward call must authenticate with cached GitHub App installation token"
        );
        assert!(
            !requests[1]
                .extra_env
                .iter()
                .any(|(k, v)| k == "GH_TOKEN" && v == "ghs_test_steward_token_1234567890"),
            "human Repo Hub call must stay on personal gh CLI session"
        );
    }

    #[test]
    fn forge_readiness_cache_recovers_from_poisoned_mutex() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        {
            let mut conn = open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
        }
        let mock = Arc::new(MockCliRunner::new());
        let forge = ForgeHandle::with_runner(db_path, mock, Arc::new(RateLimitBreaker::new()));

        let _ = std::thread::spawn({
            let inner = Arc::clone(&forge.inner);
            move || {
                let mut guard = inner.readiness_cache.lock().unwrap();
                guard.insert(
                    (ForgeKind::GitHub, "github.com".to_string(), None),
                    CachedReadiness {
                        readiness: ForgeReadiness {
                            kind: ForgeKind::GitHub,
                            host: "github.com".to_string(),
                            binary_present: true,
                            cli_version: Some("2.0.0".to_string()),
                            version_supported: true,
                            authenticated: true,
                            active_login: Some("octocat".to_string()),
                            missing_scopes: Vec::new(),
                            rate_limit_reset_at_ms: None,
                            diagnostic: None,
                        },
                        capabilities: ForgeCapabilities::github(),
                        expires_at_ms: unix_timestamp_ms() + 60_000,
                    },
                );
                guard.insert(
                    (ForgeKind::GitLab, "gitlab.com".to_string(), None),
                    CachedReadiness {
                        readiness: ForgeReadiness {
                            kind: ForgeKind::GitLab,
                            host: "gitlab.com".to_string(),
                            binary_present: true,
                            cli_version: Some("1.0.0".to_string()),
                            version_supported: true,
                            authenticated: true,
                            active_login: Some("tanuki".to_string()),
                            missing_scopes: Vec::new(),
                            rate_limit_reset_at_ms: None,
                            diagnostic: None,
                        },
                        capabilities: ForgeCapabilities::gitlab(),
                        expires_at_ms: unix_timestamp_ms() + 60_000,
                    },
                );
                panic!("intentional readiness_cache poison");
            }
        })
        .join();
        assert!(forge.inner.readiness_cache.is_poisoned());

        forge.invalidate_readiness_for_host("github.com");
        let guard = forge
            .inner
            .readiness_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(!guard.contains_key(&(ForgeKind::GitHub, "github.com".to_string(), None)));
        assert!(guard.contains_key(&(ForgeKind::GitLab, "gitlab.com".to_string(), None)));
    }

    #[test]
    fn github_app_pem_file_reader_bounds_size_follows_regular_symlinks_and_rejects_special_files() {
        let dir = tempfile::tempdir().unwrap();
        let pem_body = "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAtest\n-----END RSA PRIVATE KEY-----\n";

        // 1. Valid regular PEM file succeeds.
        let pem_path = dir.path().join("app.pem");
        std::fs::write(&pem_path, pem_body).unwrap();
        assert_eq!(
            read_github_app_pem_file_bounded(&pem_path, MAX_PEM_FILE_BYTES as usize).unwrap(),
            pem_body
        );

        // 2. Exact boundary succeeds; +1 byte fails with `forge_github_app_pem_too_large`.
        let exact_path = dir.path().join("exact.pem");
        std::fs::write(&exact_path, "a".repeat(MAX_PEM_FILE_BYTES as usize)).unwrap();
        assert_eq!(
            read_github_app_pem_file_bounded(&exact_path, MAX_PEM_FILE_BYTES as usize)
                .unwrap()
                .len(),
            MAX_PEM_FILE_BYTES as usize
        );

        let oversize_path = dir.path().join("oversize.pem");
        std::fs::write(&oversize_path, "b".repeat(MAX_PEM_FILE_BYTES as usize + 1)).unwrap();
        let oversize_err =
            read_github_app_pem_file_bounded(&oversize_path, MAX_PEM_FILE_BYTES as usize)
                .expect_err("oversized PEM must fail");
        assert_eq!(oversize_err.code, "forge_github_app_pem_too_large");

        // 3. Directory fails with `forge_github_app_pem_not_file`.
        let subdir = dir.path().join("pem-dir");
        std::fs::create_dir_all(&subdir).unwrap();
        let dir_err = read_github_app_pem_file_bounded(&subdir, MAX_PEM_FILE_BYTES as usize)
            .expect_err("directory must fail");
        assert_eq!(dir_err.code, "forge_github_app_pem_not_file");

        // 4. Missing file and invalid UTF-8 fail with `forge_github_app_pem_read_failed`.
        let missing = dir.path().join("missing.pem");
        let missing_err = read_github_app_pem_file_bounded(&missing, MAX_PEM_FILE_BYTES as usize)
            .expect_err("missing PEM must fail");
        assert_eq!(missing_err.code, "forge_github_app_pem_read_failed");

        let invalid_utf8 = dir.path().join("invalid.pem");
        std::fs::write(&invalid_utf8, [0xff, 0xfe, 0xfd]).unwrap();
        let utf8_err = read_github_app_pem_file_bounded(&invalid_utf8, MAX_PEM_FILE_BYTES as usize)
            .expect_err("non-UTF-8 PEM must fail");
        assert_eq!(utf8_err.code, "forge_github_app_pem_read_failed");

        // 5. Unix symlink-to-regular succeeds, while symlink-to-dir, dangling symlink,
        //    FIFO, and symlink-to-FIFO are rejected cleanly without blocking.
        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            use std::os::unix::fs::symlink;

            let pem_link = dir.path().join("app-link.pem");
            symlink(&pem_path, &pem_link).unwrap();
            assert_eq!(
                read_github_app_pem_file_bounded(&pem_link, MAX_PEM_FILE_BYTES as usize).unwrap(),
                pem_body
            );

            let dir_link = dir.path().join("dir-link.pem");
            symlink(&subdir, &dir_link).unwrap();
            let dir_link_err =
                read_github_app_pem_file_bounded(&dir_link, MAX_PEM_FILE_BYTES as usize)
                    .expect_err("symlink to directory must fail");
            assert_eq!(dir_link_err.code, "forge_github_app_pem_not_file");

            let dangling_link = dir.path().join("dangling.pem");
            symlink(&missing, &dangling_link).unwrap();
            let dangling_err =
                read_github_app_pem_file_bounded(&dangling_link, MAX_PEM_FILE_BYTES as usize)
                    .expect_err("dangling symlink must fail");
            assert_eq!(dangling_err.code, "forge_github_app_pem_read_failed");

            let fifo_path = dir.path().join("key.fifo");
            let c_fifo = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
            let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
            assert_eq!(rc, 0, "mkfifo should succeed");

            let fifo_err =
                read_github_app_pem_file_bounded(&fifo_path, MAX_PEM_FILE_BYTES as usize)
                    .expect_err("FIFO must fail without blocking");
            assert_eq!(fifo_err.code, "forge_github_app_pem_not_file");

            let fifo_link = dir.path().join("fifo-link.pem");
            symlink(&fifo_path, &fifo_link).unwrap();
            let fifo_link_err =
                read_github_app_pem_file_bounded(&fifo_link, MAX_PEM_FILE_BYTES as usize)
                    .expect_err("symlink to FIFO must fail without blocking");
            assert_eq!(fifo_link_err.code, "forge_github_app_pem_not_file");
        }
    }

    #[test]
    fn list_and_get_repo_steward_prune_orphaned_deleted_bot_bindings() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("forge-orphan-steward.db");
        {
            let mut conn = open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
        }
        let repo = ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        };
        let bot_id = BotId::new();
        {
            let conn = open_database(&db_path).unwrap();
            let bot = vibex_core::BotRecord {
                id: bot_id.clone(),
                slug: "temp-steward".to_string(),
                name: "Temp Steward".to_string(),
                description: String::new(),
                backing_kind: vibex_core::BotBackingKind::LocalRuntime,
                cloud_assistant_account_id: None,
                avatar: vibex_core::BotAvatar {
                    kind: vibex_core::BotAvatarKind::default(),
                    tile_color: vibex_core::BotAvatarColor::Indigo,
                    outfit: None,
                    revision: 1,
                },
                reply_style: vibex_core::BotReplyStyle::Concise,
                soul: String::new(),
                soul_sha256: "abc".to_string(),
                template_id: Some(vibex_core::BotTemplateId::RepoSteward),
                default_runtime: None,
                autonomy_preset: Default::default(),
                safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
                tools: vibex_core::SessionToolSettings::default(),
                execution_policy: vibex_core::BotExecutionPolicy::DelegateCodeWork,
                home_workspace_id: WorkspaceId::new(),
                home_session_id: None,
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                first_look_completed: true,
                paused: false,
                accepted_offers: Vec::new(),
                memory_config: vibex_core::BotMemoryConfig::default(),
                look_around: vibex_core::BotLookAroundConfig::default(),
                peer_link_preset: Default::default(),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
                archived_at_ms: None,
            };
            BotRepository::insert(&conn, &bot).unwrap();
        }

        let forge = ForgeHandle::with_runner(
            db_path.clone(),
            Arc::new(vibex_forge::MockCliRunner::new()),
            Arc::new(RateLimitBreaker::new()),
        );
        forge
            .bind_repo_steward(BindRepoStewardInput {
                repo: repo.clone(),
                bot_id: bot_id.clone(),
                primary_project_id: None,
                primary_workspace_id: None,
                account_login: Some("PeatBoy".to_string()),
                auth_identity: None,
                also_grant_project: false,
                policy: None,
                poll_interval_secs: Some(60),
                daily_budget_micro_usd: None,
                max_concurrent_workers: Some(2),
            })
            .unwrap();
        assert!(forge.get_repo_steward(&repo.repo_key()).unwrap().is_some());

        // Simulate a legacy DB where the bot was deleted without cleaning steward tables.
        {
            let conn = open_database(&db_path).unwrap();
            assert!(BotRepository::delete(&conn, &bot_id).unwrap());
        }

        // Reading or listing stewards automatically prunes the orphaned row and its repo grants.
        assert!(forge.get_repo_steward(&repo.repo_key()).unwrap().is_none());
        assert!(forge.list_repo_stewards().unwrap().is_empty());
        assert!(
            forge
                .list_bot_repo_grants(Some(&bot_id))
                .unwrap()
                .is_empty()
        );
    }
}
