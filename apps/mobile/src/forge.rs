//! Mobile Repo Hub (Forge) controller bridging `ForgeBackend` (over `WebRemoteBackend`)
//! and `vibex_ui` shared projections to the native mobile UI (`vibex_mobile_ui::screens::forge`).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use chrono::{DateTime, Local, Utc};
use nsh_core::prelude::*;
use vibex_backend::{BotBackend, ForgeBackend};
use vibex_core::{
    AutomationRuleMode, BindRepoStewardInput, BotRecord, BotTemplateId, BranchForgeStatus,
    CancelCiRunInput, ChangeRequestDetail, ChangeRequestListQuery, ChangeRequestState,
    CheckRollupState, CiRunListQuery, CiTriageAction, CreateBotRequest, CreateChangeRequestInput,
    CreateIssueInput, DispatchIssueToBotInput, ForgeAutomationRun, ForgeCapabilities,
    ForgeDiffFile, ForgeEntityKind, ForgeIssueDetail, ForgeRepoRef, ForgeStewardWorkflow,
    IssueListQuery, MergeChangeRequestInput, MergeCleanupDecisionInput, MergeCleanupStatus,
    MergeMethod, PostCommentInput, RedactedLogTail, RepoAutomationPolicy, RepoStewardBinding,
    RerunCiInput, ReviewEvent, SubmitReviewInput, TriageCiRunInput, WorkspaceId,
};
use vibex_mobile_ui::{
    copy,
    screens::forge::{
        ForgeBranchCardView, ForgeCheckRowView, ForgeCiRowView, ForgeCommentRowView,
        ForgeDetailKind, ForgeDiffFileRowView, ForgeHost, ForgeIssueDetailView, ForgeIssueRowView,
        ForgeMergeMethodView, ForgePrDetailView, ForgePrRowView, ForgeReleaseRowView,
        ForgeReviewEventView, ForgeReviewThreadView, ForgeStateFilter, ForgeStewardBotOptionView,
        ForgeStewardOfferRowView, ForgeStewardRuleRowView, ForgeStewardRunRowView,
        ForgeStewardStateView, ForgeStewardWorkflowRowView, ForgeTabView, ForgeTone,
        ForgeWorkspaceOptionView,
    },
};
use vibex_ui::{
    BranchForgeCardAction, ForgeStatusTone, RepoHubCornerStatus, RepoHubTab, StewardPendingOffer,
    StewardPolicyPreset, StewardPolicyRuleKey, StewardRuleGroup, automation_event_kind_label,
    automation_policy_decision_label, automation_rule_mode_label, automation_run_status_label,
    automation_run_status_tone, build_fix_ci_prompt, build_work_on_issue_prompt,
    compute_repo_hub_corner_status, extract_repo_steward_pending_offers, format_micro_usd,
    next_automation_rule_mode, parse_automation_entity_target, project_branch_forge_card,
    project_steward_health, project_steward_status, steward_offer_kind_label,
    steward_offer_kind_tone, steward_workflow_sort_rank, steward_workflow_stage_label,
    steward_workflow_stage_step, steward_workflow_stage_tone, visible_repo_hub_tabs,
};

use crate::session::detach;

const MOBILE_PAGE_LIMIT: u32 = 20;
const MOBILE_LOG_TAIL_CAP_BYTES: usize = 32_768;

/// Callback invoked when the user triggers an Agent prompt workflow from Repo Hub
/// (e.g. `Fix CI` or `Work on Issue`).
pub(crate) type StartForgePromptCallback = Rc<dyn Fn(String, String)>;

/// Callbacks supplied by `SessionService` when projecting a `ForgeHost`.
pub(crate) struct ForgeNavigationCallbacks {
    pub(crate) resolve_workspace: Rc<dyn Fn() -> Option<WorkspaceId>>,
    pub(crate) list_workspaces: Rc<dyn Fn() -> Vec<ForgeWorkspaceOptionView>>,
    pub(crate) on_start_prompt: StartForgePromptCallback,
    pub(crate) on_open_session: Rc<dyn Fn(String)>,
}

#[derive(Default)]
struct ForgeCache {
    workspace_id: Option<WorkspaceId>,
    branch_name: Option<String>,
    repo: Option<ForgeRepoRef>,
    capabilities: Option<ForgeCapabilities>,
    branch_status: Option<BranchForgeStatus>,
    active_pr_detail: Option<ChangeRequestDetail>,
    active_pr_files: Vec<ForgeDiffFile>,
    active_issue_detail: Option<ForgeIssueDetail>,
    primary_branch_action: Option<BranchForgeCardAction>,
    secondary_branch_action: Option<BranchForgeCardAction>,
    pr_next_cursor: Option<String>,
    issue_next_cursor: Option<String>,
    ci_next_cursor: Option<String>,
    steward_binding: Option<RepoStewardBinding>,
    steward_runs: Vec<ForgeAutomationRun>,
    steward_workflows: Vec<ForgeStewardWorkflow>,
    steward_pending_offers: Vec<StewardPendingOffer>,
    steward_active_worker_count: usize,
    steward_quota_resume_at_ms: Option<i64>,
    steward_bots: Vec<BotRecord>,
    steward_saving: bool,
    steward_revision: u64,
}

/// Reactive state + `ForgeBackend` RPC controller owned by `SessionService`.
#[derive(Clone)]
pub(crate) struct ForgeController {
    backend: Arc<dyn ForgeBackend>,
    bot_backend: Arc<dyn BotBackend>,
    alive: Rc<Cell<bool>>,
    op_seq: Rc<Cell<u64>>,
    feature_enabled: Signal<bool>,
    open: Signal<bool>,
    corner_status_tone: Signal<Option<ForgeTone>>,
    repo_label: Signal<Option<SharedString>>,
    workspaces: Signal<Vec<ForgeWorkspaceOptionView>>,
    active_workspace_id: Signal<Option<String>>,
    readiness_notice: Signal<Option<SharedString>>,
    stale: Signal<bool>,
    busy: Signal<bool>,
    has_more: Signal<bool>,
    error: Signal<Option<SharedString>>,
    notice: Signal<Option<SharedString>>,
    available_tabs: Signal<Vec<ForgeTabView>>,
    active_tab: Signal<ForgeTabView>,
    state_filter: Signal<ForgeStateFilter>,
    search_query: Signal<String>,
    review_requested_only: Signal<bool>,
    prs: Signal<Vec<ForgePrRowView>>,
    issues: Signal<Vec<ForgeIssueRowView>>,
    ci_runs: Signal<Vec<ForgeCiRowView>>,
    releases: Signal<Vec<ForgeReleaseRowView>>,
    steward: Signal<ForgeStewardStateView>,
    detail: Signal<ForgeDetailKind>,
    failed_log_tail: Signal<Option<SharedString>>,
    branch_card: Signal<Option<ForgeBranchCardView>>,
    comment_draft: Signal<String>,
    create_pr_title: Signal<String>,
    create_pr_body: Signal<String>,
    create_pr_base: Signal<String>,
    create_pr_head: Signal<String>,
    create_pr_draft: Signal<bool>,
    create_issue_title: Signal<String>,
    create_issue_body: Signal<String>,
    cache: Rc<RefCell<ForgeCache>>,
}

impl ForgeController {
    pub(crate) fn new(
        backend: Arc<dyn ForgeBackend>,
        bot_backend: Arc<dyn BotBackend>,
        alive: Rc<Cell<bool>>,
    ) -> Self {
        Self {
            backend,
            bot_backend,
            alive,
            op_seq: Rc::new(Cell::new(1)),
            feature_enabled: signal(false),
            open: signal(false),
            corner_status_tone: signal(None),
            repo_label: signal(None),
            workspaces: signal(Vec::new()),
            active_workspace_id: signal(None),
            readiness_notice: signal(None),
            stale: signal(false),
            busy: signal(false),
            has_more: signal(false),
            error: signal(None),
            notice: signal(None),
            available_tabs: signal(vec![
                ForgeTabView::PullRequests,
                ForgeTabView::Issues,
                ForgeTabView::CiRuns,
                ForgeTabView::Releases,
                ForgeTabView::Automation,
            ]),
            active_tab: signal(ForgeTabView::PullRequests),
            state_filter: signal(ForgeStateFilter::Open),
            search_query: signal(String::new()),
            review_requested_only: signal(false),
            prs: signal(Vec::new()),
            issues: signal(Vec::new()),
            ci_runs: signal(Vec::new()),
            releases: signal(Vec::new()),
            steward: signal(ForgeStewardStateView::default()),
            detail: signal(ForgeDetailKind::None),
            failed_log_tail: signal(None),
            branch_card: signal(None),
            comment_draft: signal(String::new()),
            create_pr_title: signal(String::new()),
            create_pr_body: signal(String::new()),
            create_pr_base: signal("main".to_string()),
            create_pr_head: signal(String::new()),
            create_pr_draft: signal(false),
            create_issue_title: signal(String::new()),
            create_issue_body: signal(String::new()),
            cache: Rc::new(RefCell::new(ForgeCache::default())),
        }
    }

    fn set_active_workspace(&self, workspace_id: WorkspaceId) {
        self.active_workspace_id
            .set(Some(workspace_id.as_str().to_string()));
        let mut cache = self.cache.borrow_mut();
        if cache.workspace_id.as_ref() != Some(&workspace_id) {
            cache.repo = None;
            cache.pr_next_cursor = None;
            cache.issue_next_cursor = None;
            cache.ci_next_cursor = None;
            cache.steward_binding = None;
            cache.steward_runs.clear();
            cache.steward_workflows.clear();
            cache.steward_pending_offers.clear();
            cache.steward_active_worker_count = 0;
            cache.steward_quota_resume_at_ms = None;
        }
        cache.workspace_id = Some(workspace_id);
    }

    fn next_idempotency_key(&self, op: &str) -> String {
        let n = self.op_seq.get();
        self.op_seq.set(n.saturating_add(1));
        format!("mobile-forge:{op}:{n}")
    }

    fn update_corner_status(&self, branch: Option<&BranchForgeStatus>, review_requested: bool) {
        let has_failing_ci = branch
            .and_then(|s| s.active_pr.as_ref())
            .is_some_and(|pr| pr.check_rollup == CheckRollupState::Failing)
            || self
                .prs
                .with_untracked(|rows| rows.iter().any(|r| r.check_tone == ForgeTone::Danger));
        let status = compute_repo_hub_corner_status(has_failing_ci, review_requested);
        let tone = match status {
            RepoHubCornerStatus::None => None,
            RepoHubCornerStatus::Warning => Some(ForgeTone::Warning),
            RepoHubCornerStatus::Danger => Some(ForgeTone::Danger),
        };
        self.corner_status_tone.set(tone);
    }

    /// Returns whether Desktop's `developer.repo_hub_beta` feature toggle is enabled.
    pub(crate) fn is_feature_enabled(&self) -> bool {
        self.feature_enabled.get_untracked()
    }

    /// Mirrors Desktop's `developer.repo_hub_beta` feature toggle.
    /// When disabled, all mobile Repo Hub surfaces and actions stay hidden/inactive.
    pub(crate) fn set_feature_enabled(&self, enabled: bool) {
        let was_enabled = self.feature_enabled.get_untracked();
        if was_enabled == enabled {
            return;
        }
        self.feature_enabled.set(enabled);
        if !enabled {
            self.open.set(false);
            self.detail.set(ForgeDetailKind::None);
            self.corner_status_tone.set(None);
            self.branch_card.set(None);
            self.busy.set(false);
            self.error.set(None);
            self.notice.set(None);
        } else {
            let (ws, branch) = {
                let cache = self.cache.borrow();
                (cache.workspace_id.clone(), cache.branch_name.clone())
            };
            if let Some(ws) = ws {
                self.refresh_branch_status(ws, branch);
            }
        }
    }

    /// Resets cached Repo Hub projections and closes open Repo Hub pages on disconnect/reset.
    pub(crate) fn reset(&self) {
        self.feature_enabled.set(false);
        self.open.set(false);
        self.detail.set(ForgeDetailKind::None);
        self.corner_status_tone.set(None);
        self.repo_label.set(None);
        self.workspaces.set(Vec::new());
        self.active_workspace_id.set(None);
        self.readiness_notice.set(None);
        self.stale.set(false);
        self.busy.set(false);
        self.has_more.set(false);
        self.error.set(None);
        self.notice.set(None);
        self.prs.set(Vec::new());
        self.issues.set(Vec::new());
        self.ci_runs.set(Vec::new());
        self.releases.set(Vec::new());
        self.steward.set(ForgeStewardStateView::default());
        self.failed_log_tail.set(None);
        self.branch_card.set(None);
        *self.cache.borrow_mut() = ForgeCache::default();
    }

    /// Updates the tracked workspace and refreshes the compact Changes branch PR/CI card.
    pub(crate) fn refresh_branch_status(&self, workspace_id: WorkspaceId, branch: Option<String>) {
        self.set_active_workspace(workspace_id.clone());
        self.cache.borrow_mut().branch_name = branch.clone();
        if !self.is_feature_enabled() {
            return;
        }
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let result = crate::runtime::handle()
                .spawn(async move { backend.get_branch_status(workspace_id, branch).await })
                .await;
            if !ctrl.alive.get() || !ctrl.is_feature_enabled() {
                return;
            }
            if let Ok(Ok(status)) = result {
                ctrl.apply_branch_status(status);
            }
        });
    }

    fn apply_branch_status(&self, status: BranchForgeStatus) {
        let locale = copy::language().locale();
        let projected = project_branch_forge_card(&status, locale);
        let card = ForgeBranchCardView {
            title: projected.title,
            subtitle: projected.subtitle,
            tone: map_tone(projected.tone),
            primary_action_id: "primary".to_string(),
            primary_label: projected.primary_label,
            secondary_action_id: projected
                .secondary_action
                .as_ref()
                .map(|_| "secondary".to_string()),
            secondary_label: projected.secondary_label,
        };
        if let Some(repo) = status.repo.as_ref() {
            self.repo_label.set(Some(repo.full_name().into()));
        }
        if let Some(caps) = status.capabilities.as_ref() {
            let tabs = map_visible_tabs(caps);
            if !tabs.is_empty() {
                if !tabs.contains(&self.active_tab.get_untracked()) {
                    self.active_tab.set(tabs[0]);
                }
                self.available_tabs.set(tabs);
            }
        }
        if !status.branch.is_empty() {
            self.create_pr_head.set(status.branch.clone());
        }
        self.stale.set(status.stale);
        if let Some(readiness) = status.readiness.as_ref() {
            if !readiness.is_ready() {
                self.readiness_notice
                    .set(readiness.diagnostic.clone().map(SharedString::from));
            } else {
                self.readiness_notice.set(None);
            }
        }
        let review_requested = status
            .active_pr
            .as_ref()
            .and_then(|pr| pr.review_decision.as_deref())
            .is_some_and(|d| d.eq_ignore_ascii_case("REVIEW_REQUIRED"));
        self.update_corner_status(Some(&status), review_requested);
        {
            let mut cache = self.cache.borrow_mut();
            cache.repo = status.repo.clone();
            cache.capabilities = status.capabilities.clone();
            cache.primary_branch_action = Some(projected.primary_action);
            cache.secondary_branch_action = projected.secondary_action;
            cache.branch_status = Some(status);
        }
        self.branch_card.set(Some(card));
    }

    pub(crate) fn open_repo_hub(&self, workspace_id: Option<WorkspaceId>) {
        if !self.is_feature_enabled() {
            return;
        }
        if let Some(ws) = workspace_id {
            self.set_active_workspace(ws);
        }
        self.error.set(None);
        self.notice.set(None);
        self.detail.set(ForgeDetailKind::None);
        self.open.set(true);
        self.refresh_active_tab();
    }

    pub(crate) fn select_workspace(&self, workspace_id: WorkspaceId) {
        self.set_active_workspace(workspace_id);
        self.repo_label.set(None);
        self.readiness_notice.set(None);
        self.error.set(None);
        self.notice.set(None);
        self.detail.set(ForgeDetailKind::None);
        self.prs.set(Vec::new());
        self.issues.set(Vec::new());
        self.ci_runs.set(Vec::new());
        self.releases.set(Vec::new());
        self.steward.set(ForgeStewardStateView::default());
        self.refresh_active_tab();
    }

    pub(crate) fn open_create_pr(&self, workspace_id: Option<WorkspaceId>) {
        if !self.is_feature_enabled() {
            return;
        }
        if let Some(ws) = workspace_id {
            self.set_active_workspace(ws);
        }
        self.error.set(None);
        self.notice.set(None);
        self.open.set(true);
        self.detail.set(ForgeDetailKind::CreatePr);
    }

    pub(crate) fn open_create_issue(&self, workspace_id: Option<WorkspaceId>) {
        if !self.is_feature_enabled() {
            return;
        }
        if let Some(ws) = workspace_id {
            self.set_active_workspace(ws);
        }
        self.error.set(None);
        self.notice.set(None);
        self.open.set(true);
        self.detail.set(ForgeDetailKind::CreateIssue);
    }

    pub(crate) fn refresh_active_tab(&self) {
        self.load_active_tab_page(None, false);
    }

    pub(crate) fn load_more_active_tab(&self) {
        let tab = self.active_tab.get_untracked();
        let cursor = {
            let cache = self.cache.borrow();
            match tab {
                ForgeTabView::PullRequests => cache.pr_next_cursor.clone(),
                ForgeTabView::Issues => cache.issue_next_cursor.clone(),
                ForgeTabView::CiRuns => cache.ci_next_cursor.clone(),
                ForgeTabView::Releases | ForgeTabView::Automation => None,
            }
        };
        if cursor.is_some() {
            self.load_active_tab_page(cursor, true);
        }
    }

    fn load_active_tab_page(&self, cursor: Option<String>, append: bool) {
        let Some(ws_id) = self.cache.borrow().workspace_id.clone() else {
            self.error.set(Some(
                copy::text(
                    "Open a session in a git repository first.",
                    "请先在 Git 仓库中打开一个会话。",
                    "請先在 Git 儲存庫中開啟一個工作階段。",
                )
                .into(),
            ));
            return;
        };
        let tab = self.active_tab.get_untracked();
        let filter = self.state_filter.get_untracked();
        let search = {
            let raw = self.search_query.get_untracked();
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        };
        let review_requested = self.review_requested_only.get_untracked();
        let repo = self.cache.borrow().repo.clone();
        self.busy.set(true);
        self.error.set(None);
        if !append {
            self.failed_log_tail.set(None);
            self.has_more.set(false);
        }

        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            if !append {
                let probe = {
                    let backend = backend.clone();
                    let ws_id = ws_id.clone();
                    crate::runtime::handle()
                        .spawn(async move { backend.probe_readiness(ws_id).await })
                        .await
                };
                if !ctrl.alive.get() {
                    return;
                }
                if let Ok(Ok((readiness, caps, discovered_repo))) = probe {
                    let tabs = map_visible_tabs(&caps);
                    if !tabs.is_empty() {
                        ctrl.available_tabs.set(tabs);
                    }
                    if !readiness.is_ready() {
                        ctrl.readiness_notice
                            .set(readiness.diagnostic.map(SharedString::from));
                    } else {
                        ctrl.readiness_notice.set(None);
                    }
                    if let Some(r) = discovered_repo {
                        ctrl.repo_label.set(Some(r.full_name().into()));
                        ctrl.cache.borrow_mut().repo = Some(r);
                    }
                    ctrl.cache.borrow_mut().capabilities = Some(caps);
                }
            }

            let effective_repo = ctrl.cache.borrow().repo.clone().or(repo);
            if !append && tab != ForgeTabView::Automation && effective_repo.is_some() {
                ctrl.refresh_steward_state(false);
            }
            match tab {
                ForgeTabView::PullRequests => {
                    let query = ChangeRequestListQuery {
                        workspace_id: Some(ws_id),
                        repo: effective_repo,
                        state: Some(filter.as_query_str().to_string()),
                        author: None,
                        review_requested,
                        search,
                        limit: MOBILE_PAGE_LIMIT,
                        cursor,
                    };
                    let res = crate::runtime::handle()
                        .spawn(async move { backend.list_change_requests(query).await })
                        .await;
                    if !ctrl.alive.get() {
                        return;
                    }
                    ctrl.busy.set(false);
                    match res {
                        Ok(Ok(page)) => {
                            ctrl.stale.set(page.stale);
                            let next_cursor = page.next_cursor;
                            ctrl.cache.borrow_mut().pr_next_cursor = next_cursor.clone();
                            ctrl.has_more.set(next_cursor.is_some());
                            let mapped: Vec<ForgePrRowView> = page
                                .items
                                .into_iter()
                                .map(|pr| ForgePrRowView {
                                    number: pr.number,
                                    title: pr.title,
                                    author: pr.author_login,
                                    head_branch: pr.head_ref,
                                    base_branch: pr.base_ref,
                                    state_label: pr_state_label(pr.state).to_string(),
                                    state_tone: pr_state_tone(pr.state),
                                    check_label: check_state_label(pr.check_rollup).to_string(),
                                    check_tone: check_state_tone(pr.check_rollup),
                                    review_label: pr.review_decision,
                                    additions: pr.additions,
                                    deletions: pr.deletions,
                                    is_draft: pr.state == ChangeRequestState::Draft,
                                    head_sha: pr.head_sha,
                                })
                                .collect();
                            if append {
                                let mut existing = ctrl.prs.get_untracked();
                                for row in mapped {
                                    if !existing.iter().any(|r| r.number == row.number) {
                                        existing.push(row);
                                    }
                                }
                                ctrl.prs.set(existing);
                            } else {
                                ctrl.prs.set(mapped);
                            }
                            let review_req = ctrl.prs.with_untracked(|rows| {
                                rows.iter().any(|r| {
                                    r.review_label
                                        .as_deref()
                                        .is_some_and(|d| d.eq_ignore_ascii_case("REVIEW_REQUIRED"))
                                })
                            });
                            let branch_status = ctrl.cache.borrow().branch_status.clone();
                            ctrl.update_corner_status(branch_status.as_ref(), review_req);
                        }
                        Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                        Err(err) => ctrl.error.set(Some(err.to_string().into())),
                    }
                }
                ForgeTabView::Issues => {
                    let issue_state = match filter {
                        ForgeStateFilter::Closed => "closed",
                        ForgeStateFilter::All => "all",
                        _ => "open",
                    };
                    let query = IssueListQuery {
                        workspace_id: Some(ws_id),
                        repo: effective_repo,
                        state: Some(issue_state.to_string()),
                        assignee: None,
                        label: None,
                        search,
                        limit: MOBILE_PAGE_LIMIT,
                        cursor,
                    };
                    let res = crate::runtime::handle()
                        .spawn(async move { backend.list_issues(query).await })
                        .await;
                    if !ctrl.alive.get() {
                        return;
                    }
                    ctrl.busy.set(false);
                    match res {
                        Ok(Ok(page)) => {
                            ctrl.stale.set(page.stale);
                            let next_cursor = page.next_cursor;
                            ctrl.cache.borrow_mut().issue_next_cursor = next_cursor.clone();
                            ctrl.has_more.set(next_cursor.is_some());
                            let mapped: Vec<ForgeIssueRowView> = page
                                .items
                                .into_iter()
                                .map(|issue| {
                                    let is_open = issue.state.eq_ignore_ascii_case("open");
                                    ForgeIssueRowView {
                                        number: issue.number,
                                        title: issue.title,
                                        author: issue.author_login,
                                        state_label: if is_open {
                                            copy::text("Open", "开放", "開放").to_string()
                                        } else {
                                            copy::text("Closed", "已关闭", "已關閉").to_string()
                                        },
                                        state_tone: if is_open {
                                            ForgeTone::Success
                                        } else {
                                            ForgeTone::Neutral
                                        },
                                        labels: issue.labels,
                                        comments_count: issue.comment_count,
                                        linked_session_count: issue.linked_session_ids.len(),
                                    }
                                })
                                .collect();
                            if append {
                                let mut existing = ctrl.issues.get_untracked();
                                for row in mapped {
                                    if !existing.iter().any(|r| r.number == row.number) {
                                        existing.push(row);
                                    }
                                }
                                ctrl.issues.set(existing);
                            } else {
                                ctrl.issues.set(mapped);
                            }
                        }
                        Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                        Err(err) => ctrl.error.set(Some(err.to_string().into())),
                    }
                }
                ForgeTabView::CiRuns => {
                    let query = CiRunListQuery {
                        workspace_id: Some(ws_id),
                        repo: effective_repo,
                        branch: None,
                        limit: MOBILE_PAGE_LIMIT,
                        cursor,
                    };
                    let res = crate::runtime::handle()
                        .spawn(async move { backend.list_ci_runs(query).await })
                        .await;
                    if !ctrl.alive.get() {
                        return;
                    }
                    ctrl.busy.set(false);
                    match res {
                        Ok(Ok(page)) => {
                            ctrl.stale.set(page.stale);
                            let next_cursor = page.next_cursor;
                            ctrl.cache.borrow_mut().ci_next_cursor = next_cursor.clone();
                            ctrl.has_more.set(next_cursor.is_some());
                            let mapped: Vec<ForgeCiRowView> = page
                                .items
                                .into_iter()
                                .map(|run| ForgeCiRowView {
                                    run_id: run.run_id,
                                    workflow_name: run.workflow_name,
                                    head_branch: run.head_branch,
                                    status_label: check_state_label(run.status).to_string(),
                                    tone: check_state_tone(run.status),
                                    is_failing: run.status == CheckRollupState::Failing,
                                    is_pending: run.status == CheckRollupState::Pending,
                                })
                                .collect();
                            if append {
                                let mut existing = ctrl.ci_runs.get_untracked();
                                for row in mapped {
                                    if !existing.iter().any(|r| r.run_id == row.run_id) {
                                        existing.push(row);
                                    }
                                }
                                ctrl.ci_runs.set(existing);
                            } else {
                                ctrl.ci_runs.set(mapped);
                            }
                        }
                        Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                        Err(err) => ctrl.error.set(Some(err.to_string().into())),
                    }
                }
                ForgeTabView::Releases => {
                    ctrl.has_more.set(false);
                    let res = crate::runtime::handle()
                        .spawn(async move {
                            backend
                                .list_releases(Some(ws_id), effective_repo, MOBILE_PAGE_LIMIT)
                                .await
                        })
                        .await;
                    if !ctrl.alive.get() {
                        return;
                    }
                    ctrl.busy.set(false);
                    match res {
                        Ok(Ok(items)) => {
                            ctrl.releases.set(
                                items
                                    .into_iter()
                                    .map(|r| ForgeReleaseRowView {
                                        tag_name: r.tag_name,
                                        name: r.name,
                                        is_prerelease: r.is_prerelease,
                                        published_at: r
                                            .published_at_ms
                                            .map(format_timestamp_ms)
                                            .unwrap_or_default(),
                                    })
                                    .collect(),
                            );
                        }
                        Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                        Err(err) => ctrl.error.set(Some(err.to_string().into())),
                    }
                }
                ForgeTabView::Automation => {
                    ctrl.has_more.set(false);
                    ctrl.refresh_steward_state(true);
                }
            }
        });
    }

    pub(crate) fn refresh_steward_state(&self, clear_busy: bool) {
        let Some(repo) = self.cache.borrow().repo.clone() else {
            if clear_busy {
                self.busy.set(false);
            }
            self.project_steward_state();
            return;
        };
        let repo_key = repo.repo_key();
        let ctrl = self.clone();
        let backend = self.backend.clone();
        let bot_backend = self.bot_backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    let bindings_fut = backend.list_repo_stewards();
                    let runs_fut = backend.list_automation_runs(Some(repo_key.clone()), 30);
                    let workflows_fut =
                        backend.list_steward_workflows(Some(repo_key.clone()), false, 20);
                    let bots_fut = bot_backend.list_bots(false);
                    let (bindings_res, runs_res, workflows_res, bots_res) =
                        tokio::join!(bindings_fut, runs_fut, workflows_fut, bots_fut);
                    let binding = bindings_res
                        .as_ref()
                        .ok()
                        .and_then(|items| items.iter().find(|b| b.repo_key == repo_key).cloned());
                    let (pending_offers, active_worker_count, quota_resume_at_ms) =
                        if let Some(ref bound) = binding {
                            match bot_backend.get_bot_status(bound.bot_id.clone()).await {
                                Ok(status) => (
                                    extract_repo_steward_pending_offers(
                                        &bound.bot_id,
                                        &repo_key,
                                        &status.pending_offers,
                                    ),
                                    status.active_workers.len(),
                                    status.quota_resume_at_ms,
                                ),
                                Err(_) => (Vec::new(), 0, None),
                            }
                        } else {
                            (Vec::new(), 0, None)
                        };
                    (
                        bindings_res,
                        binding,
                        runs_res,
                        workflows_res,
                        bots_res,
                        pending_offers,
                        active_worker_count,
                        quota_resume_at_ms,
                    )
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            if clear_busy {
                ctrl.busy.set(false);
            }
            match res {
                Ok((
                    bindings_res,
                    binding,
                    runs_res,
                    workflows_res,
                    bots_res,
                    pending_offers,
                    active_worker_count,
                    quota_resume_at_ms,
                )) => {
                    if let Err(err) = &bindings_res {
                        ctrl.error.set(Some(err.message.clone().into()));
                    } else if let Err(err) = &runs_res {
                        ctrl.error.set(Some(err.message.clone().into()));
                    } else if let Err(err) = &workflows_res {
                        ctrl.error.set(Some(err.message.clone().into()));
                    } else if let Err(err) = &bots_res {
                        ctrl.error.set(Some(err.message.clone().into()));
                    }
                    let runs = runs_res.unwrap_or_default();
                    let workflows = workflows_res.unwrap_or_default();
                    let bots = bots_res.unwrap_or_default();
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        cache.steward_binding = binding;
                        cache.steward_runs = runs;
                        cache.steward_workflows = workflows;
                        cache.steward_pending_offers = pending_offers;
                        cache.steward_active_worker_count = active_worker_count;
                        cache.steward_quota_resume_at_ms = quota_resume_at_ms;
                        cache.steward_bots = bots;
                    }
                    ctrl.project_steward_state();
                }
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    fn project_steward_state(&self) {
        let locale = copy::language().locale();
        let now_ms = Utc::now().timestamp_millis();
        let view = {
            let mut cache = self.cache.borrow_mut();
            cache.steward_revision = cache.steward_revision.saturating_add(1);
            let revision = cache.steward_revision;
            let binding = cache.steward_binding.as_ref();
            let bot_name = binding.and_then(|b| {
                cache
                    .steward_bots
                    .iter()
                    .find(|bot| bot.id == b.bot_id)
                    .map(|bot| bot.name.clone())
            });
            let summary = project_steward_status(
                binding,
                bot_name.as_deref(),
                &cache.steward_runs,
                now_ms,
                locale,
            );
            let health = project_steward_health(
                &summary,
                binding,
                &cache.steward_workflows,
                &cache.steward_runs,
                cache.steward_active_worker_count,
                cache.steward_pending_offers.len(),
                cache.steward_quota_resume_at_ms,
                now_ms,
                locale,
            );
            let budget_label = match summary.daily_budget_micro_usd {
                Some(cap) => format!(
                    "{} / {}",
                    format_micro_usd(summary.today_spend_micro_usd),
                    format_micro_usd(cap)
                ),
                None => format!(
                    "{} / {}",
                    format_micro_usd(summary.today_spend_micro_usd),
                    copy::text("Unlimited", "无上限", "無上限")
                ),
            };
            let budget_ratio_pct = summary.budget_ratio_pct;
            let preset_index = binding.and_then(|b| {
                StewardPolicyPreset::infer_from_policy(&b.policy).map(|preset| match preset {
                    StewardPolicyPreset::Conservative => 0,
                    StewardPolicyPreset::Balanced => 1,
                    StewardPolicyPreset::Autonomous => 2,
                })
            });
            let rules = binding
                .map(|b| {
                    StewardPolicyRuleKey::ALL
                        .iter()
                        .enumerate()
                        .map(|(idx, rule)| {
                            let mode = rule.mode(&b.policy);
                            let group_label = match rule.group() {
                                StewardRuleGroup::Issues => {
                                    copy::text("Issues", "议题", "議題").to_string()
                                }
                                StewardRuleGroup::PullRequests => {
                                    copy::text("Pull Requests", "合并请求", "合併請求").to_string()
                                }
                                StewardRuleGroup::Ci => "CI".to_string(),
                            };
                            let mode_tone = match mode {
                                AutomationRuleMode::Off => ForgeTone::Neutral,
                                AutomationRuleMode::DraftOrAsk => ForgeTone::Warning,
                                AutomationRuleMode::Auto => ForgeTone::Success,
                            };
                            ForgeStewardRuleRowView {
                                key_index: idx as u8,
                                group_label,
                                label: rule.label(locale).to_string(),
                                mode_label: automation_rule_mode_label(mode, locale).to_string(),
                                mode_tone,
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            let bots = cache
                .steward_bots
                .iter()
                .map(|bot| ForgeStewardBotOptionView {
                    id: bot.id.as_str().to_string(),
                    name: bot.name.clone(),
                    paused: bot.paused,
                    is_steward_template: bot.template_id == Some(BotTemplateId::RepoSteward),
                })
                .collect();
            let mut sorted_workflows: Vec<&ForgeStewardWorkflow> =
                cache.steward_workflows.iter().collect();
            sorted_workflows.sort_by(|a, b| {
                steward_workflow_sort_rank(a.stage)
                    .cmp(&steward_workflow_sort_rank(b.stage))
                    .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
            });
            let workflows = sorted_workflows
                .into_iter()
                .map(|wf| {
                    let target_label = match (wf.issue_number, wf.pr_number) {
                        (Some(issue), Some(pr)) => format!("Issue #{issue} · PR #{pr}"),
                        (None, Some(pr)) => format!("PR #{pr}"),
                        (Some(issue), None) => format!("Issue #{issue}"),
                        (None, None) => wf.branch_name.clone().unwrap_or_else(|| wf.id.clone()),
                    };
                    let mut retry_parts = Vec::new();
                    if wf.ci_retry_count > 0 {
                        retry_parts.push(format!("CI ×{}", wf.ci_retry_count));
                    }
                    if wf.review_retry_count > 0 {
                        retry_parts.push(format!("Review ×{}", wf.review_retry_count));
                    }
                    if wf.conflict_retry_count > 0 {
                        retry_parts.push(format!("Conflict ×{}", wf.conflict_retry_count));
                    }
                    let retry_badge = if retry_parts.is_empty() {
                        None
                    } else {
                        Some(retry_parts.join(" · "))
                    };
                    let summary_text = wf
                        .last_summary
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    ForgeStewardWorkflowRowView {
                        id: wf.id.clone(),
                        stage_label: steward_workflow_stage_label(wf.stage, locale).to_string(),
                        stage_tone: map_tone(steward_workflow_stage_tone(wf.stage)),
                        step: steward_workflow_stage_step(wf.stage),
                        target_label,
                        branch_name: wf.branch_name.clone(),
                        retry_badge,
                        summary: summary_text,
                        linked_pr: wf.pr_number,
                        linked_issue: wf.issue_number,
                    }
                })
                .collect();
            let pending_offers = cache
                .steward_pending_offers
                .iter()
                .map(|offer| {
                    let clean_action = offer
                        .action_label
                        .trim()
                        .trim_end_matches('…')
                        .trim_end_matches("...")
                        .trim();
                    let action_label = if clean_action.is_empty() {
                        copy::text("Approve", "批准执行", "核准執行").to_string()
                    } else {
                        clean_action.to_string()
                    };
                    ForgeStewardOfferRowView {
                        bot_id: offer.bot_id.as_str().to_string(),
                        offer_id: offer.offer_id.clone(),
                        kind_label: steward_offer_kind_label(&offer.kind, locale).to_string(),
                        kind_tone: map_tone(steward_offer_kind_tone(&offer.kind)),
                        title: offer.title.clone(),
                        description: offer.description.clone(),
                        action_label,
                        linked_pr: offer.linked_pr,
                        linked_issue: offer.linked_issue,
                    }
                })
                .collect();
            let runs = cache
                .steward_runs
                .iter()
                .map(|run| {
                    let (linked_pr, linked_issue) =
                        parse_automation_entity_target(&run.entity_kind, &run.entity_ref);
                    ForgeStewardRunRowView {
                        id: run.id.clone(),
                        event_label: automation_event_kind_label(&run.event_kind, locale)
                            .to_string(),
                        entity_ref: run.entity_ref.clone(),
                        status_label: automation_run_status_label(run.status, locale).to_string(),
                        status_tone: map_tone(automation_run_status_tone(run.status)),
                        decision_label: automation_policy_decision_label(
                            run.policy_decision,
                            locale,
                        )
                        .to_string(),
                        cost_label: if run.estimated_cost_micro_usd > 0 {
                            Some(format_micro_usd(run.estimated_cost_micro_usd))
                        } else {
                            None
                        },
                        time_label: format_timestamp_ms(run.created_at_ms),
                        summary: run.summary.clone(),
                        linked_pr,
                        linked_issue,
                    }
                })
                .collect();

            ForgeStewardStateView {
                revision,
                bound: summary.bound,
                enabled: summary.enabled,
                remote_only: summary.remote_only,
                bot_id: binding.map(|b| b.bot_id.as_str().to_string()),
                bot_name: summary.bot_name,
                status_label: health.effective_status_label,
                status_tone: map_tone(health.effective_tone),
                capsule_metric: summary.capsule_metric,
                worker_occupancy_label: health.worker_occupancy_label,
                pending_approval_count: health.pending_approval_count,
                health_alert: health.alert_message,
                budget_label,
                budget_ratio_pct,
                preset_index,
                rules,
                bots,
                workflows,
                pending_offers,
                runs,
                saving: cache.steward_saving,
            }
        };
        self.steward.set(view);
    }

    fn save_steward_binding(
        &self,
        bot_id: vibex_core::BotId,
        policy: RepoAutomationPolicy,
        notice_label: &'static str,
    ) {
        let (repo, ws_id, poll_interval_secs, daily_budget_micro_usd, max_concurrent_workers) = {
            let cache = self.cache.borrow();
            let existing = cache.steward_binding.as_ref();
            (
                cache.repo.clone(),
                cache.workspace_id.clone(),
                existing.map(|b| b.poll_interval_secs).unwrap_or(120),
                existing
                    .map(|b| b.daily_budget_micro_usd)
                    .unwrap_or(Some(10_000_000)),
                existing.map(|b| b.max_concurrent_workers).unwrap_or(2),
            )
        };
        let Some(repo) = repo else {
            return;
        };
        self.cache.borrow_mut().steward_saving = true;
        self.error.set(None);
        self.notice.set(None);
        self.project_steward_state();

        let input = BindRepoStewardInput {
            repo,
            bot_id,
            primary_project_id: None,
            primary_workspace_id: ws_id,
            account_login: None,
            also_grant_project: true,
            policy: Some(policy),
            poll_interval_secs: Some(poll_interval_secs),
            daily_budget_micro_usd,
            max_concurrent_workers: Some(max_concurrent_workers),
        };
        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move { backend.bind_repo_steward(input).await })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.cache.borrow_mut().steward_saving = false;
            match res {
                Ok(Ok(outcome)) => {
                    ctrl.cache.borrow_mut().steward_binding = Some(outcome.binding);
                    ctrl.notice.set(Some(notice_label.into()));
                    ctrl.project_steward_state();
                }
                Ok(Err(err)) => {
                    ctrl.error.set(Some(err.message.into()));
                    ctrl.project_steward_state();
                }
                Err(err) => {
                    ctrl.error.set(Some(err.to_string().into()));
                    ctrl.project_steward_state();
                }
            }
        });
    }

    fn bind_steward(&self, bot_id_raw: String) {
        let Ok(bot_id) = vibex_core::BotId::parse(bot_id_raw) else {
            return;
        };
        let policy = self
            .cache
            .borrow()
            .steward_binding
            .as_ref()
            .map(|b| b.policy.clone())
            .unwrap_or_default();
        self.save_steward_binding(
            bot_id,
            policy,
            copy::text("Repo Steward assigned", "已指派仓库管家", "已指派倉庫管家"),
        );
    }

    fn create_and_bind_steward(&self) {
        let (repo, ws_id, existing_policy) = {
            let cache = self.cache.borrow();
            (
                cache.repo.clone(),
                cache.workspace_id.clone(),
                cache
                    .steward_binding
                    .as_ref()
                    .map(|b| b.policy.clone())
                    .unwrap_or_default(),
            )
        };
        let Some(repo) = repo else {
            return;
        };
        self.cache.borrow_mut().steward_saving = true;
        self.error.set(None);
        self.notice.set(None);
        self.project_steward_state();

        let ctrl = self.clone();
        let backend = self.backend.clone();
        let bot_backend = self.bot_backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move {
                    let bot = bot_backend
                        .create_bot(CreateBotRequest {
                            name: format!("{} Steward", repo.name),
                            description: Some(format!(
                                "Dedicated Repo Steward monitoring {}",
                                repo.full_name()
                            )),
                            template_id: Some(BotTemplateId::RepoSteward),
                            avatar: None,
                            reply_style: None,
                            soul: None,
                            default_runtime: None,
                            autonomy_preset: None,
                            execution_policy: None,
                            allowed_project_ids: Vec::new(),
                            skill_project_ids: Vec::new(),
                            memory_config: None,
                            look_around: None,
                        })
                        .await
                        .map_err(|err| err.message)?;
                    let outcome = backend
                        .bind_repo_steward(BindRepoStewardInput {
                            repo,
                            bot_id: bot.id,
                            primary_project_id: None,
                            primary_workspace_id: ws_id,
                            account_login: None,
                            also_grant_project: true,
                            policy: Some(existing_policy),
                            poll_interval_secs: Some(120),
                            daily_budget_micro_usd: Some(10_000_000),
                            max_concurrent_workers: Some(2),
                        })
                        .await
                        .map_err(|err| err.message)?;
                    Ok::<_, String>(outcome.binding)
                })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.cache.borrow_mut().steward_saving = false;
            match res {
                Ok(Ok(binding)) => {
                    ctrl.cache.borrow_mut().steward_binding = Some(binding);
                    ctrl.notice.set(Some(
                        copy::text(
                            "Created and assigned Repo Steward",
                            "已创建并绑定仓库管家",
                            "已建立並綁定倉庫管家",
                        )
                        .into(),
                    ));
                    ctrl.refresh_steward_state(false);
                }
                Ok(Err(msg)) => {
                    ctrl.error.set(Some(msg.into()));
                    ctrl.project_steward_state();
                }
                Err(err) => {
                    ctrl.error.set(Some(err.to_string().into()));
                    ctrl.project_steward_state();
                }
            }
        });
    }

    fn unbind_steward(&self) {
        let Some(repo_key) = self
            .cache
            .borrow()
            .repo
            .as_ref()
            .map(ForgeRepoRef::repo_key)
        else {
            return;
        };
        self.cache.borrow_mut().steward_saving = true;
        self.error.set(None);
        self.notice.set(None);
        self.project_steward_state();

        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move { backend.unbind_repo_steward(repo_key).await })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.cache.borrow_mut().steward_saving = false;
            match res {
                Ok(Ok(_)) => {
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        cache.steward_binding = None;
                        cache.steward_pending_offers.clear();
                        cache.steward_active_worker_count = 0;
                        cache.steward_quota_resume_at_ms = None;
                    }
                    ctrl.notice.set(Some(
                        copy::text(
                            "Repo Steward unbound",
                            "已解除仓库管家绑定",
                            "已解除倉庫管家綁定",
                        )
                        .into(),
                    ));
                    ctrl.project_steward_state();
                }
                Ok(Err(err)) => {
                    ctrl.error.set(Some(err.message.into()));
                    ctrl.project_steward_state();
                }
                Err(err) => {
                    ctrl.error.set(Some(err.to_string().into()));
                    ctrl.project_steward_state();
                }
            }
        });
    }

    fn toggle_steward_enabled(&self, enabled: bool) {
        let Some(repo_key) = self
            .cache
            .borrow()
            .repo
            .as_ref()
            .map(ForgeRepoRef::repo_key)
        else {
            return;
        };
        self.cache.borrow_mut().steward_saving = true;
        self.error.set(None);
        self.notice.set(None);
        self.project_steward_state();

        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move { backend.set_repo_steward_enabled(repo_key, enabled).await })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.cache.borrow_mut().steward_saving = false;
            match res {
                Ok(Ok(binding)) => {
                    ctrl.cache.borrow_mut().steward_binding = binding;
                    ctrl.notice.set(Some(
                        if enabled {
                            copy::text("Repo Steward resumed", "仓库管家已恢复", "倉庫管家已恢復")
                        } else {
                            copy::text("Repo Steward paused", "仓库管家已暂停", "倉庫管家已暫停")
                        }
                        .into(),
                    ));
                    ctrl.project_steward_state();
                }
                Ok(Err(err)) => {
                    ctrl.error.set(Some(err.message.into()));
                    ctrl.project_steward_state();
                }
                Err(err) => {
                    ctrl.error.set(Some(err.to_string().into()));
                    ctrl.project_steward_state();
                }
            }
        });
    }

    fn apply_steward_preset(&self, idx: u8) {
        let Some(preset) = StewardPolicyPreset::ALL.get(idx as usize).copied() else {
            return;
        };
        let Some((bot_id, mut policy)) = self
            .cache
            .borrow()
            .steward_binding
            .as_ref()
            .map(|b| (b.bot_id.clone(), b.policy.clone()))
        else {
            return;
        };
        preset.apply_to_policy(&mut policy);
        self.save_steward_binding(
            bot_id,
            policy,
            copy::text("Policy preset updated", "策略预设已更新", "策略預設已更新"),
        );
    }

    fn cycle_steward_rule(&self, key_index: u8) {
        let Some(rule) = StewardPolicyRuleKey::ALL.get(key_index as usize).copied() else {
            return;
        };
        let Some((bot_id, mut policy)) = self
            .cache
            .borrow()
            .steward_binding
            .as_ref()
            .map(|b| (b.bot_id.clone(), b.policy.clone()))
        else {
            return;
        };
        let next = next_automation_rule_mode(rule.mode(&policy));
        rule.set_mode(&mut policy, next);
        self.save_steward_binding(
            bot_id,
            policy,
            copy::text(
                "Automation rule updated",
                "自动化规则已更新",
                "自動化規則已更新",
            ),
        );
    }

    fn accept_steward_offer(&self, bot_id_raw: String, offer_id: String) {
        let Ok(bot_id) = vibex_core::BotId::parse(bot_id_raw) else {
            return;
        };
        self.cache.borrow_mut().steward_saving = true;
        self.error.set(None);
        self.notice.set(None);
        self.project_steward_state();

        let ctrl = self.clone();
        let bot_backend = self.bot_backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move { bot_backend.accept_offer(bot_id, offer_id, None).await })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.cache.borrow_mut().steward_saving = false;
            match res {
                Ok(Ok(_)) => {
                    ctrl.notice.set(Some(
                        copy::text(
                            "Steward action approved",
                            "已批准管家执行",
                            "已核准管家執行",
                        )
                        .into(),
                    ));
                    ctrl.refresh_steward_state(false);
                }
                Ok(Err(err)) => {
                    ctrl.error.set(Some(err.message.into()));
                    ctrl.project_steward_state();
                }
                Err(err) => {
                    ctrl.error.set(Some(err.to_string().into()));
                    ctrl.project_steward_state();
                }
            }
        });
    }

    pub(crate) fn open_pr_detail(&self, number: u64) {
        let ws_id = self.cache.borrow().workspace_id.clone();
        let repo = self.cache.borrow().repo.clone();
        self.open.set(true);
        self.busy.set(true);
        self.error.set(None);
        self.failed_log_tail.set(None);

        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let detail_res = {
                let backend = backend.clone();
                let ws_id = ws_id.clone();
                let repo = repo.clone();
                crate::runtime::handle()
                    .spawn(
                        async move { backend.get_change_request_detail(ws_id, repo, number).await },
                    )
                    .await
            };
            if !ctrl.alive.get() {
                return;
            }
            match detail_res {
                Ok(Ok(detail)) => {
                    let head_sha = detail.summary.head_sha.clone();
                    let files_res = {
                        let backend = backend.clone();
                        let ws_id = ws_id.clone();
                        let repo = Some(detail.summary.repo.clone());
                        crate::runtime::handle()
                            .spawn(async move {
                                backend
                                    .get_change_request_diff(ws_id, repo, number, Some(head_sha))
                                    .await
                            })
                            .await
                    };
                    if !ctrl.alive.get() {
                        return;
                    }
                    let files = match files_res {
                        Ok(Ok(f)) => f,
                        _ => Vec::new(),
                    };
                    let view = build_pr_detail_view(&detail, &files);
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        cache.repo = Some(detail.summary.repo.clone());
                        cache.active_pr_detail = Some(detail);
                        cache.active_pr_files = files;
                    }
                    ctrl.detail.set(ForgeDetailKind::Pr(Box::new(view)));
                    ctrl.busy.set(false);
                }
                Ok(Err(err)) => {
                    ctrl.busy.set(false);
                    ctrl.error.set(Some(err.message.into()));
                }
                Err(err) => {
                    ctrl.busy.set(false);
                    ctrl.error.set(Some(err.to_string().into()));
                }
            }
        });
    }

    fn open_issue_detail(&self, number: u64) {
        let ws_id = self.cache.borrow().workspace_id.clone();
        let repo = self.cache.borrow().repo.clone();
        self.busy.set(true);
        self.error.set(None);

        let ctrl = self.clone();
        let backend = self.backend.clone();
        detach(async move {
            let res = crate::runtime::handle()
                .spawn(async move { backend.get_issue_detail(ws_id, repo, number).await })
                .await;
            if !ctrl.alive.get() {
                return;
            }
            ctrl.busy.set(false);
            match res {
                Ok(Ok(detail)) => {
                    let is_open = detail.summary.state.eq_ignore_ascii_case("open");
                    let view = ForgeIssueDetailView {
                        number: detail.summary.number,
                        title: detail.summary.title.clone(),
                        author: detail.summary.author_login.clone(),
                        body: detail.body.clone(),
                        state_label: if is_open {
                            copy::text("Open", "开放", "開放").to_string()
                        } else {
                            copy::text("Closed", "已关闭", "已關閉").to_string()
                        },
                        state_tone: if is_open {
                            ForgeTone::Success
                        } else {
                            ForgeTone::Neutral
                        },
                        labels: detail.summary.labels.clone(),
                        comments: detail
                            .comments
                            .iter()
                            .map(|c| ForgeCommentRowView {
                                id: c.id.clone(),
                                author: c.author_login.clone(),
                                body: c.body.clone(),
                                created_at: format_timestamp_ms(c.created_at_ms),
                            })
                            .collect(),
                        linked_session_count: detail.summary.linked_session_ids.len(),
                        linked_session_ids: detail.summary.linked_session_ids.clone(),
                        linked_pr_numbers: detail.summary.linked_pr_numbers.clone(),
                        linked_bot_item_ids: detail.summary.linked_bot_item_ids.clone(),
                    };
                    {
                        let mut cache = ctrl.cache.borrow_mut();
                        cache.repo = Some(detail.summary.repo.clone());
                        cache.active_issue_detail = Some(detail);
                    }
                    ctrl.detail.set(ForgeDetailKind::Issue(Box::new(view)));
                }
                Ok(Err(err)) => ctrl.error.set(Some(err.message.into())),
                Err(err) => ctrl.error.set(Some(err.to_string().into())),
            }
        });
    }

    pub(crate) fn host(&self, callbacks: ForgeNavigationCallbacks) -> ForgeHost {
        let ForgeNavigationCallbacks {
            resolve_workspace,
            list_workspaces,
            on_start_prompt,
            on_open_session,
        } = callbacks;
        ForgeHost {
            feature_enabled: self.feature_enabled,
            open: self.open,
            corner_status_tone: self.corner_status_tone,
            repo_label: self.repo_label,
            workspaces: self.workspaces,
            active_workspace_id: self.active_workspace_id,
            readiness_notice: self.readiness_notice,
            stale: self.stale,
            busy: self.busy,
            has_more: self.has_more,
            error: self.error,
            notice: self.notice,
            available_tabs: self.available_tabs,
            active_tab: self.active_tab,
            state_filter: self.state_filter,
            search_query: self.search_query,
            review_requested_only: self.review_requested_only,
            prs: self.prs,
            issues: self.issues,
            ci_runs: self.ci_runs,
            releases: self.releases,
            steward: self.steward,
            detail: self.detail,
            failed_log_tail: self.failed_log_tail,
            branch_card: self.branch_card,
            comment_draft: self.comment_draft,
            create_pr_title: self.create_pr_title,
            create_pr_body: self.create_pr_body,
            create_pr_base: self.create_pr_base,
            create_pr_head: self.create_pr_head,
            create_pr_draft: self.create_pr_draft,
            create_issue_title: self.create_issue_title,
            create_issue_body: self.create_issue_body,
            on_open: {
                let ctrl = self.clone();
                let resolve_workspace = resolve_workspace.clone();
                let list_workspaces = list_workspaces.clone();
                Rc::new(move || {
                    ctrl.workspaces.set(list_workspaces());
                    ctrl.open_repo_hub(resolve_workspace());
                })
            },
            on_close: {
                let ctrl = self.clone();
                Rc::new(move || {
                    ctrl.detail.set(ForgeDetailKind::None);
                    ctrl.open.set(false);
                })
            },
            on_refresh: {
                let ctrl = self.clone();
                let list_workspaces = list_workspaces.clone();
                Rc::new(move || {
                    ctrl.workspaces.set(list_workspaces());
                    match ctrl.detail.get_untracked() {
                        ForgeDetailKind::Pr(pr) => ctrl.open_pr_detail(pr.number),
                        ForgeDetailKind::Issue(issue) => ctrl.open_issue_detail(issue.number),
                        ForgeDetailKind::ConfirmMerge { pr_number, .. }
                        | ForgeDetailKind::SubmitReview { pr_number, .. } => {
                            ctrl.open_pr_detail(pr_number);
                        }
                        _ => ctrl.refresh_active_tab(),
                    }
                })
            },
            on_load_more: {
                let ctrl = self.clone();
                Rc::new(move || ctrl.load_more_active_tab())
            },
            on_select_workspace: {
                let ctrl = self.clone();
                Rc::new(move |ws_id| {
                    if let Ok(parsed) = WorkspaceId::parse(ws_id) {
                        ctrl.select_workspace(parsed);
                    }
                })
            },
            on_select_tab: {
                let ctrl = self.clone();
                Rc::new(move |tab| {
                    ctrl.active_tab.set(tab);
                    ctrl.refresh_active_tab();
                })
            },
            on_select_filter: {
                let ctrl = self.clone();
                Rc::new(move |filter| {
                    ctrl.state_filter.set(filter);
                    ctrl.refresh_active_tab();
                })
            },
            on_submit_search: {
                let ctrl = self.clone();
                Rc::new(move || ctrl.refresh_active_tab())
            },
            on_toggle_review_requested: {
                let ctrl = self.clone();
                Rc::new(move || {
                    ctrl.review_requested_only
                        .set(!ctrl.review_requested_only.get_untracked());
                    ctrl.refresh_active_tab();
                })
            },
            on_open_pr: {
                let ctrl = self.clone();
                Rc::new(move |number| ctrl.open_pr_detail(number))
            },
            on_open_issue: {
                let ctrl = self.clone();
                Rc::new(move |number| ctrl.open_issue_detail(number))
            },
            on_open_session: {
                let ctrl = self.clone();
                let on_open_session = on_open_session.clone();
                Rc::new(move |session_id| {
                    ctrl.open.set(false);
                    on_open_session(session_id);
                })
            },
            on_back_detail: {
                let ctrl = self.clone();
                Rc::new(move || {
                    let current = ctrl.detail.get_untracked();
                    match current {
                        ForgeDetailKind::ConfirmMerge { .. }
                        | ForgeDetailKind::SubmitReview { .. } => {
                            let restored = {
                                let cache = ctrl.cache.borrow();
                                cache
                                    .active_pr_detail
                                    .as_ref()
                                    .map(|d| build_pr_detail_view(d, &cache.active_pr_files))
                            };
                            if let Some(view) = restored {
                                ctrl.detail.set(ForgeDetailKind::Pr(Box::new(view)));
                            } else {
                                ctrl.detail.set(ForgeDetailKind::None);
                            }
                        }
                        _ => {
                            ctrl.failed_log_tail.set(None);
                            ctrl.detail.set(ForgeDetailKind::None);
                        }
                    }
                })
            },
            on_open_create_pr: {
                let ctrl = self.clone();
                let resolve_workspace = resolve_workspace.clone();
                let list_workspaces = list_workspaces.clone();
                Rc::new(move || {
                    ctrl.workspaces.set(list_workspaces());
                    ctrl.open_create_pr(resolve_workspace());
                })
            },
            on_submit_create_pr: {
                let ctrl = self.clone();
                let resolve_workspace = resolve_workspace.clone();
                Rc::new(move || {
                    let Some(ws_id) = ctrl
                        .cache
                        .borrow()
                        .workspace_id
                        .clone()
                        .or_else(|| resolve_workspace())
                    else {
                        return;
                    };
                    let Some(repo) = ctrl.cache.borrow().repo.clone() else {
                        ctrl.error.set(Some(
                            copy::text(
                                "Repository metadata is not loaded yet.",
                                "仓库信息尚未加载完成。",
                                "儲存庫資訊尚未載入完成。",
                            )
                            .into(),
                        ));
                        return;
                    };
                    let title = ctrl.create_pr_title.get_untracked().trim().to_string();
                    if title.is_empty() {
                        return;
                    }
                    let input = CreateChangeRequestInput {
                        workspace_id: ws_id,
                        repo,
                        title,
                        body: ctrl.create_pr_body.get_untracked(),
                        head_ref: ctrl.create_pr_head.get_untracked().trim().to_string(),
                        base_ref: ctrl.create_pr_base.get_untracked().trim().to_string(),
                        draft: ctrl.create_pr_draft.get_untracked(),
                        reviewers: Vec::new(),
                        labels: Vec::new(),
                        session_id: None,
                        linked_issue_number: None,
                    };
                    let key = ctrl.next_idempotency_key("create_pr");
                    ctrl.busy.set(true);
                    ctrl.error.set(None);
                    let ctrl_clone = ctrl.clone();
                    let backend = ctrl.backend.clone();
                    detach(async move {
                        let res = crate::runtime::handle()
                            .spawn(async move { backend.create_change_request(key, input).await })
                            .await;
                        if !ctrl_clone.alive.get() {
                            return;
                        }
                        ctrl_clone.busy.set(false);
                        match res {
                            Ok(Ok(receipt)) => {
                                ctrl_clone.create_pr_title.set(String::new());
                                ctrl_clone.create_pr_body.set(String::new());
                                ctrl_clone.notice.set(Some(
                                    copy::text(
                                        "Pull request created",
                                        "合并请求已创建",
                                        "合併請求已建立",
                                    )
                                    .into(),
                                ));
                                if let Some(num) = receipt.entity_number {
                                    ctrl_clone.open_pr_detail(num);
                                } else {
                                    ctrl_clone.detail.set(ForgeDetailKind::None);
                                    ctrl_clone.refresh_active_tab();
                                }
                            }
                            Ok(Err(err)) => ctrl_clone.error.set(Some(err.message.into())),
                            Err(err) => ctrl_clone.error.set(Some(err.to_string().into())),
                        }
                    });
                })
            },
            on_open_create_issue: {
                let ctrl = self.clone();
                let resolve_workspace = resolve_workspace.clone();
                let list_workspaces = list_workspaces.clone();
                Rc::new(move || {
                    ctrl.workspaces.set(list_workspaces());
                    ctrl.open_create_issue(resolve_workspace());
                })
            },
            on_submit_create_issue: {
                let ctrl = self.clone();
                Rc::new(move || {
                    let Some(repo) = ctrl.cache.borrow().repo.clone() else {
                        ctrl.error.set(Some(
                            copy::text(
                                "Repository metadata is not loaded yet.",
                                "仓库信息尚未加载完成。",
                                "儲存庫資訊尚未載入完成。",
                            )
                            .into(),
                        ));
                        return;
                    };
                    let title = ctrl.create_issue_title.get_untracked().trim().to_string();
                    if title.is_empty() {
                        return;
                    }
                    let input = CreateIssueInput {
                        repo,
                        title,
                        body: ctrl.create_issue_body.get_untracked(),
                        labels: Vec::new(),
                        assignees: Vec::new(),
                        session_id: None,
                    };
                    let key = ctrl.next_idempotency_key("create_issue");
                    ctrl.busy.set(true);
                    ctrl.error.set(None);
                    let ctrl_clone = ctrl.clone();
                    let backend = ctrl.backend.clone();
                    detach(async move {
                        let res = crate::runtime::handle()
                            .spawn(async move { backend.create_issue(key, input).await })
                            .await;
                        if !ctrl_clone.alive.get() {
                            return;
                        }
                        ctrl_clone.busy.set(false);
                        match res {
                            Ok(Ok(receipt)) => {
                                ctrl_clone.create_issue_title.set(String::new());
                                ctrl_clone.create_issue_body.set(String::new());
                                ctrl_clone.notice.set(Some(
                                    copy::text("Issue created", "议题已创建", "議題已建立").into(),
                                ));
                                if let Some(num) = receipt.entity_number {
                                    ctrl_clone.open_issue_detail(num);
                                } else {
                                    ctrl_clone.detail.set(ForgeDetailKind::None);
                                    ctrl_clone.refresh_active_tab();
                                }
                            }
                            Ok(Err(err)) => ctrl_clone.error.set(Some(err.message.into())),
                            Err(err) => ctrl_clone.error.set(Some(err.to_string().into())),
                        }
                    });
                })
            },
            on_post_comment: {
                let ctrl = self.clone();
                Rc::new(move |is_pr, number| {
                    let body = ctrl.comment_draft.get_untracked().trim().to_string();
                    if body.is_empty() {
                        return;
                    }
                    let Some(repo) = ctrl.cache.borrow().repo.clone() else {
                        return;
                    };
                    let input = PostCommentInput {
                        repo,
                        entity_kind: if is_pr {
                            ForgeEntityKind::Pr
                        } else {
                            ForgeEntityKind::Issue
                        },
                        entity_number: number,
                        body,
                    };
                    let key = ctrl.next_idempotency_key("comment");
                    ctrl.busy.set(true);
                    let ctrl_clone = ctrl.clone();
                    let backend = ctrl.backend.clone();
                    detach(async move {
                        let res = crate::runtime::handle()
                            .spawn(async move { backend.post_comment(key, input).await })
                            .await;
                        if !ctrl_clone.alive.get() {
                            return;
                        }
                        ctrl_clone.busy.set(false);
                        match res {
                            Ok(Ok(_)) => {
                                ctrl_clone.comment_draft.set(String::new());
                                ctrl_clone.notice.set(Some(
                                    copy::text("Comment posted", "评论已发送", "評論已傳送").into(),
                                ));
                                if is_pr {
                                    ctrl_clone.open_pr_detail(number);
                                } else {
                                    ctrl_clone.open_issue_detail(number);
                                }
                            }
                            Ok(Err(err)) => ctrl_clone.error.set(Some(err.message.into())),
                            Err(err) => ctrl_clone.error.set(Some(err.to_string().into())),
                        }
                    });
                })
            },
            on_open_submit_review: {
                let ctrl = self.clone();
                Rc::new(move |pr_number, title, can_approve| {
                    ctrl.error.set(None);
                    ctrl.detail.set(ForgeDetailKind::SubmitReview {
                        pr_number,
                        title,
                        can_approve,
                    });
                })
            },
            on_submit_review: {
                let ctrl = self.clone();
                Rc::new(move |pr_number, event_view, body| {
                    let Some(repo) = ctrl.cache.borrow().repo.clone() else {
                        return;
                    };
                    let event = match event_view {
                        ForgeReviewEventView::Comment => ReviewEvent::Comment,
                        ForgeReviewEventView::Approve => ReviewEvent::Approve,
                        ForgeReviewEventView::RequestChanges => ReviewEvent::RequestChanges,
                    };
                    let input = SubmitReviewInput {
                        repo,
                        pr_number,
                        event,
                        body,
                        human_confirmed: true,
                        include_local_drafts: true,
                    };
                    let key = ctrl.next_idempotency_key("review");
                    ctrl.busy.set(true);
                    let ctrl_clone = ctrl.clone();
                    let backend = ctrl.backend.clone();
                    detach(async move {
                        let res = crate::runtime::handle()
                            .spawn(async move { backend.submit_review(key, input).await })
                            .await;
                        if !ctrl_clone.alive.get() {
                            return;
                        }
                        ctrl_clone.busy.set(false);
                        match res {
                            Ok(Ok(_)) => {
                                ctrl_clone.notice.set(Some(
                                    copy::text("Review submitted", "评审已提交", "評審已提交")
                                        .into(),
                                ));
                                ctrl_clone.open_pr_detail(pr_number);
                            }
                            Ok(Err(err)) => ctrl_clone.error.set(Some(err.message.into())),
                            Err(err) => ctrl_clone.error.set(Some(err.to_string().into())),
                        }
                    });
                })
            },
            on_open_confirm_merge: {
                let ctrl = self.clone();
                Rc::new(move |pr_number, title, head_sha| {
                    ctrl.error.set(None);
                    ctrl.detail.set(ForgeDetailKind::ConfirmMerge {
                        pr_number,
                        title,
                        head_sha,
                    });
                })
            },
            on_merge_pr: {
                let ctrl = self.clone();
                Rc::new(move |pr_number, head_sha, method_view, delete_branch| {
                    let Some(repo) = ctrl.cache.borrow().repo.clone() else {
                        return;
                    };
                    let method = match method_view {
                        ForgeMergeMethodView::Merge => MergeMethod::Merge,
                        ForgeMergeMethodView::Squash => MergeMethod::Squash,
                        ForgeMergeMethodView::Rebase => MergeMethod::Rebase,
                    };
                    let input = MergeChangeRequestInput {
                        repo,
                        pr_number,
                        expected_head_sha: head_sha,
                        method,
                        delete_branch,
                        commit_title: None,
                        commit_message: None,
                    };
                    let key = ctrl.next_idempotency_key("merge");
                    ctrl.busy.set(true);
                    let ctrl_clone = ctrl.clone();
                    let backend = ctrl.backend.clone();
                    detach(async move {
                        let res = crate::runtime::handle()
                            .spawn(async move { backend.merge_change_request(key, input).await })
                            .await;
                        if !ctrl_clone.alive.get() {
                            return;
                        }
                        ctrl_clone.busy.set(false);
                        match res {
                            Ok(Ok(_)) => {
                                ctrl_clone.notice.set(Some(
                                    copy::text(
                                        "Pull request merged",
                                        "合并请求已合并",
                                        "合併請求已合併",
                                    )
                                    .into(),
                                ));
                                ctrl_clone.open_pr_detail(pr_number);
                            }
                            Ok(Err(err)) => ctrl_clone.error.set(Some(err.message.into())),
                            Err(err) => ctrl_clone.error.set(Some(err.to_string().into())),
                        }
                    });
                })
            },
            on_quote_comment: {
                let ctrl = self.clone();
                let on_start_prompt = on_start_prompt.clone();
                Rc::new(move |author, body| {
                    let pr_num = ctrl
                        .cache
                        .borrow()
                        .active_pr_detail
                        .as_ref()
                        .map(|d| d.summary.number)
                        .unwrap_or(0);
                    let title = if pr_num > 0 {
                        format!("Address PR #{pr_num} review comment")
                    } else {
                        "Address review comment".to_string()
                    };
                    let prompt = format!(
                        "Address this PR review comment from @{author}:\n\n> {}\n",
                        body.replace('\n', "\n> ")
                    );
                    ctrl.open.set(false);
                    on_start_prompt(title, prompt);
                })
            },
            on_toggle_file_viewed: {
                let ctrl = self.clone();
                Rc::new(move |pr_number, file_path, viewed| {
                    let (repo_key, head_sha) = {
                        let cache = ctrl.cache.borrow();
                        let Some(detail) = cache.active_pr_detail.as_ref() else {
                            return;
                        };
                        (
                            detail.summary.repo.repo_key(),
                            detail.summary.head_sha.clone(),
                        )
                    };
                    let ctrl_clone = ctrl.clone();
                    let backend = ctrl.backend.clone();
                    let file_path_for_rpc = file_path.clone();
                    detach(async move {
                        let res = crate::runtime::handle()
                            .spawn(async move {
                                backend
                                    .set_file_viewed(
                                        repo_key,
                                        pr_number,
                                        head_sha,
                                        file_path_for_rpc,
                                        viewed,
                                    )
                                    .await
                            })
                            .await;
                        if !ctrl_clone.alive.get() {
                            return;
                        }
                        if matches!(res, Ok(Ok(()))) {
                            let updated_view = {
                                let mut cache = ctrl_clone.cache.borrow_mut();
                                for file in &mut cache.active_pr_files {
                                    if file.path == file_path {
                                        file.viewed = viewed;
                                    }
                                }
                                cache
                                    .active_pr_detail
                                    .as_ref()
                                    .map(|d| build_pr_detail_view(d, &cache.active_pr_files))
                            };
                            if let Some(view) = updated_view {
                                ctrl_clone.detail.set(ForgeDetailKind::Pr(Box::new(view)));
                            }
                        }
                    });
                })
            },
            on_load_failed_log: {
                let ctrl = self.clone();
                Rc::new(move |run_id| {
                    let ws_id = ctrl.cache.borrow().workspace_id.clone();
                    let repo = ctrl.cache.borrow().repo.clone();
                    ctrl.busy.set(true);
                    let ctrl_clone = ctrl.clone();
                    let backend = ctrl.backend.clone();
                    detach(async move {
                        let res = crate::runtime::handle()
                            .spawn(async move {
                                backend
                                    .get_failed_log_tail(
                                        ws_id,
                                        repo,
                                        run_id,
                                        MOBILE_LOG_TAIL_CAP_BYTES,
                                    )
                                    .await
                            })
                            .await;
                        if !ctrl_clone.alive.get() {
                            return;
                        }
                        ctrl_clone.busy.set(false);
                        match res {
                            Ok(Ok(tail)) => {
                                ctrl_clone.failed_log_tail.set(Some(tail.content.into()))
                            }
                            Ok(Err(err)) => ctrl_clone.error.set(Some(err.message.into())),
                            Err(err) => ctrl_clone.error.set(Some(err.to_string().into())),
                        }
                    });
                })
            },
            on_rerun_ci: {
                let ctrl = self.clone();
                Rc::new(move |run_id| {
                    let Some(repo) = ctrl.cache.borrow().repo.clone() else {
                        ctrl.error.set(Some(
                            copy::text(
                                "Repository metadata is not loaded yet.",
                                "仓库信息尚未加载完成。",
                                "儲存庫資訊尚未載入完成。",
                            )
                            .into(),
                        ));
                        return;
                    };
                    let input = RerunCiInput {
                        repo,
                        run_id,
                        failed_only: true,
                    };
                    let key = ctrl.next_idempotency_key("rerun_ci");
                    ctrl.busy.set(true);
                    ctrl.error.set(None);
                    let ctrl_clone = ctrl.clone();
                    let backend = ctrl.backend.clone();
                    detach(async move {
                        let res = crate::runtime::handle()
                            .spawn(async move { backend.rerun_ci(key, input).await })
                            .await;
                        if !ctrl_clone.alive.get() {
                            return;
                        }
                        ctrl_clone.busy.set(false);
                        match res {
                            Ok(Ok(_)) => {
                                ctrl_clone.notice.set(Some(
                                    copy::text(
                                        "CI rerun requested",
                                        "已请求重新运行 CI",
                                        "已請求重新執行 CI",
                                    )
                                    .into(),
                                ));
                                match ctrl_clone.detail.get_untracked() {
                                    ForgeDetailKind::Pr(pr) => ctrl_clone.open_pr_detail(pr.number),
                                    _ => ctrl_clone.refresh_active_tab(),
                                }
                            }
                            Ok(Err(err)) => ctrl_clone.error.set(Some(err.message.into())),
                            Err(err) => ctrl_clone.error.set(Some(err.to_string().into())),
                        }
                    });
                })
            },
            on_triage_ci: {
                let ctrl = self.clone();
                Rc::new(move |run_id| {
                    let ws_id = ctrl.cache.borrow().workspace_id.clone();
                    let repo = ctrl.cache.borrow().repo.clone();
                    let row = ctrl
                        .ci_runs
                        .get_untracked()
                        .into_iter()
                        .find(|r| r.run_id == run_id);
                    let input = TriageCiRunInput {
                        workspace_id: ws_id,
                        repo,
                        run_id,
                        branch: row.as_ref().map(|r| r.head_branch.clone()),
                        head_sha: None,
                        workflow_name: row.as_ref().map(|r| r.workflow_name.clone()),
                        pr_number: None,
                        event_name: None,
                        auto_execute: true,
                    };
                    ctrl.busy.set(true);
                    ctrl.error.set(None);
                    let ctrl_clone = ctrl.clone();
                    let backend = ctrl.backend.clone();
                    detach(async move {
                        let res = crate::runtime::handle()
                            .spawn(async move { backend.triage_ci_run(input).await })
                            .await;
                        if !ctrl_clone.alive.get() {
                            return;
                        }
                        ctrl_clone.busy.set(false);
                        match res {
                            Ok(Ok(outcome)) => {
                                ctrl_clone.notice.set(Some(outcome.summary.into()));
                                if outcome.action_taken == CiTriageAction::AutoReranFlake {
                                    ctrl_clone.refresh_active_tab();
                                }
                            }
                            Ok(Err(err)) => ctrl_clone.error.set(Some(err.message.into())),
                            Err(err) => ctrl_clone.error.set(Some(err.to_string().into())),
                        }
                    });
                })
            },
            on_cancel_ci: {
                let ctrl = self.clone();
                Rc::new(move |run_id| {
                    let Some(repo) = ctrl.cache.borrow().repo.clone() else {
                        ctrl.error.set(Some(
                            copy::text(
                                "Repository metadata is not loaded yet.",
                                "仓库信息尚未加载完成。",
                                "儲存庫資訊尚未載入完成。",
                            )
                            .into(),
                        ));
                        return;
                    };
                    let input = CancelCiRunInput { repo, run_id };
                    let key = ctrl.next_idempotency_key("cancel_ci");
                    ctrl.busy.set(true);
                    ctrl.error.set(None);
                    let ctrl_clone = ctrl.clone();
                    let backend = ctrl.backend.clone();
                    detach(async move {
                        let res = crate::runtime::handle()
                            .spawn(async move { backend.cancel_ci_run(key, input).await })
                            .await;
                        if !ctrl_clone.alive.get() {
                            return;
                        }
                        ctrl_clone.busy.set(false);
                        match res {
                            Ok(Ok(_)) => {
                                ctrl_clone.notice.set(Some(
                                    copy::text(
                                        "CI run cancellation requested",
                                        "已请求取消运行中的 CI",
                                        "已請求取消執行中的 CI",
                                    )
                                    .into(),
                                ));
                                ctrl_clone.refresh_active_tab();
                            }
                            Ok(Err(err)) => ctrl_clone.error.set(Some(err.message.into())),
                            Err(err) => ctrl_clone.error.set(Some(err.to_string().into())),
                        }
                    });
                })
            },
            on_fix_ci: {
                let ctrl = self.clone();
                let on_start_prompt = on_start_prompt.clone();
                Rc::new(move |pr_number| {
                    let ws_id = ctrl.cache.borrow().workspace_id.clone();
                    let repo = ctrl.cache.borrow().repo.clone();
                    let ctrl_clone = ctrl.clone();
                    let backend = ctrl.backend.clone();
                    let on_start_prompt = on_start_prompt.clone();
                    detach(async move {
                        let detail_res = {
                            let backend = backend.clone();
                            let ws_id = ws_id.clone();
                            let repo = repo.clone();
                            crate::runtime::handle()
                                .spawn(async move {
                                    backend
                                        .get_change_request_detail(ws_id, repo, pr_number)
                                        .await
                                })
                                .await
                        };
                        if !ctrl_clone.alive.get() {
                            return;
                        }
                        let Ok(Ok(detail)) = detail_res else {
                            return;
                        };
                        let failed_run_id = detail
                            .checks
                            .iter()
                            .find(|c| c.status == CheckRollupState::Failing)
                            .and_then(|c| c.run_id);
                        let tail = if let Some(run_id) = failed_run_id {
                            let backend = backend.clone();
                            let repo = Some(detail.summary.repo.clone());
                            crate::runtime::handle()
                                .spawn(async move {
                                    backend
                                        .get_failed_log_tail(
                                            ws_id,
                                            repo,
                                            run_id,
                                            MOBILE_LOG_TAIL_CAP_BYTES,
                                        )
                                        .await
                                })
                                .await
                                .ok()
                                .and_then(Result::ok)
                        } else {
                            None
                        };
                        let fallback_tail = RedactedLogTail {
                            repo: detail.summary.repo.clone(),
                            run_id: failed_run_id.unwrap_or(0),
                            failure_categories: Vec::new(),
                            content: String::new(),
                            truncated: false,
                            redacted_secrets_count: 0,
                        };
                        let prompt = build_fix_ci_prompt(
                            &detail.summary,
                            tail.as_ref().unwrap_or(&fallback_tail),
                        );
                        ctrl_clone.open.set(false);
                        on_start_prompt(format!("Fix CI PR #{}", detail.summary.number), prompt);
                    });
                })
            },
            on_work_on_issue: {
                let ctrl = self.clone();
                let on_start_prompt = on_start_prompt.clone();
                Rc::new(move |_issue_number| {
                    let issue = ctrl.cache.borrow().active_issue_detail.clone();
                    if let Some(detail) = issue {
                        let prompt = build_work_on_issue_prompt(&detail.summary, &detail.body);
                        ctrl.open.set(false);
                        on_start_prompt(
                            format!("Issue #{}: {}", detail.summary.number, detail.summary.title),
                            prompt,
                        );
                    }
                })
            },
            on_handoff_issue_to_bot: {
                let ctrl = self.clone();
                let resolve_workspace = resolve_workspace.clone();
                Rc::new(move |issue_number| {
                    let (ws_id, repo) = {
                        let cache = ctrl.cache.borrow();
                        let ws = cache.workspace_id.clone().or_else(|| resolve_workspace());
                        (ws, cache.repo.clone())
                    };
                    let (Some(workspace_id), Some(repo)) = (ws_id, repo) else {
                        return;
                    };
                    let input = DispatchIssueToBotInput {
                        workspace_id,
                        repo,
                        issue_number,
                        bot_id: None,
                        instruction: None,
                    };
                    ctrl.busy.set(true);
                    let ctrl_clone = ctrl.clone();
                    let backend = ctrl.backend.clone();
                    detach(async move {
                        let res = crate::runtime::handle()
                            .spawn(async move { backend.dispatch_issue_to_bot(input).await })
                            .await;
                        if !ctrl_clone.alive.get() {
                            return;
                        }
                        ctrl_clone.busy.set(false);
                        match res {
                            Ok(Ok(_)) => ctrl_clone.notice.set(Some(
                                copy::text("Handed off to Bot", "已交由助手处理", "已交由助手處理")
                                    .into(),
                            )),
                            Ok(Err(err)) => ctrl_clone.error.set(Some(err.message.into())),
                            Err(err) => ctrl_clone.error.set(Some(err.to_string().into())),
                        }
                    });
                })
            },
            on_branch_card_action: {
                let ctrl = self.clone();
                let resolve_workspace = resolve_workspace.clone();
                let on_start_prompt = on_start_prompt.clone();
                Rc::new(move |slot| {
                    let action = {
                        let cache = ctrl.cache.borrow();
                        if slot == "secondary" {
                            cache.secondary_branch_action.clone()
                        } else {
                            cache.primary_branch_action.clone()
                        }
                    };
                    let Some(action) = action else {
                        return;
                    };
                    match action {
                        BranchForgeCardAction::OpenSetupGuide
                        | BranchForgeCardAction::OpenRepoHub => {
                            ctrl.open_repo_hub(resolve_workspace());
                        }
                        BranchForgeCardAction::CreateChangeRequest => {
                            ctrl.open_create_pr(resolve_workspace());
                        }
                        BranchForgeCardAction::OpenChangeRequest { pr_number }
                        | BranchForgeCardAction::ConfirmMerge { pr_number, .. } => {
                            ctrl.open_pr_detail(pr_number);
                        }
                        BranchForgeCardAction::FixCiWithAgent { pr_number } => {
                            let ws_id = ctrl.cache.borrow().workspace_id.clone();
                            let repo = ctrl.cache.borrow().repo.clone();
                            let ctrl_clone = ctrl.clone();
                            let backend = ctrl.backend.clone();
                            let on_start_prompt = on_start_prompt.clone();
                            detach(async move {
                                let Ok(Ok((detail, log_tail))) = crate::runtime::handle()
                                    .spawn(async move {
                                        let detail = backend
                                            .get_change_request_detail(
                                                ws_id.clone(),
                                                repo.clone(),
                                                pr_number,
                                            )
                                            .await?;
                                        let failed_run_id = detail
                                            .checks
                                            .iter()
                                            .find(|c| {
                                                c.status == vibex_core::CheckRollupState::Failing
                                            })
                                            .and_then(|c| c.run_id);
                                        let log_tail = if let Some(run_id) = failed_run_id {
                                            backend
                                                .get_failed_log_tail(
                                                    ws_id,
                                                    Some(detail.summary.repo.clone()),
                                                    run_id,
                                                    MOBILE_LOG_TAIL_CAP_BYTES,
                                                )
                                                .await
                                                .ok()
                                        } else {
                                            None
                                        };
                                        Ok::<_, vibex_backend::BackendError>((detail, log_tail))
                                    })
                                    .await
                                else {
                                    return;
                                };
                                if !ctrl_clone.alive.get() {
                                    return;
                                }
                                let tail = log_tail.unwrap_or_else(|| RedactedLogTail {
                                    repo: detail.summary.repo.clone(),
                                    run_id: 0,
                                    failure_categories: Vec::new(),
                                    content: String::new(),
                                    truncated: false,
                                    redacted_secrets_count: 0,
                                });
                                let prompt = build_fix_ci_prompt(&detail.summary, &tail);
                                on_start_prompt(
                                    format!("Fix CI PR #{}", detail.summary.number),
                                    prompt,
                                );
                            });
                        }
                        action @ (BranchForgeCardAction::CleanupWorktree { .. }
                        | BranchForgeCardAction::KeepWorktree { .. }) => {
                            let (decision, pr_number, worktree_path) = match action {
                                BranchForgeCardAction::CleanupWorktree {
                                    pr_number,
                                    worktree_path,
                                } => (MergeCleanupStatus::Cleaned, pr_number, worktree_path),
                                BranchForgeCardAction::KeepWorktree {
                                    pr_number,
                                    worktree_path,
                                } => (MergeCleanupStatus::Kept, pr_number, worktree_path),
                                _ => unreachable!(),
                            };
                            let Some(repo_key) = ctrl
                                .cache
                                .borrow()
                                .repo
                                .as_ref()
                                .map(ForgeRepoRef::repo_key)
                            else {
                                return;
                            };
                            let backend = ctrl.backend.clone();
                            let ctrl_clone = ctrl.clone();
                            detach(async move {
                                let input = MergeCleanupDecisionInput {
                                    repo_key,
                                    pr_number,
                                    worktree_path,
                                    decision,
                                    client_id: Some("mobile".to_string()),
                                };
                                let _ = crate::runtime::handle()
                                    .spawn(async move { backend.decide_cleanup_offer(input).await })
                                    .await;
                                if let Some(ws) = ctrl_clone.cache.borrow().workspace_id.clone() {
                                    let branch = ctrl_clone.cache.borrow().branch_name.clone();
                                    ctrl_clone.refresh_branch_status(ws, branch);
                                }
                            });
                        }
                    }
                })
            },
            on_bind_steward: {
                let ctrl = self.clone();
                Rc::new(move |bot_id| ctrl.bind_steward(bot_id))
            },
            on_create_and_bind_steward: {
                let ctrl = self.clone();
                Rc::new(move || ctrl.create_and_bind_steward())
            },
            on_unbind_steward: {
                let ctrl = self.clone();
                Rc::new(move || ctrl.unbind_steward())
            },
            on_toggle_steward_enabled: {
                let ctrl = self.clone();
                Rc::new(move |enabled| ctrl.toggle_steward_enabled(enabled))
            },
            on_apply_steward_preset: {
                let ctrl = self.clone();
                Rc::new(move |preset_idx| ctrl.apply_steward_preset(preset_idx))
            },
            on_cycle_steward_rule: {
                let ctrl = self.clone();
                Rc::new(move |rule_idx| ctrl.cycle_steward_rule(rule_idx))
            },
            on_accept_steward_offer: {
                let ctrl = self.clone();
                Rc::new(move |bot_id, offer_id| ctrl.accept_steward_offer(bot_id, offer_id))
            },
        }
    }
}

fn build_pr_detail_view(
    detail: &ChangeRequestDetail,
    files: &[ForgeDiffFile],
) -> ForgePrDetailView {
    let is_open = detail.summary.state == ChangeRequestState::Open;
    let is_draft = detail.summary.state == ChangeRequestState::Draft;
    let mut sorted_checks: Vec<_> = detail.checks.iter().collect();
    sorted_checks.sort_by_key(|c| match c.status {
        CheckRollupState::Failing => 0_u8,
        CheckRollupState::Pending => 1_u8,
        CheckRollupState::Passing => 2_u8,
        _ => 3_u8,
    });
    ForgePrDetailView {
        number: detail.summary.number,
        title: detail.summary.title.clone(),
        author: detail.summary.author_login.clone(),
        body: detail.body.clone(),
        state_label: pr_state_label(detail.summary.state).to_string(),
        state_tone: pr_state_tone(detail.summary.state),
        head_branch: detail.summary.head_ref.clone(),
        base_branch: detail.summary.base_ref.clone(),
        head_sha: detail.summary.head_sha.clone(),
        is_draft,
        is_failing_ci: detail.summary.check_rollup == CheckRollupState::Failing,
        can_merge: is_open && !is_draft,
        can_approve: is_open,
        checks: sorted_checks
            .into_iter()
            .map(|c| ForgeCheckRowView {
                name: c.name.clone(),
                status_label: check_state_label(c.status).to_string(),
                tone: check_state_tone(c.status),
                run_id: c.run_id,
            })
            .collect(),
        comments: detail
            .timeline_comments
            .iter()
            .map(|c| ForgeCommentRowView {
                id: c.id.clone(),
                author: c.author_login.clone(),
                body: c.body.clone(),
                created_at: format_timestamp_ms(c.created_at_ms),
            })
            .collect(),
        review_threads: detail
            .review_threads
            .iter()
            .map(|t| ForgeReviewThreadView {
                id: t.id.clone(),
                path: t.path.clone(),
                line: t.line,
                is_resolved: t.is_resolved,
                comments: t
                    .comments
                    .iter()
                    .map(|c| ForgeCommentRowView {
                        id: c.id.clone(),
                        author: c.author_login.clone(),
                        body: c.body.clone(),
                        created_at: format_timestamp_ms(c.created_at_ms),
                    })
                    .collect(),
            })
            .collect(),
        files: files
            .iter()
            .map(|f| ForgeDiffFileRowView {
                path: f.path.clone(),
                status: f.status.clone(),
                additions: f.additions,
                deletions: f.deletions,
                viewed: f.viewed,
                patch_preview: f
                    .patch
                    .as_deref()
                    .map(|p| p.lines().take(40).collect::<Vec<_>>().join("\n")),
            })
            .collect(),
        linked_session_ids: detail.summary.linked_session_ids.clone(),
    }
}

fn format_timestamp_ms(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| {
            dt.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn map_visible_tabs(caps: &ForgeCapabilities) -> Vec<ForgeTabView> {
    visible_repo_hub_tabs(caps)
        .into_iter()
        .filter_map(|d| match d.tab {
            RepoHubTab::ChangeRequests => Some(ForgeTabView::PullRequests),
            RepoHubTab::Issues => Some(ForgeTabView::Issues),
            RepoHubTab::CiRuns => Some(ForgeTabView::CiRuns),
            RepoHubTab::Releases => Some(ForgeTabView::Releases),
            RepoHubTab::Automation => Some(ForgeTabView::Automation),
            RepoHubTab::Projects => None,
        })
        .collect()
}

fn map_tone(tone: ForgeStatusTone) -> ForgeTone {
    match tone {
        ForgeStatusTone::Neutral => ForgeTone::Neutral,
        ForgeStatusTone::Info | ForgeStatusTone::Merged => ForgeTone::Accent,
        ForgeStatusTone::Success => ForgeTone::Success,
        ForgeStatusTone::Warning => ForgeTone::Warning,
        ForgeStatusTone::Danger => ForgeTone::Danger,
    }
}

fn pr_state_label(state: ChangeRequestState) -> &'static str {
    match state {
        ChangeRequestState::Open => copy::text("Open", "开放", "開放"),
        ChangeRequestState::Draft => copy::text("Draft", "草稿", "草稿"),
        ChangeRequestState::Merged => copy::text("Merged", "已合并", "已合併"),
        ChangeRequestState::Closed => copy::text("Closed", "已关闭", "已關閉"),
    }
}

fn pr_state_tone(state: ChangeRequestState) -> ForgeTone {
    match state {
        ChangeRequestState::Open => ForgeTone::Success,
        ChangeRequestState::Draft => ForgeTone::Neutral,
        ChangeRequestState::Merged => ForgeTone::Accent,
        ChangeRequestState::Closed => ForgeTone::Danger,
    }
}

fn check_state_label(state: CheckRollupState) -> &'static str {
    match state {
        CheckRollupState::Passing => copy::text("Passing", "通过", "通過"),
        CheckRollupState::Failing => copy::text("Failing", "失败", "失敗"),
        CheckRollupState::Pending => copy::text("Pending", "运行中", "執行中"),
        _ => copy::text("None", "无检查", "無檢查"),
    }
}

fn check_state_tone(state: CheckRollupState) -> ForgeTone {
    match state {
        CheckRollupState::Passing => ForgeTone::Success,
        CheckRollupState::Failing => ForgeTone::Danger,
        CheckRollupState::Pending => ForgeTone::Warning,
        _ => ForgeTone::Neutral,
    }
}
