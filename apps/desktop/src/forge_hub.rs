//! Desktop Repo Hub (`仓库中心`) Master–Detail surface and shared compact
//! 5-state Branch PR/CI card renderer for `RightRailMode::Git`.
//!
//! Follows GPUI Kit Design & Coding Guides: semantic `cx.theme()` tokens only,
//! domain-derived `ElementId`s, concise action verbs with no trailing ellipses,
//! and shared `vibex_ui::forge` view-model projections.

use std::sync::Arc;

use gpui::{
    AnyElement, Context, ElementId, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyDownEvent, Render, SharedString, Styled as _, Task, Window, div, prelude::*,
    px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _,
    StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use vibex_backend::{BackendFacade, DisconnectedBackend};
use vibex_core::{
    BranchForgeStatus, ChangeRequestDetail, ChangeRequestListQuery, ChangeRequestState,
    ChangeRequestSummary, CheckRollupState, CiRunListQuery, CreateChangeRequestInput,
    CreateIssueInput, DispatchIssueToBotInput, ForgeCapabilities, ForgeDiffFile, ForgeEntityKind,
    ForgeIssueDetail, ForgeIssueSummary, ForgeProjectBoard, ForgeReadiness, ForgeReleaseSummary,
    ForgeRepoConventions, ForgeRepoRef, ForgeReviewDraft, ForgeWorkflowRun, IssueListQuery,
    MergeChangeRequestInput, MergeMethod, PostCommentInput, PreviewPrInput, PreviewPrOutcome,
    RedactedLogTail, RerunCiInput, ReviewEvent, SubmitReviewInput, TeardownPrPreviewInput,
    WorkspaceId, unix_timestamp_ms,
};
use vibex_ui::{
    BranchForgeCardAction, BranchForgeCardModel, ForgeStatusTone, RepoHubTab, build_fix_ci_prompt,
    build_quote_diff_snippet, build_work_on_issue_prompt, change_request_tone, compute_pr_stacks,
    format_usage_attribution, project_branch_forge_card, repo_hub_title, visible_repo_hub_tabs,
};

use crate::locale;

/// Events emitted by [`ForgeHubView`] back to `AppView` for cross-surface orchestration.
#[derive(Debug, Clone)]
pub(crate) enum ForgeHubEvent {
    StartSessionWithPrompt {
        workspace_id: WorkspaceId,
        prompt: String,
    },
    InsertComposerSnippet {
        text: String,
    },
    OpenExternalUrl {
        url: String,
    },
    StatusToast {
        message: String,
        is_error: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrSubTab {
    Overview,
    Checks,
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CreateComposerMode {
    None,
    CreatePr,
    CreateIssue,
}

#[derive(Debug, Clone)]
struct PendingMergeConfirmation {
    pr_number: u64,
    head_sha: String,
    title: String,
    method: MergeMethod,
    delete_branch: bool,
}

#[derive(Debug, Clone)]
struct PendingForkPreviewConfirmation {
    pr_number: u64,
    head_ref: String,
    author_login: String,
}

pub(crate) struct ForgeHubView {
    focus_handle: FocusHandle,
    backend: Arc<BackendFacade>,
    workspace_id: Option<WorkspaceId>,
    all_projects_scope: bool,
    readiness: Option<ForgeReadiness>,
    capabilities: ForgeCapabilities,
    repo: Option<ForgeRepoRef>,
    conventions: ForgeRepoConventions,

    active_tab: RepoHubTab,
    state_filter: String,
    loading: bool,
    busy_action: bool,
    error_message: Option<String>,
    notice_message: Option<String>,

    prs: Vec<ChangeRequestSummary>,
    selected_pr_number: Option<u64>,
    selected_pr_detail: Option<ChangeRequestDetail>,
    selected_pr_diff: Vec<ForgeDiffFile>,
    selected_pr_drafts: Vec<ForgeReviewDraft>,
    pr_sub_tab: PrSubTab,
    active_preview: Option<PreviewPrOutcome>,

    issues: Vec<ForgeIssueSummary>,
    selected_issue_number: Option<u64>,
    selected_issue_detail: Option<ForgeIssueDetail>,

    ci_runs: Vec<ForgeWorkflowRun>,
    selected_log_tail: Option<RedactedLogTail>,

    releases: Vec<ForgeReleaseSummary>,

    project_boards: Vec<ForgeProjectBoard>,
    selected_board_id: Option<String>,

    create_mode: CreateComposerMode,
    pending_merge: Option<PendingMergeConfirmation>,
    pending_fork_preview: Option<PendingForkPreviewConfirmation>,

    title_input: Entity<InputState>,
    body_input: Entity<InputState>,
    comment_input: Entity<InputState>,
    draft_comment_input: Entity<InputState>,
    draft_target_file: Option<String>,
    draft_target_line: Option<u32>,
    draft_target_side: Option<String>,

    _load_task: Option<Task<()>>,
    _detail_task: Option<Task<()>>,
    _action_task: Option<Task<()>>,
}

impl gpui::EventEmitter<ForgeHubEvent> for ForgeHubView {}

impl Focusable for ForgeHubView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ForgeHubView {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text("Title", "标题", "標題"))
        });
        let body_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Description (Markdown supported)",
                "详细描述（支持 Markdown）",
                "詳細描述（支援 Markdown）",
            ))
        });
        let comment_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Write a comment or review summary",
                "输入评论或评审总结",
                "輸入評論或評審總結",
            ))
        });
        let draft_comment_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Add a local review note for this file",
                "为此文件添加本地评审草稿",
                "為此檔案新增本地評審草稿",
            ))
        });

        Self {
            focus_handle,
            backend: Arc::new(DisconnectedBackend::facade()),
            workspace_id: None,
            all_projects_scope: false,
            readiness: None,
            capabilities: ForgeCapabilities::github(),
            repo: None,
            conventions: ForgeRepoConventions::default(),
            active_tab: RepoHubTab::ChangeRequests,
            state_filter: "open".to_string(),
            loading: false,
            busy_action: false,
            error_message: None,
            notice_message: None,
            prs: Vec::new(),
            selected_pr_number: None,
            selected_pr_detail: None,
            selected_pr_diff: Vec::new(),
            selected_pr_drafts: Vec::new(),
            pr_sub_tab: PrSubTab::Overview,
            active_preview: None,
            issues: Vec::new(),
            selected_issue_number: None,
            selected_issue_detail: None,
            ci_runs: Vec::new(),
            selected_log_tail: None,
            releases: Vec::new(),
            project_boards: Vec::new(),
            selected_board_id: None,
            create_mode: CreateComposerMode::None,
            pending_merge: None,
            pending_fork_preview: None,
            title_input,
            body_input,
            comment_input,
            draft_comment_input,
            draft_target_file: None,
            draft_target_line: None,
            draft_target_side: None,
            _load_task: None,
            _detail_task: None,
            _action_task: None,
        }
    }

    pub(crate) fn set_backend(&mut self, backend: Arc<BackendFacade>, cx: &mut Context<Self>) {
        self.backend = backend;
        if let Some(ws) = self.workspace_id.clone() {
            self.activate(Some(ws), None, false, cx);
        }
    }

    pub(crate) fn clear_backend(&mut self, cx: &mut Context<Self>) {
        self.backend = Arc::new(DisconnectedBackend::facade());
        self.readiness = None;
        self.repo = None;
        self.prs.clear();
        self.issues.clear();
        self.ci_runs.clear();
        self.releases.clear();
        self.project_boards.clear();
        self.selected_board_id = None;
        self.active_preview = None;
        self.selected_pr_detail = None;
        self.selected_pr_diff.clear();
        self.selected_pr_drafts.clear();
        self.selected_issue_detail = None;
        self.selected_log_tail = None;
        self.loading = false;
        self.busy_action = false;
        self.error_message = None;
        self.notice_message = None;
        self._load_task = None;
        self._detail_task = None;
        self._action_task = None;
        cx.notify();
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.loading
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        let focus_pr = self.selected_pr_number;
        self.refresh_all(focus_pr, cx);
    }

    /// Activates Repo Hub for a workspace, optionally jumping straight to a PR
    /// or opening the Create PR panel.
    pub(crate) fn activate(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        focus_pr_number: Option<u64>,
        open_create_pr: bool,
        cx: &mut Context<Self>,
    ) {
        let workspace_changed = self.workspace_id != workspace_id;
        self.workspace_id = workspace_id.clone();
        self.error_message = None;
        self.notice_message = None;
        self.pending_merge = None;
        self.pending_fork_preview = None;
        if open_create_pr {
            self.create_mode = CreateComposerMode::CreatePr;
            self.active_tab = RepoHubTab::ChangeRequests;
        } else if focus_pr_number.is_some() {
            self.create_mode = CreateComposerMode::None;
            self.active_tab = RepoHubTab::ChangeRequests;
            self.selected_pr_number = focus_pr_number;
        } else if workspace_changed {
            self.selected_pr_number = None;
            self.selected_pr_detail = None;
            self.selected_pr_diff.clear();
            self.selected_issue_number = None;
            self.selected_issue_detail = None;
            self.selected_log_tail = None;
        }
        self.refresh_all(focus_pr_number, cx);
    }

    pub(crate) fn cached_prs(&self) -> &[ChangeRequestSummary] {
        &self.prs
    }

    pub(crate) fn cached_issues(&self) -> &[ForgeIssueSummary] {
        &self.issues
    }

    pub(crate) fn cached_ci_runs(&self) -> &[ForgeWorkflowRun] {
        &self.ci_runs
    }

    pub(crate) fn activate_issue(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        issue_number: u64,
        cx: &mut Context<Self>,
    ) {
        self.workspace_id = workspace_id;
        self.error_message = None;
        self.notice_message = None;
        self.create_mode = CreateComposerMode::None;
        self.active_tab = RepoHubTab::Issues;
        self.selected_issue_number = Some(issue_number);
        self.refresh_all(None, cx);
        self.select_issue(issue_number, cx);
    }

    pub(crate) fn activate_ci_run(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        run_id: u64,
        cx: &mut Context<Self>,
    ) {
        self.workspace_id = workspace_id;
        self.error_message = None;
        self.notice_message = None;
        self.create_mode = CreateComposerMode::None;
        self.active_tab = RepoHubTab::CiRuns;
        self.refresh_all(None, cx);
        self.load_failed_ci_log(run_id, false, cx);
    }

    pub(crate) fn refresh_all(&mut self, focus_pr_number: Option<u64>, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            self.loading = false;
            cx.notify();
            return;
        };
        self.loading = true;
        self.error_message = None;
        cx.notify();

        let backend = self.backend.clone();
        let active_tab = self.active_tab;
        let state_filter = self.state_filter.clone();
        let all_projects_scope = self.all_projects_scope;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let probe = backend.forge().probe_readiness(ws_id.clone()).await;
            let conventions = backend
                .forge()
                .discover_conventions(ws_id.clone(), Vec::new())
                .await
                .unwrap_or_default();

            let (readiness, capabilities, repo) = match probe {
                Ok((r, c, repo)) => (Some(r), c, repo),
                Err(err) => return Err(err.message),
            };

            let is_ready = readiness.as_ref().is_some_and(ForgeReadiness::is_ready);
            let mut prs = Vec::new();
            let mut issues = Vec::new();
            let mut ci_runs = Vec::new();
            let mut releases = Vec::new();
            let mut project_boards = Vec::new();
            let mut fetch_error: Option<String> = None;

            if is_ready && (repo.is_some() || all_projects_scope) {
                match active_tab {
                    RepoHubTab::ChangeRequests => {
                        if all_projects_scope {
                            let workspaces = backend
                                .workspace()
                                .list_workspaces()
                                .await
                                .unwrap_or_default();
                            let mut seen_repos = std::collections::HashSet::new();
                            for ws in workspaces {
                                if let Ok((r, _, Some(ws_repo))) = backend
                                    .forge()
                                    .probe_readiness(ws.workspace.id.clone())
                                    .await
                                    && r.is_ready()
                                    && seen_repos.insert(ws_repo.repo_key())
                                    && let Ok(page) = backend
                                        .forge()
                                        .list_change_requests(ChangeRequestListQuery {
                                            workspace_id: Some(ws.workspace.id.clone()),
                                            repo: Some(ws_repo),
                                            state: Some(state_filter.clone()),
                                            author: None,
                                            review_requested: false,
                                            search: None,
                                            limit: 20,
                                            cursor: None,
                                        })
                                        .await
                                {
                                    prs.extend(page.items);
                                }
                            }
                            prs.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
                        } else if repo.is_some() {
                            match backend
                                .forge()
                                .list_change_requests(ChangeRequestListQuery {
                                    workspace_id: Some(ws_id.clone()),
                                    repo: repo.clone(),
                                    state: Some(state_filter),
                                    author: None,
                                    review_requested: false,
                                    search: None,
                                    limit: 30,
                                    cursor: None,
                                })
                                .await
                            {
                                Ok(page) => prs = page.items,
                                Err(err) => fetch_error = Some(err.message),
                            }
                        }
                    }
                    RepoHubTab::Issues => {
                        if all_projects_scope {
                            let workspaces = backend
                                .workspace()
                                .list_workspaces()
                                .await
                                .unwrap_or_default();
                            let mut seen_repos = std::collections::HashSet::new();
                            for ws in workspaces {
                                if let Ok((r, _, Some(ws_repo))) = backend
                                    .forge()
                                    .probe_readiness(ws.workspace.id.clone())
                                    .await
                                    && r.is_ready()
                                    && seen_repos.insert(ws_repo.repo_key())
                                    && let Ok(page) = backend
                                        .forge()
                                        .list_issues(IssueListQuery {
                                            workspace_id: Some(ws.workspace.id.clone()),
                                            repo: Some(ws_repo),
                                            state: Some(state_filter.clone()),
                                            assignee: None,
                                            label: None,
                                            search: None,
                                            limit: 20,
                                            cursor: None,
                                        })
                                        .await
                                {
                                    issues.extend(page.items);
                                }
                            }
                            issues.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
                        } else if repo.is_some() {
                            match backend
                                .forge()
                                .list_issues(IssueListQuery {
                                    workspace_id: Some(ws_id.clone()),
                                    repo: repo.clone(),
                                    state: Some(state_filter),
                                    assignee: None,
                                    label: None,
                                    search: None,
                                    limit: 30,
                                    cursor: None,
                                })
                                .await
                            {
                                Ok(page) => issues = page.items,
                                Err(err) => fetch_error = Some(err.message),
                            }
                        }
                    }
                    RepoHubTab::CiRuns => {
                        match backend
                            .forge()
                            .list_ci_runs(CiRunListQuery {
                                workspace_id: Some(ws_id.clone()),
                                repo: repo.clone(),
                                branch: None,
                                limit: 25,
                                cursor: None,
                            })
                            .await
                        {
                            Ok(page) => ci_runs = page.items,
                            Err(err) => fetch_error = Some(err.message),
                        }
                    }
                    RepoHubTab::Releases => {
                        match backend
                            .forge()
                            .list_releases(Some(ws_id.clone()), repo.clone(), 20)
                            .await
                        {
                            Ok(list) => releases = list,
                            Err(err) => fetch_error = Some(err.message),
                        }
                    }
                    RepoHubTab::Projects => {
                        match backend
                            .forge()
                            .list_project_boards(Some(ws_id.clone()), repo.clone(), 20)
                            .await
                        {
                            Ok(boards) => project_boards = boards,
                            Err(err) => fetch_error = Some(err.message),
                        }
                    }
                }
            }

            Ok((
                readiness,
                capabilities,
                repo,
                conventions,
                fetch_error,
                prs,
                issues,
                ci_runs,
                releases,
                project_boards,
            ))
        });

        self._load_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.loading = false;
                let (
                    readiness,
                    capabilities,
                    repo,
                    conventions,
                    fetch_error,
                    prs,
                    issues,
                    ci_runs,
                    releases,
                    project_boards,
                ) = match outcome {
                    Ok(Ok(payload)) => payload,
                    Ok(Err(message)) => {
                        view.error_message = Some(message);
                        cx.notify();
                        return;
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                        cx.notify();
                        return;
                    }
                };

                view.readiness = readiness;
                view.capabilities = capabilities;
                view.repo = repo;
                view.conventions = conventions;
                view.error_message = fetch_error;

                match active_tab {
                    RepoHubTab::ChangeRequests => {
                        view.prs = prs;
                        let target_num = focus_pr_number
                            .or(view.selected_pr_number)
                            .filter(|n| view.prs.iter().any(|p| p.number == *n))
                            .or_else(|| view.prs.first().map(|p| p.number));
                        if let Some(num) = target_num {
                            view.select_pr(num, cx);
                        }
                    }
                    RepoHubTab::Issues => {
                        view.issues = issues;
                        let target_num = view
                            .selected_issue_number
                            .filter(|n| view.issues.iter().any(|i| i.number == *n))
                            .or_else(|| view.issues.first().map(|i| i.number));
                        if let Some(num) = target_num {
                            view.select_issue(num, cx);
                        }
                    }
                    RepoHubTab::CiRuns => {
                        view.ci_runs = ci_runs;
                    }
                    RepoHubTab::Releases => {
                        view.releases = releases;
                    }
                    RepoHubTab::Projects => {
                        view.project_boards = project_boards;
                        if view
                            .selected_board_id
                            .as_ref()
                            .is_none_or(|id| !view.project_boards.iter().any(|b| &b.id == id))
                        {
                            view.selected_board_id =
                                view.project_boards.first().map(|b| b.id.clone());
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    fn toggle_all_projects_scope(&mut self, all_projects: bool, cx: &mut Context<Self>) {
        if self.all_projects_scope == all_projects {
            return;
        }
        self.all_projects_scope = all_projects;
        self.selected_pr_number = None;
        self.selected_issue_number = None;
        self.refresh_all(None, cx);
    }

    fn select_tab(&mut self, tab: RepoHubTab, cx: &mut Context<Self>) {
        if self.active_tab == tab {
            return;
        }
        self.active_tab = tab;
        self.create_mode = CreateComposerMode::None;
        self.pending_merge = None;
        self.pending_fork_preview = None;
        self.refresh_all(None, cx);
    }

    fn select_filter(&mut self, state: &str, cx: &mut Context<Self>) {
        if self.state_filter == state {
            return;
        }
        self.state_filter = state.to_string();
        self.refresh_all(None, cx);
    }

    fn select_pr(&mut self, pr_number: u64, cx: &mut Context<Self>) {
        self.selected_pr_number = Some(pr_number);
        self.pending_merge = None;
        self.pending_fork_preview = None;
        self.selected_log_tail = None;
        let ws_id = self.workspace_id.clone();
        let repo = self
            .prs
            .iter()
            .find(|p| p.number == pr_number)
            .map(|p| p.repo.clone())
            .or_else(|| self.repo.clone());
        let backend = self.backend.clone();
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let detail = backend
                .forge()
                .get_change_request_detail(ws_id.clone(), repo.clone(), pr_number)
                .await
                .map_err(|err| err.message)?;
            let head_sha = Some(detail.summary.head_sha.clone());
            let repo_key = detail.summary.repo.repo_key();
            let diff = backend
                .forge()
                .get_change_request_diff(ws_id, repo, pr_number, head_sha)
                .await
                .unwrap_or_default();
            let drafts = backend
                .forge()
                .list_review_drafts(repo_key, pr_number)
                .await
                .unwrap_or_default();
            Ok::<_, String>((detail, diff, drafts))
        });

        self._detail_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                match outcome {
                    Ok(Ok((detail, diff, drafts))) => {
                        if view.selected_pr_number == Some(pr_number) {
                            view.selected_pr_detail = Some(detail);
                            view.selected_pr_diff = diff;
                            view.selected_pr_drafts = drafts;
                        }
                    }
                    Ok(Err(message)) => {
                        view.error_message = Some(message);
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn select_issue(&mut self, issue_number: u64, cx: &mut Context<Self>) {
        self.selected_issue_number = Some(issue_number);
        let ws_id = self.workspace_id.clone();
        let repo = self
            .issues
            .iter()
            .find(|i| i.number == issue_number)
            .map(|i| i.repo.clone())
            .or_else(|| self.repo.clone());
        let backend = self.backend.clone();
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .forge()
                .get_issue_detail(ws_id, repo, issue_number)
                .await
        });

        self._detail_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                match outcome {
                    Ok(Ok(detail)) => {
                        if view.selected_issue_number == Some(issue_number) {
                            view.selected_issue_detail = Some(detail);
                        }
                    }
                    Ok(Err(err)) => {
                        view.error_message = Some(err.message);
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn toggle_file_viewed(
        &mut self,
        file_path: String,
        currently_viewed: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = self.selected_pr_detail.as_ref() else {
            return;
        };
        let repo_key = detail.summary.repo.repo_key();
        let pr_number = detail.summary.number;
        let head_sha = detail.summary.head_sha.clone();
        let next_viewed = !currently_viewed;
        for f in &mut self.selected_pr_diff {
            if f.path == file_path {
                f.viewed = next_viewed;
            }
        }
        cx.notify();

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let _ = backend
                .forge()
                .set_file_viewed(repo_key, pr_number, head_sha, file_path, next_viewed)
                .await;
        });
        self._action_task = Some(cx.spawn(async move |_, _| {
            let _ = runner.await;
        }));
    }

    fn add_local_review_draft(
        &mut self,
        file_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let body = self.draft_comment_input.read(cx).value().to_string();
        if body.trim().is_empty() {
            return;
        }
        let Some(detail) = self.selected_pr_detail.as_ref() else {
            return;
        };
        let repo_key = detail.summary.repo.repo_key();
        let pr_number = detail.summary.number;
        let head_sha = detail.summary.head_sha.clone();
        let line_number = self.draft_target_line.take();
        let side = self.draft_target_side.take();
        self.draft_comment_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.draft_target_file = None;

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .forge()
                .add_review_draft(
                    repo_key,
                    pr_number,
                    head_sha,
                    file_path,
                    line_number,
                    side,
                    body,
                )
                .await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(draft)) = runner.await {
                let _ = this.update(cx, |view, cx| {
                    view.selected_pr_drafts.push(draft);
                    cx.notify();
                });
            }
        }));
    }

    fn start_pr_preview(&mut self, confirmed_external_fork: bool, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        let Some(detail) = self.selected_pr_detail.as_ref() else {
            return;
        };
        let pr = &detail.summary;
        if pr.is_cross_repository && !confirmed_external_fork {
            self.pending_fork_preview = Some(PendingForkPreviewConfirmation {
                pr_number: pr.number,
                head_ref: pr.head_ref.clone(),
                author_login: pr.author_login.clone(),
            });
            cx.notify();
            return;
        }
        let input = PreviewPrInput {
            workspace_id: ws_id,
            repo: pr.repo.clone(),
            pr_number: pr.number,
            head_ref: pr.head_ref.clone(),
            is_cross_repository: pr.is_cross_repository,
            confirmed_external_fork,
            preview_url: None,
        };
        self.pending_fork_preview = None;
        self.busy_action = true;
        self.error_message = None;
        cx.notify();
        let backend = self.backend.clone();
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { backend.forge().preview_pr(input).await });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(outcome)) => {
                        let msg = format!(
                            "Preview worktree ready for PR #{} at {}",
                            outcome.pr_number, outcome.worktree_path
                        );
                        view.active_preview = Some(outcome);
                        view.notice_message = Some(msg.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: msg,
                            is_error: false,
                        });
                    }
                    Ok(Err(err)) => {
                        view.error_message = Some(err.message);
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn teardown_pr_preview(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.active_preview.clone() else {
            return;
        };
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        let input = TeardownPrPreviewInput {
            workspace_id: ws_id,
            worktree_path: preview.worktree_path.clone(),
            force: true,
        };
        self.busy_action = true;
        cx.notify();
        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().teardown_pr_preview(input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(())) => {
                        view.active_preview = None;
                        view.notice_message = Some(
                            locale::text(
                                "PR preview worktree removed",
                                "PR 预览工作树已清理",
                                "PR 預覽工作樹已清理",
                            )
                            .to_string(),
                        );
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;

        if key == "escape" {
            if self.pending_merge.is_some()
                || self.pending_fork_preview.is_some()
                || self.draft_target_file.is_some()
                || self.create_mode != CreateComposerMode::None
            {
                self.pending_merge = None;
                self.pending_fork_preview = None;
                self.draft_target_file = None;
                self.draft_target_line = None;
                self.draft_target_side = None;
                self.create_mode = CreateComposerMode::None;
                cx.notify();
            }
            return;
        }

        if key == "enter" && (mods.platform || mods.control) {
            if let Some(file) = self.draft_target_file.clone() {
                self.add_local_review_draft(file, window, cx);
            } else if self.active_tab == RepoHubTab::ChangeRequests {
                self.submit_pr_review(ReviewEvent::Comment, window, cx);
            } else if self.active_tab == RepoHubTab::Issues {
                self.submit_issue_comment(window, cx);
            }
            return;
        }

        if mods.platform || mods.control || mods.alt {
            return;
        }
        if self
            .title_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            || self.body_input.read(cx).focus_handle(cx).is_focused(window)
            || self
                .comment_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self
                .draft_comment_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            return;
        }

        match key {
            "j" | "down" => match self.active_tab {
                RepoHubTab::ChangeRequests if !self.prs.is_empty() => {
                    let next_idx = self
                        .selected_pr_number
                        .and_then(|n| self.prs.iter().position(|p| p.number == n))
                        .map(|i| (i + 1).min(self.prs.len() - 1))
                        .unwrap_or(0);
                    let num = self.prs[next_idx].number;
                    self.select_pr(num, cx);
                }
                RepoHubTab::Issues if !self.issues.is_empty() => {
                    let next_idx = self
                        .selected_issue_number
                        .and_then(|n| self.issues.iter().position(|i| i.number == n))
                        .map(|i| (i + 1).min(self.issues.len() - 1))
                        .unwrap_or(0);
                    let num = self.issues[next_idx].number;
                    self.select_issue(num, cx);
                }
                _ => {}
            },
            "k" | "up" => match self.active_tab {
                RepoHubTab::ChangeRequests if !self.prs.is_empty() => {
                    let prev_idx = self
                        .selected_pr_number
                        .and_then(|n| self.prs.iter().position(|p| p.number == n))
                        .map(|i| i.saturating_sub(1))
                        .unwrap_or(0);
                    let num = self.prs[prev_idx].number;
                    self.select_pr(num, cx);
                }
                RepoHubTab::Issues if !self.issues.is_empty() => {
                    let prev_idx = self
                        .selected_issue_number
                        .and_then(|n| self.issues.iter().position(|i| i.number == n))
                        .map(|i| i.saturating_sub(1))
                        .unwrap_or(0);
                    let num = self.issues[prev_idx].number;
                    self.select_issue(num, cx);
                }
                _ => {}
            },
            "r" => {
                self.refresh(cx);
            }
            "v" if self.active_tab == RepoHubTab::ChangeRequests
                && self.pr_sub_tab == PrSubTab::Files =>
            {
                if let Some(file) = self
                    .selected_pr_diff
                    .iter()
                    .find(|f| !f.viewed)
                    .or_else(|| self.selected_pr_diff.first())
                {
                    let path = file.path.clone();
                    let viewed = file.viewed;
                    self.toggle_file_viewed(path, viewed, cx);
                }
            }
            _ => {}
        }
    }

    fn delete_local_review_draft(&mut self, draft_id: String, cx: &mut Context<Self>) {
        self.selected_pr_drafts.retain(|d| d.id != draft_id);
        cx.notify();
        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let _ = backend.forge().delete_review_draft(draft_id).await;
        });
        self._action_task = Some(cx.spawn(async move |_, _| {
            let _ = runner.await;
        }));
    }

    fn submit_pr_review(
        &mut self,
        event: ReviewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = self.selected_pr_detail.as_ref() else {
            return;
        };
        let body = self.comment_input.read(cx).value().to_string();
        if body.trim().is_empty()
            && self.selected_pr_drafts.is_empty()
            && event != ReviewEvent::Approve
        {
            self.error_message = Some(
                locale::text(
                    "Enter a review comment before submitting",
                    "请先输入评审内容再提交",
                    "請先輸入評審內容再提交",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }

        let input = SubmitReviewInput {
            repo: detail.summary.repo.clone(),
            pr_number: detail.summary.number,
            event,
            body,
            human_confirmed: true,
            include_local_drafts: !self.selected_pr_drafts.is_empty(),
        };
        let key = format!(
            "review:{}:{}:{}",
            input.repo.repo_key(),
            input.pr_number,
            unix_timestamp_ms()
        );
        self.busy_action = true;
        self.comment_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();

        let pr_number = input.pr_number;
        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().submit_review(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.notice_message = Some(
                            locale::text("Review submitted", "评审已提交", "評審已提交")
                                .to_string(),
                        );
                        view.select_pr(pr_number, cx);
                    }
                    Ok(Err(err)) => {
                        view.error_message = Some(err.message);
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn confirm_merge_pr(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.pending_merge.clone() else {
            return;
        };
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let input = MergeChangeRequestInput {
            repo,
            pr_number: confirm.pr_number,
            method: confirm.method,
            expected_head_sha: confirm.head_sha,
            delete_branch: confirm.delete_branch,
            commit_title: None,
            commit_message: None,
        };
        let key = format!(
            "merge:{}:{}:{}",
            input.repo.repo_key(),
            input.pr_number,
            input.expected_head_sha
        );
        self.busy_action = true;
        self.pending_merge = None;
        cx.notify();

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().merge_change_request(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.notice_message = Some(
                            locale::text("Pull request merged", "PR 已合并", "PR 已合併")
                                .to_string(),
                        );
                        view.refresh_all(None, cx);
                    }
                    Ok(Err(err)) => {
                        view.error_message = Some(err.message);
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn submit_issue_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.selected_issue_detail.as_ref() else {
            return;
        };
        let body = self.comment_input.read(cx).value().to_string();
        if body.trim().is_empty() {
            return;
        }
        let issue_num = detail.summary.number;
        let input = PostCommentInput {
            repo: detail.summary.repo.clone(),
            entity_kind: ForgeEntityKind::Issue,
            entity_number: issue_num,
            body,
        };
        let key = format!(
            "comment:{}:{}:{}",
            input.repo.repo_key(),
            issue_num,
            unix_timestamp_ms()
        );
        self.busy_action = true;
        self.comment_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();

        let backend = self.backend.clone();
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.forge().post_comment(key, input).await },
            );
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.notice_message = Some(
                            locale::text("Comment posted", "评论已发布", "評論已發佈").to_string(),
                        );
                        view.select_issue(issue_num, cx);
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn work_on_selected_issue(&mut self, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        let Some(detail) = self.selected_issue_detail.as_ref() else {
            return;
        };
        let prompt = build_work_on_issue_prompt(&detail.summary, &detail.body);
        cx.emit(ForgeHubEvent::StartSessionWithPrompt {
            workspace_id: ws_id,
            prompt,
        });
    }

    fn dispatch_selected_issue_to_bot(&mut self, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        let Some(detail) = self.selected_issue_detail.as_ref() else {
            return;
        };
        let input = DispatchIssueToBotInput {
            workspace_id: ws_id,
            repo: detail.summary.repo.clone(),
            issue_number: detail.summary.number,
            bot_id: None,
            instruction: None,
        };
        self.busy_action = true;
        cx.notify();
        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().dispatch_issue_to_bot(input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(item)) => {
                        let msg = if item.reused_existing {
                            format!(
                                "Linked to existing Bot item #{}: {}",
                                item.number, item.title
                            )
                        } else {
                            format!("Handed off to Bot as item #{}: {}", item.number, item.title)
                        };
                        view.notice_message = Some(msg.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: msg,
                            is_error: false,
                        });
                    }
                    Ok(Err(err)) => {
                        view.error_message = Some(err.message.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: err.message,
                            is_error: true,
                        });
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        view.error_message = Some(msg.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: msg,
                            is_error: true,
                        });
                    }
                }
                cx.notify();
            });
        }));
    }

    fn load_failed_ci_log(&mut self, run_id: u64, send_to_agent: bool, cx: &mut Context<Self>) {
        let ws_id = self.workspace_id.clone();
        let ws_id_for_runner = ws_id.clone();
        let repo = self.repo.clone();
        let pr_summary = self.selected_pr_detail.as_ref().map(|d| d.summary.clone());
        let backend = self.backend.clone();
        self.busy_action = true;
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .forge()
                .get_failed_log_tail(ws_id_for_runner, repo, run_id, 8192)
                .await
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(tail)) => {
                        if send_to_agent && let (Some(ws), Some(pr)) = (ws_id, pr_summary) {
                            let prompt = build_fix_ci_prompt(&pr, &tail);
                            cx.emit(ForgeHubEvent::StartSessionWithPrompt {
                                workspace_id: ws,
                                prompt,
                            });
                        }
                        view.selected_log_tail = Some(tail);
                    }
                    Ok(Err(err)) => {
                        view.error_message = Some(err.message);
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn rerun_ci_run(&mut self, run_id: u64, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let input = RerunCiInput {
            repo,
            run_id,
            failed_only: true,
        };
        let key = format!("rerun:{run_id}:{}", unix_timestamp_ms());
        self.busy_action = true;
        cx.notify();
        let backend = self.backend.clone();
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.forge().rerun_ci(key, input).await },
            );
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.notice_message = Some(
                            locale::text(
                                "CI rerun requested",
                                "已触发失败任务重跑",
                                "已觸發失敗任務重跑",
                            )
                            .to_string(),
                        );
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn open_create_composer(
        &mut self,
        mode: CreateComposerMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create_mode = mode;
        self.title_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        let prefill = if mode == CreateComposerMode::CreatePr {
            self.conventions.pr_template.clone().unwrap_or_default()
        } else {
            String::new()
        };
        self.body_input
            .update(cx, |s, cx| s.set_value(prefill, window, cx));
        cx.notify();
    }

    fn submit_create_composer(&mut self, draft: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let title = self.title_input.read(cx).value().trim().to_string();
        let body = self.body_input.read(cx).value().to_string();
        if title.is_empty() {
            self.error_message =
                Some(locale::text("Title is required", "请输入标题", "請輸入標題").to_string());
            cx.notify();
            return;
        }
        let mode = self.create_mode;
        self.busy_action = true;
        cx.notify();
        let backend = self.backend.clone();

        match mode {
            CreateComposerMode::CreatePr => {
                let reviewers = self.conventions.suggested_reviewers.clone();
                let input = CreateChangeRequestInput {
                    workspace_id: ws_id,
                    repo: repo.clone(),
                    title,
                    body,
                    base_ref: String::new(),
                    head_ref: String::new(),
                    draft,
                    reviewers,
                    labels: Vec::new(),
                    linked_issue_number: None,
                    session_id: None,
                };
                let key = format!("create_pr:{}:{}", repo.repo_key(), unix_timestamp_ms());
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    backend.forge().create_change_request(key, input).await
                });
                self._action_task = Some(cx.spawn(async move |this, cx| {
                    let outcome = runner.await;
                    let _ = this.update(cx, |view, cx| {
                        view.busy_action = false;
                        match outcome {
                            Ok(Ok(receipt)) => {
                                view.create_mode = CreateComposerMode::None;
                                view.notice_message = Some(
                                    locale::text(
                                        "Pull request created",
                                        "PR 创建成功",
                                        "PR 建立成功",
                                    )
                                    .to_string(),
                                );
                                view.refresh_all(receipt.entity_number, cx);
                            }
                            Ok(Err(err)) => view.error_message = Some(err.message),
                            Err(err) => view.error_message = Some(err.to_string()),
                        }
                        cx.notify();
                    });
                }));
            }
            CreateComposerMode::CreateIssue => {
                let input = CreateIssueInput {
                    repo: repo.clone(),
                    title,
                    body,
                    labels: Vec::new(),
                    assignees: Vec::new(),
                    session_id: None,
                };
                let key = format!("create_issue:{}:{}", repo.repo_key(), unix_timestamp_ms());
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    backend.forge().create_issue(key, input).await
                });
                self._action_task = Some(cx.spawn(async move |this, cx| {
                    let outcome = runner.await;
                    let _ = this.update(cx, |view, cx| {
                        view.busy_action = false;
                        match outcome {
                            Ok(Ok(receipt)) => {
                                view.create_mode = CreateComposerMode::None;
                                view.notice_message = Some(
                                    locale::text(
                                        "Issue created",
                                        "Issue 创建成功",
                                        "Issue 建立成功",
                                    )
                                    .to_string(),
                                );
                                view.selected_issue_number = receipt.entity_number;
                                view.refresh_all(None, cx);
                            }
                            Ok(Err(err)) => view.error_message = Some(err.message),
                            Err(err) => view.error_message = Some(err.to_string()),
                        }
                        cx.notify();
                    });
                }));
            }
            CreateComposerMode::None => {}
        }
        let _ = window;
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let tabs = visible_repo_hub_tabs(&self.capabilities);
        let title = repo_hub_title(locale::shared_locale());
        let repo_label = self
            .repo
            .as_ref()
            .map(ForgeRepoRef::full_name)
            .unwrap_or_else(|| {
                locale::text("No remote bound", "未绑定远程仓库", "未綁定遠端倉庫").to_string()
            });
        let account_badge = self
            .readiness
            .as_ref()
            .and_then(|r| r.active_login.as_deref())
            .map(|login| format!("@{login}"));

        h_flex()
            .h(px(48.0))
            .flex_none()
            .px_4()
            .gap_3()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        Icon::default()
                            .path("icons/vibex/git-branch.svg")
                            .size(px(16.0))
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(title),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("forge-scope-this-repo")
                                    .xsmall()
                                    .ghost()
                                    .selected(!self.all_projects_scope)
                                    .label(repo_label)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_all_projects_scope(false, cx);
                                    })),
                            )
                            .child(
                                Button::new("forge-scope-all-projects")
                                    .xsmall()
                                    .ghost()
                                    .selected(self.all_projects_scope)
                                    .label(locale::text("All Projects", "全部项目", "全部專案"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_all_projects_scope(true, cx);
                                    })),
                            ),
                    )
                    .when_some(account_badge, |this, badge| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(badge),
                        )
                    }),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .children(tabs.into_iter().map(|desc| {
                        let tab = desc.tab;
                        let selected = self.active_tab == tab;
                        Button::new(ElementId::Name(format!("forge-tab-{tab:?}").into()))
                            .small()
                            .ghost()
                            .selected(selected)
                            .label(desc.label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_tab(tab, cx);
                            }))
                    })),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .when(self.capabilities.pull_requests, |this| {
                        let label = format!("New {}", self.capabilities.change_request_short);
                        this.child(
                            Button::new("forge-open-create-pr")
                                .small()
                                .primary()
                                .label(label)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_create_composer(
                                        CreateComposerMode::CreatePr,
                                        window,
                                        cx,
                                    );
                                })),
                        )
                    })
                    .when(self.capabilities.issues, |this| {
                        this.child(
                            Button::new("forge-open-create-issue")
                                .small()
                                .outline()
                                .label(locale::text("New Issue", "新建 Issue", "新建 Issue"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_create_composer(
                                        CreateComposerMode::CreateIssue,
                                        window,
                                        cx,
                                    );
                                })),
                        )
                    })
                    .child(
                        Button::new("forge-refresh")
                            .small()
                            .ghost()
                            .icon(IconName::Redo2)
                            .disabled(self.loading)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_all(None, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_readiness_setup(
        &self,
        readiness: &ForgeReadiness,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let diag = readiness.diagnostic.clone().unwrap_or_else(|| {
            locale::text(
                "Local Forge CLI is not ready for this repository",
                "本地 Forge CLI 尚未就绪",
                "本地 Forge CLI 尚未就緒",
            )
            .to_string()
        });
        let guide_cmd = if !readiness.binary_present {
            "brew install gh"
        } else if !readiness.authenticated {
            "gh auth login"
        } else {
            "gh auth refresh -s workflow"
        };

        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .w(px(460.0))
                    .p_5()
                    .gap_3()
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary.opacity(0.45))
                    .child(
                        div()
                            .text_base()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(locale::text(
                                "Connect Forge CLI",
                                "连接本地 Forge CLI",
                                "連接本地 Forge CLI",
                            )),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(diag),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(6.0))
                            .bg(cx.theme().background)
                            .border_1()
                            .border_color(cx.theme().border)
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(cx.theme().foreground)
                            .child(guide_cmd),
                    )
                    .child(
                        h_flex().gap_2().child(
                            Button::new("forge-retry-probe")
                                .small()
                                .primary()
                                .label(locale::text("Check Again", "重新检测", "重新檢測"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_all(None, cx);
                                })),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_create_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_pr = self.create_mode == CreateComposerMode::CreatePr;
        let heading = if is_pr {
            locale::text(
                "Create Pull Request",
                "创建 Pull Request",
                "建立 Pull Request",
            )
        } else {
            locale::text("Create Issue", "创建 Issue", "建立 Issue")
        };

        v_flex()
            .flex_1()
            .min_h_0()
            .p_5()
            .gap_3()
            .overflow_y_scrollbar()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_base()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(heading),
                    )
                    .child(
                        Button::new("forge-create-cancel")
                            .small()
                            .ghost()
                            .label(locale::text("Cancel", "取消", "取消"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.create_mode = CreateComposerMode::None;
                                cx.notify();
                            })),
                    ),
            )
            .when(
                is_pr && !self.conventions.suggested_reviewers.is_empty(),
                |this| {
                    let reviewers = self.conventions.suggested_reviewers.join(", ");
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("CODEOWNERS suggested reviewers: {reviewers}")),
                    )
                },
            )
            .child(Input::new(&self.title_input))
            .child(div().h(px(180.0)).child(Input::new(&self.body_input)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("forge-create-submit")
                            .small()
                            .primary()
                            .disabled(self.busy_action)
                            .label(if is_pr {
                                locale::text("Create PR", "创建 PR", "建立 PR")
                            } else {
                                locale::text("Create Issue", "创建 Issue", "建立 Issue")
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_create_composer(false, window, cx);
                            })),
                    )
                    .when(is_pr, |this| {
                        this.child(
                            Button::new("forge-create-draft")
                                .small()
                                .outline()
                                .disabled(self.busy_action)
                                .label(locale::text("Create Draft", "创建草稿", "建立草稿"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_create_composer(true, window, cx);
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_master_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let show_state_filter = matches!(
            self.active_tab,
            RepoHubTab::ChangeRequests | RepoHubTab::Issues
        );

        let mut list = v_flex()
            .flex_1()
            .min_h_0()
            .p_2()
            .gap_1()
            .overflow_y_scrollbar();

        match self.active_tab {
            RepoHubTab::ChangeRequests => {
                if self.prs.is_empty() && !self.loading {
                    list = list.child(
                        div()
                            .p_4()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text(
                                "No change requests found",
                                "暂无符合条件的 PR",
                                "暫無符合條件的 PR",
                            )),
                    );
                }
                let stacks = compute_pr_stacks(&self.prs);
                for (idx, pr) in self.prs.iter().enumerate() {
                    let num = pr.number;
                    let selected = self.selected_pr_number == Some(num);
                    let tone_color = tone_hsla(change_request_tone(pr), cx);
                    let stack_badge = stacks
                        .get(idx)
                        .filter(|s| s.is_stacked())
                        .map(|s| format!("Stack {}/{}", s.stack_position, s.stack_size));
                    let meta = if self.all_projects_scope {
                        format!(
                            "{} #{} · {} · +{} -{}",
                            pr.repo.full_name(),
                            pr.number,
                            pr.author_login,
                            pr.additions,
                            pr.deletions
                        )
                    } else {
                        format!(
                            "#{} · {} · +{} -{}",
                            pr.number, pr.author_login, pr.additions, pr.deletions
                        )
                    };
                    list = list.child(
                        div()
                            .id(ElementId::Name(
                                format!("forge-pr-row-{}-{num}", pr.repo.name).into(),
                            ))
                            .px_3()
                            .py_2()
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .bg(if selected {
                                cx.theme().secondary
                            } else {
                                cx.theme().transparent
                            })
                            .hover(|s| s.bg(cx.theme().secondary.opacity(0.65)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_pr(num, cx);
                            }))
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                div()
                                                    .size(px(8.0))
                                                    .rounded_full()
                                                    .flex_none()
                                                    .bg(tone_color),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_medium()
                                                    .truncate()
                                                    .text_color(cx.theme().foreground)
                                                    .child(pr.title.clone()),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(meta),
                                            )
                                            .when_some(stack_badge, |this, badge| {
                                                this.child(
                                                    div()
                                                        .px_1()
                                                        .py(px(1.0))
                                                        .rounded(px(4.0))
                                                        .bg(cx.theme().primary.opacity(0.15))
                                                        .text_xs()
                                                        .text_color(cx.theme().primary)
                                                        .child(badge),
                                                )
                                            }),
                                    ),
                            ),
                    );
                }
            }
            RepoHubTab::Issues => {
                if self.issues.is_empty() && !self.loading {
                    list = list.child(
                        div()
                            .p_4()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text("No issues found", "暂无 Issue", "暫無 Issue")),
                    );
                }
                for issue in &self.issues {
                    let num = issue.number;
                    let selected = self.selected_issue_number == Some(num);
                    let meta = if self.all_projects_scope {
                        format!(
                            "{} #{} · {} · {}",
                            issue.repo.full_name(),
                            issue.number,
                            issue.author_login,
                            issue.state
                        )
                    } else {
                        format!(
                            "#{} · {} · {}",
                            issue.number, issue.author_login, issue.state
                        )
                    };
                    list = list.child(
                        div()
                            .id(ElementId::Name(
                                format!("forge-issue-row-{}-{num}", issue.repo.name).into(),
                            ))
                            .px_3()
                            .py_2()
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .bg(if selected {
                                cx.theme().secondary
                            } else {
                                cx.theme().transparent
                            })
                            .hover(|s| s.bg(cx.theme().secondary.opacity(0.65)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_issue(num, cx);
                            }))
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_medium()
                                            .truncate()
                                            .text_color(cx.theme().foreground)
                                            .child(issue.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(meta),
                                    ),
                            ),
                    );
                }
            }
            RepoHubTab::CiRuns => {
                for run in &self.ci_runs {
                    let run_id = run.run_id;
                    let failed = run.status == CheckRollupState::Failing;
                    let tone = match run.status {
                        CheckRollupState::Passing => ForgeStatusTone::Success,
                        CheckRollupState::Failing => ForgeStatusTone::Danger,
                        CheckRollupState::Pending => ForgeStatusTone::Warning,
                        _ => ForgeStatusTone::Neutral,
                    };
                    list = list.child(
                        div()
                            .id(ElementId::Name(format!("forge-ci-row-{run_id}").into()))
                            .px_3()
                            .py_2()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(cx.theme().border.opacity(0.5))
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .items_center()
                                            .child(
                                                h_flex()
                                                    .gap_2()
                                                    .items_center()
                                                    .child(
                                                        div()
                                                            .size(px(8.0))
                                                            .rounded_full()
                                                            .bg(tone_hsla(tone, cx)),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_medium()
                                                            .child(run.workflow_name.clone()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(run.head_branch.clone()),
                                            ),
                                    )
                                    .child(h_flex().gap_2().when(failed, |this| {
                                        this.child(
                                            Button::new(ElementId::Name(
                                                format!("forge-ci-log-{run_id}").into(),
                                            ))
                                            .xsmall()
                                            .outline()
                                            .label(locale::text("View Log", "查看日志", "檢視日誌"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.load_failed_ci_log(run_id, false, cx);
                                            })),
                                        )
                                        .child(
                                            Button::new(ElementId::Name(
                                                format!("forge-ci-rerun-{run_id}").into(),
                                            ))
                                            .xsmall()
                                            .ghost()
                                            .label(locale::text(
                                                "Rerun Failed",
                                                "重跑失败任务",
                                                "重跑失敗任務",
                                            ))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.rerun_ci_run(run_id, cx);
                                            })),
                                        )
                                    })),
                            ),
                    );
                }
            }
            RepoHubTab::Releases => {
                for rel in &self.releases {
                    let tag = rel.tag_name.clone();
                    let url = rel.html_url.clone();
                    list =
                        list.child(
                            div()
                                .id(ElementId::Name(format!("forge-rel-{tag}").into()))
                                .px_3()
                                .py_2()
                                .rounded(px(8.0))
                                .border_1()
                                .border_color(cx.theme().border.opacity(0.5))
                                .child(
                                    h_flex()
                                        .justify_between()
                                        .items_center()
                                        .child(
                                            v_flex()
                                                .gap(px(2.0))
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_semibold()
                                                        .child(rel.tag_name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child(rel.name.clone()),
                                                ),
                                        )
                                        .child(
                                            Button::new(ElementId::Name(
                                                format!("forge-rel-open-{tag}").into(),
                                            ))
                                            .xsmall()
                                            .ghost()
                                            .label(locale::text("Open", "打开", "開啟"))
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(ForgeHubEvent::OpenExternalUrl {
                                                    url: url.clone(),
                                                });
                                            })),
                                        ),
                                ),
                        );
                }
            }
            RepoHubTab::Projects => {
                if self.project_boards.is_empty() && !self.loading {
                    list = list.child(
                        div()
                            .p_4()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text(
                                "No linked Projects V2 boards",
                                "暂无关联的 Projects V2 看板",
                                "暫無關聯的 Projects V2 看板",
                            )),
                    );
                }
                for board in &self.project_boards {
                    let board_id = board.id.clone();
                    let selected = self.selected_board_id.as_deref() == Some(board.id.as_str());
                    let item_count: usize = board.columns.iter().map(|c| c.items.len()).sum();
                    list = list.child(
                        div()
                            .id(ElementId::Name(format!("forge-board-{board_id}").into()))
                            .px_3()
                            .py_2()
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .bg(if selected {
                                cx.theme().secondary
                            } else {
                                cx.theme().transparent
                            })
                            .hover(|s| s.bg(cx.theme().secondary.opacity(0.65)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_board_id = Some(board_id.clone());
                                cx.notify();
                            }))
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_medium()
                                            .truncate()
                                            .child(board.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "#{} · {} columns · {} items",
                                                board.number,
                                                board.columns.len(),
                                                item_count
                                            )),
                                    ),
                            ),
                    );
                }
            }
        }

        v_flex()
            .w(px(320.0))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(cx.theme().border)
            .when(show_state_filter, |this| {
                let filters: &[(&str, &str)] = if self.active_tab == RepoHubTab::ChangeRequests {
                    &[
                        ("open", "Open"),
                        ("merged", "Merged"),
                        ("closed", "Closed"),
                        ("all", "All"),
                    ]
                } else {
                    &[("open", "Open"), ("closed", "Closed"), ("all", "All")]
                };
                this.child(
                    h_flex()
                        .flex_none()
                        .px_2()
                        .py_2()
                        .gap_1()
                        .border_b_1()
                        .border_color(cx.theme().border.opacity(0.6))
                        .children(filters.iter().map(|(key, label)| {
                            let k = (*key).to_string();
                            let selected = self.state_filter == *key;
                            Button::new(ElementId::Name(format!("forge-filter-{key}").into()))
                                .xsmall()
                                .ghost()
                                .selected(selected)
                                .label(*label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_filter(&k, cx);
                                }))
                        })),
                )
            })
            .child(list)
            .into_any_element()
    }

    fn render_pr_detail(&self, detail: &ChangeRequestDetail, cx: &mut Context<Self>) -> AnyElement {
        let pr = &detail.summary;
        let pr_num = pr.number;
        let head_sha = pr.head_sha.clone();
        let html_url = pr.html_url.clone();
        let is_open = matches!(
            pr.state,
            ChangeRequestState::Open | ChangeRequestState::Draft
        );
        let usage_badge = detail
            .usage_attribution
            .as_ref()
            .filter(|u| u.linked_session_count > 0)
            .map(format_usage_attribution);

        let mut content = v_flex()
            .flex_1()
            .min_h_0()
            .p_5()
            .gap_4()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_start()
                            .gap_3()
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(format!("#{} {}", pr.number, pr.title)),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .flex_none()
                                    .when(is_open, |this| {
                                        let sha = head_sha.clone();
                                        let title = pr.title.clone();
                                        this.child(
                                            Button::new("forge-pr-preview-trigger")
                                                .small()
                                                .outline()
                                                .disabled(self.busy_action)
                                                .label(locale::text(
                                                    "Preview PR",
                                                    "预览 PR",
                                                    "預覽 PR",
                                                ))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.start_pr_preview(false, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("forge-pr-merge-trigger")
                                                .small()
                                                .primary()
                                                .disabled(self.busy_action)
                                                .label(locale::text("Merge", "合并", "合併"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.pending_merge =
                                                        Some(PendingMergeConfirmation {
                                                            pr_number: pr_num,
                                                            head_sha: sha.clone(),
                                                            title: title.clone(),
                                                            method: MergeMethod::Squash,
                                                            delete_branch: true,
                                                        });
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("forge-pr-open-browser")
                                            .small()
                                            .ghost()
                                            .label(locale::text(
                                                "Open in Browser",
                                                "浏览器打开",
                                                "瀏覽器開啟",
                                            ))
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(ForgeHubEvent::OpenExternalUrl {
                                                    url: html_url.clone(),
                                                });
                                            })),
                                    ),
                            ),
                    )
                    .child({
                        let stack_info = compute_pr_stacks(&self.prs)
                            .into_iter()
                            .find(|s| s.pr_number == pr.number && s.is_stacked());
                        h_flex()
                            .gap_2()
                            .items_center()
                            .flex_wrap()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{} → {} · @{} · +{} -{} · {} files",
                                        pr.head_ref,
                                        pr.base_ref,
                                        pr.author_login,
                                        pr.additions,
                                        pr.deletions,
                                        pr.changed_files
                                    )),
                            )
                            .when_some(usage_badge, |this, badge| {
                                this.child(
                                    div()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(px(6.0))
                                        .bg(cx.theme().secondary)
                                        .text_xs()
                                        .text_color(cx.theme().foreground)
                                        .child(badge),
                                )
                            })
                            .when_some(stack_info, |this, stack| {
                                let mut row = this.child(
                                    div()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(px(6.0))
                                        .bg(cx.theme().primary.opacity(0.15))
                                        .text_xs()
                                        .text_color(cx.theme().primary)
                                        .child(format!(
                                            "Stack {}/{}",
                                            stack.stack_position, stack.stack_size
                                        )),
                                );
                                if let Some(parent) = stack.parent_pr {
                                    row =
                                        row.child(
                                            Button::new(ElementId::Name(
                                                format!("forge-stack-parent-{parent}").into(),
                                            ))
                                            .xsmall()
                                            .ghost()
                                            .label(format!("Base #{parent}"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.select_pr(parent, cx);
                                            })),
                                        );
                                }
                                for child in stack.child_prs {
                                    row =
                                        row.child(
                                            Button::new(ElementId::Name(
                                                format!("forge-stack-child-{child}").into(),
                                            ))
                                            .xsmall()
                                            .ghost()
                                            .label(format!("Child #{child}"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.select_pr(child, cx);
                                            })),
                                        );
                                }
                                row
                            })
                    }),
            );

        // Active ephemeral PR preview worktree banner
        if let Some(preview) = self
            .active_preview
            .as_ref()
            .filter(|p| p.pr_number == pr_num)
        {
            content = content.child(
                h_flex()
                    .p_3()
                    .gap_3()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(cx.theme().success.opacity(0.6))
                    .bg(cx.theme().success.opacity(0.08))
                    .justify_between()
                    .items_center()
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_xs().font_semibold().child(format!(
                                "Preview worktree active · {}",
                                preview.branch_name
                            )))
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_color(cx.theme().muted_foreground)
                                    .child(preview.worktree_path.clone()),
                            ),
                    )
                    .child(
                        Button::new("forge-pr-preview-teardown")
                            .xsmall()
                            .outline()
                            .disabled(self.busy_action)
                            .label(locale::text(
                                "Teardown Preview",
                                "清理预览工作树",
                                "清理預覽工作樹",
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.teardown_pr_preview(cx);
                            })),
                    ),
            );
        }

        // Pinned-SHA Merge Confirmation Card
        if let Some(confirm) = self.pending_merge.as_ref() {
            let short_sha: String = confirm.head_sha.chars().take(8).collect();
            content = content.child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(cx.theme().primary)
                    .bg(cx.theme().secondary.opacity(0.6))
                    .child(div().text_sm().font_semibold().child(format!(
                        "Confirm merge for PR #{}: {} (pinned SHA {})",
                        confirm.pr_number, confirm.title, short_sha
                    )))
                    .child(
                        h_flex().gap_2().children(
                            [
                                (MergeMethod::Squash, "Squash"),
                                (MergeMethod::Merge, "Merge Commit"),
                                (MergeMethod::Rebase, "Rebase"),
                            ]
                            .into_iter()
                            .map(|(m, label)| {
                                Button::new(ElementId::Name(format!("forge-merge-{m:?}").into()))
                                    .xsmall()
                                    .ghost()
                                    .selected(confirm.method == m)
                                    .label(label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(p) = this.pending_merge.as_mut() {
                                            p.method = m;
                                            cx.notify();
                                        }
                                    }))
                            }),
                        ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("forge-merge-confirm")
                                    .small()
                                    .primary()
                                    .label(locale::text("Confirm Merge", "确认合并", "確認合併"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_merge_pr(cx);
                                    })),
                            )
                            .child(
                                Button::new("forge-merge-cancel")
                                    .small()
                                    .ghost()
                                    .label(locale::text("Cancel", "取消", "取消"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pending_merge = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        // External fork preview confirmation guard
        if let Some(fork_guard) = self.pending_fork_preview.as_ref() {
            content = content.child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(cx.theme().warning)
                    .bg(cx.theme().secondary.opacity(0.5))
                    .child(div().text_sm().font_semibold().child(format!(
                        "External fork PR #{} ({}) by @{}",
                        fork_guard.pr_number, fork_guard.head_ref, fork_guard.author_login
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text(
                                "Running build or dev server commands on an external fork executes untrusted code. Inspect the diff before proceeding.",
                                "在外部 Fork 上运行预览会执行第三方提交的代码，请先审查 Diff 再继续。",
                                "在外部 Fork 上執行預覽會執行第三方提交的程式碼，請先審查 Diff 再繼續。",
                            )),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("forge-fork-confirm-preview")
                                    .xsmall()
                                    .primary()
                                    .disabled(self.busy_action)
                                    .label(locale::text(
                                        "Confirm Preview",
                                        "确认并创建预览",
                                        "確認並建立預覽",
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_pr_preview(true, cx);
                                    })),
                            )
                            .child(
                                Button::new("forge-fork-dismiss")
                                    .xsmall()
                                    .outline()
                                    .label(locale::text("Dismiss", "关闭", "關閉"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pending_fork_preview = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        // Sub-tabs: Overview | Checks | Files
        content = content.child(
            h_flex()
                .gap_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .pb_2()
                .child(
                    Button::new("forge-pr-sub-overview")
                        .small()
                        .ghost()
                        .selected(self.pr_sub_tab == PrSubTab::Overview)
                        .label(locale::text("Overview", "概览", "概覽"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pr_sub_tab = PrSubTab::Overview;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("forge-pr-sub-checks")
                        .small()
                        .ghost()
                        .selected(self.pr_sub_tab == PrSubTab::Checks)
                        .label(format!("Checks ({})", detail.checks.len()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pr_sub_tab = PrSubTab::Checks;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("forge-pr-sub-files")
                        .small()
                        .ghost()
                        .selected(self.pr_sub_tab == PrSubTab::Files)
                        .label(format!("Files ({})", self.selected_pr_diff.len()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pr_sub_tab = PrSubTab::Files;
                            cx.notify();
                        })),
                ),
        );

        match self.pr_sub_tab {
            PrSubTab::Overview => {
                content = content
                    .child(
                        div()
                            .p_3()
                            .rounded(px(8.0))
                            .bg(cx.theme().secondary.opacity(0.35))
                            .text_sm()
                            .text_color(cx.theme().foreground)
                            .child(if detail.body.trim().is_empty() {
                                locale::text("No description provided", "暂无描述", "暫無描述")
                                    .to_string()
                            } else {
                                detail.body.clone()
                            }),
                    )
                    .when(!detail.timeline_comments.is_empty(), |this| {
                        this.child(
                            v_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!(
                                            "Timeline ({})",
                                            detail.timeline_comments.len()
                                        )),
                                )
                                .children(detail.timeline_comments.iter().map(|c| {
                                    v_flex()
                                        .p_3()
                                        .gap_1()
                                        .rounded(px(8.0))
                                        .border_1()
                                        .border_color(cx.theme().border.opacity(0.6))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(format!("@{}", c.author_login)),
                                        )
                                        .child(div().text_sm().child(c.body.clone()))
                                })),
                        )
                    })
                    .when(!self.selected_pr_drafts.is_empty(), |this| {
                        this.child(
                            v_flex()
                                .p_3()
                                .gap_2()
                                .rounded(px(8.0))
                                .border_1()
                                .border_color(cx.theme().primary.opacity(0.5))
                                .child(div().text_xs().font_semibold().child(format!(
                                    "Queued Local Review Drafts ({})",
                                    self.selected_pr_drafts.len()
                                )))
                                .children(self.selected_pr_drafts.iter().map(|d| {
                                    let draft_id = d.id.clone();
                                    h_flex()
                                        .justify_between()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .child(format!("{}: {}", d.file_path, d.body)),
                                        )
                                        .child(
                                            Button::new(ElementId::Name(
                                                format!("forge-del-draft-{draft_id}").into(),
                                            ))
                                            .xsmall()
                                            .ghost()
                                            .label(locale::text("Remove", "删除", "刪除"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.delete_local_review_draft(
                                                    draft_id.clone(),
                                                    cx,
                                                );
                                            })),
                                        )
                                })),
                        )
                    })
                    .child(
                        v_flex()
                            .gap_2()
                            .child(div().h(px(90.0)).child(Input::new(&self.comment_input)))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("forge-review-comment")
                                            .small()
                                            .outline()
                                            .disabled(self.busy_action)
                                            .label(locale::text("Comment", "评论", "評論"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.submit_pr_review(
                                                    ReviewEvent::Comment,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new("forge-review-approve")
                                            .small()
                                            .primary()
                                            .disabled(self.busy_action)
                                            .label(locale::text("Approve", "批准", "核准"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.submit_pr_review(
                                                    ReviewEvent::Approve,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new("forge-review-changes")
                                            .small()
                                            .outline()
                                            .disabled(self.busy_action)
                                            .label(locale::text(
                                                "Request Changes",
                                                "请求修改",
                                                "請求修改",
                                            ))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.submit_pr_review(
                                                    ReviewEvent::RequestChanges,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    ),
                            ),
                    );
            }
            PrSubTab::Checks => {
                if detail.checks.is_empty() {
                    content = content.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text(
                                "No checks reported for this PR",
                                "此 PR 暂无检查项",
                                "此 PR 暫無檢查項",
                            )),
                    );
                }
                for chk in &detail.checks {
                    let is_fail = chk.status == CheckRollupState::Failing;
                    let tone = match chk.status {
                        CheckRollupState::Passing => ForgeStatusTone::Success,
                        CheckRollupState::Failing | CheckRollupState::Cancelled => {
                            ForgeStatusTone::Danger
                        }
                        CheckRollupState::Pending => ForgeStatusTone::Warning,
                        CheckRollupState::None => ForgeStatusTone::Neutral,
                    };
                    let run_id_opt = chk.run_id;
                    let chk_name = chk.name.clone();
                    content = content.child(
                        h_flex()
                            .p_2()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(cx.theme().border.opacity(0.6))
                            .justify_between()
                            .items_center()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div().size(px(8.0)).rounded_full().bg(tone_hsla(tone, cx)),
                                    )
                                    .child(div().text_sm().child(chk.name.clone())),
                            )
                            .child(h_flex().gap_2().when(is_fail, |this| {
                                if let Some(rid) = run_id_opt {
                                    this.child(
                                        Button::new(ElementId::Name(
                                            format!("forge-chk-log-{chk_name}").into(),
                                        ))
                                        .xsmall()
                                        .outline()
                                        .label(locale::text("Inspect Log", "查看日志", "檢視日誌"))
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.load_failed_ci_log(rid, false, cx);
                                            }),
                                        ),
                                    )
                                    .child(
                                        Button::new(ElementId::Name(
                                            format!("forge-chk-fix-{chk_name}").into(),
                                        ))
                                        .xsmall()
                                        .primary()
                                        .label(locale::text(
                                            "Fix CI with Agent",
                                            "让 Agent 修复 CI",
                                            "讓 Agent 修復 CI",
                                        ))
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.load_failed_ci_log(rid, true, cx);
                                            }),
                                        ),
                                    )
                                } else {
                                    this
                                }
                            })),
                    );
                }
                if let Some(tail) = self.selected_log_tail.as_ref() {
                    content = content.child(
                        v_flex()
                            .p_3()
                            .gap_2()
                            .rounded(px(8.0))
                            .bg(cx.theme().background)
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().danger)
                                    .child(format!(
                                        "Redacted Failed Log Tail (Run #{}, {} secrets scrubbed)",
                                        tail.run_id, tail.redacted_secrets_count
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .child(tail.content.clone()),
                            ),
                    );
                }
            }
            PrSubTab::Files => {
                for file in &self.selected_pr_diff {
                    let path = file.path.clone();
                    let viewed = file.viewed;
                    let patch_preview: String = file
                        .patch
                        .as_deref()
                        .unwrap_or("")
                        .chars()
                        .take(1200)
                        .collect();
                    let quote_excerpt = patch_preview.clone();
                    let quote_path = path.clone();
                    let draft_path = path.clone();
                    let is_drafting = self.draft_target_file.as_deref() == Some(path.as_str());

                    content = content.child(
                        v_flex()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(cx.theme().border)
                            .child(
                                h_flex()
                                    .px_3()
                                    .py_2()
                                    .justify_between()
                                    .items_center()
                                    .bg(cx.theme().secondary.opacity(0.45))
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_family(
                                                        cx.theme().mono_font_family.clone(),
                                                    )
                                                    .child(path.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(format!(
                                                        "+{} -{}",
                                                        file.additions, file.deletions
                                                    )),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_1()
                                            .child(
                                                Button::new(ElementId::Name(
                                                    format!("forge-viewed-{path}").into(),
                                                ))
                                                .xsmall()
                                                .ghost()
                                                .selected(viewed)
                                                .label(if viewed {
                                                    locale::text("Viewed", "已审阅", "已審閱")
                                                } else {
                                                    locale::text(
                                                        "Mark Viewed",
                                                        "标记已阅",
                                                        "標記已閱",
                                                    )
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.toggle_file_viewed(
                                                        path.clone(),
                                                        viewed,
                                                        cx,
                                                    );
                                                })),
                                            )
                                            .child(
                                                Button::new(ElementId::Name(
                                                    format!("forge-quote-{quote_path}").into(),
                                                ))
                                                .xsmall()
                                                .ghost()
                                                .label(locale::text(
                                                    "Quote to Composer",
                                                    "引用到输入框",
                                                    "引用到輸入框",
                                                ))
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    let snippet = build_quote_diff_snippet(
                                                        pr_num,
                                                        &quote_path,
                                                        None,
                                                        &quote_excerpt,
                                                    );
                                                    cx.emit(ForgeHubEvent::InsertComposerSnippet {
                                                        text: snippet,
                                                    });
                                                })),
                                            )
                                            .child(
                                                Button::new(ElementId::Name(
                                                    format!("forge-draft-btn-{draft_path}").into(),
                                                ))
                                                .xsmall()
                                                .ghost()
                                                .label(locale::text("Add Note", "记草稿", "記草稿"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.draft_target_file =
                                                        Some(draft_path.clone());
                                                    this.draft_target_line = None;
                                                    this.draft_target_side = None;
                                                    cx.notify();
                                                })),
                                            ),
                                    ),
                            )
                            .when(is_drafting, |this| {
                                let target = file.path.clone();
                                let anchor_badge = self.draft_target_line.map(|ln| {
                                    let side = self.draft_target_side.as_deref().unwrap_or("RIGHT");
                                    format!("L{ln} ({side})")
                                });
                                this.child(
                                    h_flex()
                                        .p_2()
                                        .gap_2()
                                        .items_center()
                                        .when_some(anchor_badge, |row, badge| {
                                            row.child(
                                                div()
                                                    .px_2()
                                                    .py(px(2.0))
                                                    .rounded(px(4.0))
                                                    .bg(cx.theme().primary.opacity(0.15))
                                                    .text_xs()
                                                    .font_family(
                                                        cx.theme().mono_font_family.clone(),
                                                    )
                                                    .text_color(cx.theme().primary)
                                                    .child(badge),
                                            )
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .child(Input::new(&self.draft_comment_input)),
                                        )
                                        .child(
                                            Button::new("forge-draft-save")
                                                .xsmall()
                                                .primary()
                                                .label(locale::text(
                                                    "Queue",
                                                    "加入草稿",
                                                    "加入草稿",
                                                ))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.add_local_review_draft(
                                                            target.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        ),
                                )
                            })
                            .when(!viewed, |this| {
                                let lines = parse_diff_lines_for_ui(
                                    file.patch.as_deref().unwrap_or(""),
                                    160,
                                );
                                let file_path_for_lines = file.path.clone();
                                this.child(
                                    v_flex()
                                        .py_1()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_xs()
                                        .children(lines.into_iter().enumerate().map(
                                            |(line_idx, dl)| {
                                                let fp = file_path_for_lines.clone();
                                                let ln = dl.line_number;
                                                let side = dl.side;
                                                let bg = match dl.kind {
                                                    DiffLineKind::Added => {
                                                        cx.theme().success.opacity(0.10)
                                                    }
                                                    DiffLineKind::Removed => {
                                                        cx.theme().danger.opacity(0.10)
                                                    }
                                                    DiffLineKind::Hunk => {
                                                        cx.theme().secondary.opacity(0.55)
                                                    }
                                                    DiffLineKind::Context => cx.theme().transparent,
                                                };
                                                let fg = match dl.kind {
                                                    DiffLineKind::Hunk => {
                                                        cx.theme().muted_foreground
                                                    }
                                                    _ => cx.theme().foreground,
                                                };
                                                let num_label = ln
                                                    .map(|n| format!("{n:>4}"))
                                                    .unwrap_or_else(|| "    ".to_string());
                                                let row = h_flex()
                                                    .id(ElementId::Name(
                                                        format!("forge-diff-line-{fp}-{line_idx}")
                                                            .into(),
                                                    ))
                                                    .px_2()
                                                    .gap_2()
                                                    .bg(bg)
                                                    .text_color(fg)
                                                    .child(
                                                        div()
                                                            .w(px(36.0))
                                                            .flex_none()
                                                            .text_color(cx.theme().muted_foreground)
                                                            .child(num_label),
                                                    )
                                                    .child(div().flex_1().child(dl.text));
                                                if let Some(target_line) = ln {
                                                    row.cursor_pointer()
                                                        .hover(|s| {
                                                            s.bg(cx.theme().primary.opacity(0.14))
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.draft_target_file =
                                                                    Some(fp.clone());
                                                                this.draft_target_line =
                                                                    Some(target_line);
                                                                this.draft_target_side =
                                                                    Some(side.to_string());
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .into_any_element()
                                                } else {
                                                    row.into_any_element()
                                                }
                                            },
                                        )),
                                )
                            }),
                    );
                }
            }
        }

        content.into_any_element()
    }

    fn render_issue_detail(&self, detail: &ForgeIssueDetail, cx: &mut Context<Self>) -> AnyElement {
        let issue = &detail.summary;
        let html_url = issue.html_url.clone();
        let usage_badge = detail
            .usage_attribution
            .as_ref()
            .filter(|u| u.linked_session_count > 0)
            .map(format_usage_attribution);

        v_flex()
            .flex_1()
            .min_h_0()
            .p_5()
            .gap_4()
            .overflow_y_scrollbar()
            .child(
                h_flex()
                    .justify_between()
                    .items_start()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(format!("#{} {}", issue.number, issue.title)),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "{} · @{}",
                                                issue.state, issue.author_login
                                            )),
                                    )
                                    .when_some(usage_badge, |this, badge| {
                                        this.child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(px(6.0))
                                                .bg(cx.theme().secondary)
                                                .text_xs()
                                                .child(badge),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_none()
                            .child(
                                Button::new("forge-work-on-issue")
                                    .small()
                                    .primary()
                                    .label(locale::text(
                                        "Work on Issue",
                                        "开始处理此 Issue",
                                        "開始處理此 Issue",
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.work_on_selected_issue(cx);
                                    })),
                            )
                            .child(
                                Button::new("forge-handoff-bot")
                                    .small()
                                    .outline()
                                    .disabled(self.busy_action)
                                    .label(locale::text(
                                        "Hand Off to Bot",
                                        "交由 Bot 跟进",
                                        "交由 Bot 跟進",
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dispatch_selected_issue_to_bot(cx);
                                    })),
                            )
                            .child(
                                Button::new("forge-issue-browser")
                                    .small()
                                    .ghost()
                                    .label(locale::text("Browser", "浏览器", "瀏覽器"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(ForgeHubEvent::OpenExternalUrl {
                                            url: html_url.clone(),
                                        });
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .p_3()
                    .rounded(px(8.0))
                    .bg(cx.theme().secondary.opacity(0.35))
                    .text_sm()
                    .child(if detail.body.trim().is_empty() {
                        locale::text("No description provided", "暂无描述", "暫無描述").to_string()
                    } else {
                        detail.body.clone()
                    }),
            )
            .children(detail.comments.iter().map(|c| {
                v_flex()
                    .p_3()
                    .gap_1()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.6))
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("@{}", c.author_login)),
                    )
                    .child(div().text_sm().child(c.body.clone()))
            }))
            .child(
                v_flex()
                    .gap_2()
                    .child(div().h(px(84.0)).child(Input::new(&self.comment_input)))
                    .child(
                        Button::new("forge-issue-comment-submit")
                            .small()
                            .primary()
                            .disabled(self.busy_action)
                            .label(locale::text("Post Comment", "发布评论", "發佈評論"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_issue_comment(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_projects_board_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let board = self
            .selected_board_id
            .as_deref()
            .and_then(|id| self.project_boards.iter().find(|b| b.id == id))
            .or_else(|| self.project_boards.first());

        let Some(board) = board else {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "No Projects V2 boards found for this repository",
                            "当前仓库暂无 Projects V2 看板",
                            "目前倉庫暫無 Projects V2 看板",
                        )),
                )
                .into_any_element();
        };

        let board_url = board.html_url.clone();
        v_flex()
            .flex_1()
            .min_h_0()
            .p_5()
            .gap_4()
            .overflow_y_scrollbar()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_lg()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(format!("#{} {}", board.number, board.title)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{} columns",
                                        board.columns.len()
                                    )),
                            ),
                    )
                    .when(!board_url.is_empty(), |this| {
                        this.child(
                            Button::new("forge-board-browser")
                                .small()
                                .ghost()
                                .label(locale::text("Browser", "浏览器", "瀏覽器"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(ForgeHubEvent::OpenExternalUrl {
                                        url: board_url.clone(),
                                    });
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .overflow_x_scrollbar()
                    .children(board.columns.iter().enumerate().map(|(col_idx, col)| {
                        v_flex()
                            .id(ElementId::Name(format!("forge-board-col-{col_idx}").into()))
                            .w(px(260.0))
                            .flex_none()
                            .p_2()
                            .gap_2()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(cx.theme().border.opacity(0.65))
                            .bg(cx.theme().secondary.opacity(0.28))
                            .child(
                                h_flex()
                                    .justify_between()
                                    .items_center()
                                    .px_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child(col.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(col.items.len().to_string()),
                                    ),
                            )
                            .children(col.items.iter().enumerate().map(|(item_idx, item)| {
                                let item_num = item.entity_number;
                                let item_kind = item.entity_kind;
                                let item_title = item.title.clone();
                                let item_url = item.html_url.clone();
                                let ws_for_work = self.workspace_id.clone();
                                let repo_for_bot = self.repo.clone();
                                v_flex()
                                    .id(ElementId::Name(
                                        format!("forge-board-item-{col_idx}-{item_idx}").into(),
                                    ))
                                    .p_2()
                                    .gap_1()
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(cx.theme().border.opacity(0.55))
                                    .bg(cx.theme().background)
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(cx.theme().foreground)
                                            .child(match item_num {
                                                Some(n) => format!("#{n} {item_title}"),
                                                None => item_title.clone(),
                                            }),
                                    )
                                    .when(!item.assignees.is_empty(), |card| {
                                        card.child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(
                                                    item.assignees
                                                        .iter()
                                                        .map(|a| format!("@{a}"))
                                                        .collect::<Vec<_>>()
                                                        .join(", "),
                                                ),
                                        )
                                    })
                                    .child(
                                        h_flex()
                                            .pt_1()
                                            .gap_1()
                                            .when(
                                                item_kind == Some(ForgeEntityKind::Issue)
                                                    && item_num.is_some()
                                                    && ws_for_work.is_some(),
                                                |row| {
                                                    let ws_id = ws_for_work.clone().unwrap();
                                                    let num = item_num.unwrap();
                                                    let title_for_prompt = item_title.clone();
                                                    let repo_for_dispatch = repo_for_bot.clone();
                                                    let ws_for_dispatch = ws_id.clone();
                                                    row.child(
                                                        Button::new(ElementId::Name(
                                                            format!(
                                                                "forge-board-work-{col_idx}-{item_idx}"
                                                            )
                                                            .into(),
                                                        ))
                                                        .xsmall()
                                                        .primary()
                                                        .label(locale::text(
                                                            "Work",
                                                            "处理",
                                                            "處理",
                                                        ))
                                                        .on_click(cx.listener(
                                                            move |_, _, _, cx| {
                                                                cx.emit(
                                                                    ForgeHubEvent::StartSessionWithPrompt {
                                                                        workspace_id: ws_id.clone(),
                                                                        prompt: format!(
                                                                            "Work on issue #{num}: {title_for_prompt}"
                                                                        ),
                                                                    },
                                                                );
                                                            },
                                                        )),
                                                    )
                                                    .when_some(repo_for_dispatch, |row, repo| {
                                                        row.child(
                                                            Button::new(ElementId::Name(
                                                                format!(
                                                                    "forge-board-bot-{col_idx}-{item_idx}"
                                                                )
                                                                .into(),
                                                            ))
                                                            .xsmall()
                                                            .outline()
                                                            .label(locale::text(
                                                                "Bot",
                                                                "交 Bot",
                                                                "交 Bot",
                                                            ))
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let input =
                                                                        DispatchIssueToBotInput {
                                                                            workspace_id:
                                                                                ws_for_dispatch
                                                                                    .clone(),
                                                                            repo: repo.clone(),
                                                                            issue_number: num,
                                                                            bot_id: None,
                                                                            instruction: None,
                                                                        };
                                                                    this.busy_action = true;
                                                                    cx.notify();
                                                                    let backend =
                                                                        this.backend.clone();
                                                                    let runner = gpui_tokio::Tokio::spawn(
                                                                        cx,
                                                                        async move {
                                                                            backend
                                                                                .forge()
                                                                                .dispatch_issue_to_bot(
                                                                                    input,
                                                                                )
                                                                                .await
                                                                        },
                                                                    );
                                                                    this._action_task =
                                                                        Some(cx.spawn(
                                                                            async move |this, cx| {
                                                                                let res = runner.await;
                                                                                let _ = this.update(
                                                                                    cx,
                                                                                    |view, cx| {
                                                                                        view.busy_action =
                                                                                            false;
                                                                                        match res {
                                                                                            Ok(Ok(item)) => {
                                                                                                view.notice_message = Some(format!(
                                                                                                    "Dispatched issue #{num} to Bot ({})",
                                                                                                    item.item_id
                                                                                                ));
                                                                                            }
                                                                                            Ok(Err(err)) => {
                                                                                                view.error_message = Some(
                                                                                                    err.to_string(),
                                                                                                );
                                                                                            }
                                                                                            Err(err) => {
                                                                                                view.error_message = Some(
                                                                                                    err.to_string(),
                                                                                                );
                                                                                            }
                                                                                        }
                                                                                        cx.notify();
                                                                                    },
                                                                                );
                                                                            },
                                                                        ));
                                                                },
                                                            )),
                                                        )
                                                    })
                                                },
                                            )
                                            .when_some(item_url, |row, url| {
                                                row.child(
                                                    Button::new(ElementId::Name(
                                                        format!(
                                                            "forge-board-open-{col_idx}-{item_idx}"
                                                        )
                                                        .into(),
                                                    ))
                                                    .xsmall()
                                                    .ghost()
                                                    .label(locale::text("Open", "打开", "開啟"))
                                                    .on_click(cx.listener(
                                                        move |_, _, _, cx| {
                                                            cx.emit(
                                                                ForgeHubEvent::OpenExternalUrl {
                                                                    url: url.clone(),
                                                                },
                                                            );
                                                        },
                                                    )),
                                                )
                                            }),
                                    )
                            }))
                    })),
            )
            .into_any_element()
    }
}

impl Render for ForgeHubView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = v_flex()
            .id("forge-hub-view")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .size_full()
            .min_h_0()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_header(cx));

        if let Some(err) = self.error_message.as_ref() {
            root = root.child(
                h_flex()
                    .px_4()
                    .py_2()
                    .bg(cx.theme().danger.opacity(0.12))
                    .border_b_1()
                    .border_color(cx.theme().danger.opacity(0.35))
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().danger)
                            .child(err.clone()),
                    )
                    .child(
                        Button::new("forge-dismiss-error")
                            .xsmall()
                            .ghost()
                            .label(locale::text("Dismiss", "关闭", "關閉"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.error_message = None;
                                cx.notify();
                            })),
                    ),
            );
        } else if let Some(notice) = self.notice_message.as_ref() {
            root = root.child(
                h_flex()
                    .px_4()
                    .py_2()
                    .bg(cx.theme().success.opacity(0.12))
                    .border_b_1()
                    .border_color(cx.theme().success.opacity(0.35))
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().success)
                            .child(notice.clone()),
                    )
                    .child(
                        Button::new("forge-dismiss-notice")
                            .xsmall()
                            .ghost()
                            .label(locale::text("Dismiss", "关闭", "關閉"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.notice_message = None;
                                cx.notify();
                            })),
                    ),
            );
        }

        if self.workspace_id.is_none() {
            return root.child(
                v_flex().flex_1().items_center().justify_center().child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "Select a Git workspace or session to browse Repo Hub",
                            "请先选择一个 Git 工作区或会话以打开仓库中心",
                            "請先選擇一個 Git 工作區或會話以開啟倉庫中心",
                        )),
                ),
            );
        }

        if let Some(readiness) = self.readiness.as_ref()
            && !readiness.is_ready()
        {
            return root.child(self.render_readiness_setup(readiness, cx));
        }

        let detail_pane: AnyElement = if self.create_mode != CreateComposerMode::None {
            self.render_create_panel(cx)
        } else {
            match self.active_tab {
                RepoHubTab::ChangeRequests => match self.selected_pr_detail.as_ref() {
                    Some(detail) => self.render_pr_detail(detail, cx),
                    None => v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "Select a Pull Request to inspect checks, files, and reviews",
                                    "选择一个 Pull Request 查看检查、文件与评审",
                                    "選擇一個 Pull Request 檢視檢查、檔案與評審",
                                )),
                        )
                        .into_any_element(),
                },
                RepoHubTab::Issues => match self.selected_issue_detail.as_ref() {
                    Some(detail) => self.render_issue_detail(detail, cx),
                    None => v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "Select an Issue to read context or hand off to an Agent",
                                    "选择一个 Issue 查看上下文或交给 Agent 处理",
                                    "選擇一個 Issue 檢視上下文或交給 Agent 處理",
                                )),
                        )
                        .into_any_element(),
                },
                RepoHubTab::CiRuns => match self.selected_log_tail.as_ref() {
                    Some(tail) => v_flex()
                        .flex_1()
                        .p_5()
                        .gap_2()
                        .overflow_y_scrollbar()
                        .child(div().text_sm().font_semibold().child(format!(
                            "Failed Log Tail · Run #{} ({} secrets redacted)",
                            tail.run_id, tail.redacted_secrets_count
                        )))
                        .child(
                            div()
                                .p_3()
                                .rounded(px(8.0))
                                .bg(cx.theme().secondary.opacity(0.4))
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .child(tail.content.clone()),
                        )
                        .into_any_element(),
                    None => v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "Select a failed CI run to inspect its redacted log tail",
                                    "选择失败的 CI 运行以查看脱敏日志",
                                    "選擇失敗的 CI 執行以檢視脫敏日誌",
                                )),
                        )
                        .into_any_element(),
                },
                RepoHubTab::Releases => v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(locale::text(
                                "Repository releases listed on the left",
                                "左侧展示仓库发布版本列表",
                                "左側顯示倉庫發佈版本清單",
                            )),
                    )
                    .into_any_element(),
                RepoHubTab::Projects => self.render_projects_board_detail(cx),
            }
        };

        root.child(
            h_flex()
                .flex_1()
                .min_h_0()
                .child(self.render_master_list(cx))
                .child(detail_pane),
        )
    }
}

/// Maps shared semantic [`ForgeStatusTone`] to GPUI Kit `cx.theme()` tokens.
pub(crate) fn tone_hsla(tone: ForgeStatusTone, cx: &gpui::App) -> gpui::Hsla {
    match tone {
        ForgeStatusTone::Neutral => cx.theme().muted_foreground,
        ForgeStatusTone::Info => cx.theme().info,
        ForgeStatusTone::Success => cx.theme().success,
        ForgeStatusTone::Warning => cx.theme().warning,
        ForgeStatusTone::Danger => cx.theme().danger,
        ForgeStatusTone::Merged => cx.theme().primary,
    }
}

/// Renders the compact 5-state PR/CI card for `RightRailMode::Git` using the
/// shared `vibex_ui::project_branch_forge_card` view-model.
pub(crate) fn render_compact_branch_forge_card<V: 'static>(
    status: &BranchForgeStatus,
    on_action: impl Fn(BranchForgeCardAction, &mut V, &mut Window, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let model: BranchForgeCardModel = project_branch_forge_card(status, locale::shared_locale());
    let badge_color = tone_hsla(model.tone, cx);
    let primary_action = model.primary_action.clone();
    let on_primary = on_action.clone();

    v_flex()
        .id("git-rail-branch-forge-card")
        .mx_3()
        .my_2()
        .p_2()
        .gap_1()
        .rounded(px(8.0))
        .border_1()
        .border_color(cx.theme().border.opacity(0.8))
        .bg(cx.theme().secondary.opacity(0.35))
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .truncate()
                        .text_color(cx.theme().foreground)
                        .child(model.title),
                )
                .child(
                    div()
                        .px_1p5()
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .flex_none()
                        .bg(badge_color.opacity(0.16))
                        .text_color(badge_color)
                        .text_xs()
                        .font_medium()
                        .child(model.badge),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(model.subtitle),
        )
        .when_some(model.stale_notice, |this, notice| {
            this.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(SharedString::from(notice)),
            )
        })
        .child(
            h_flex()
                .pt_1()
                .gap_1()
                .child(
                    Button::new("git-rail-forge-primary")
                        .xsmall()
                        .primary()
                        .label(model.primary_label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            on_primary(primary_action.clone(), this, window, cx);
                        })),
                )
                .when_some(
                    model.secondary_label.zip(model.secondary_action),
                    |this, (sec_label, sec_action)| {
                        let on_secondary = on_action.clone();
                        this.child(
                            Button::new("git-rail-forge-secondary")
                                .xsmall()
                                .ghost()
                                .label(sec_label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    on_secondary(sec_action.clone(), this, window, cx);
                                })),
                        )
                    },
                ),
        )
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffLineKind {
    Hunk,
    Added,
    Removed,
    Context,
}

struct ParsedDiffLine {
    kind: DiffLineKind,
    line_number: Option<u32>,
    side: &'static str,
    text: String,
}

fn parse_hunk_start(token: &str, prefix: char) -> Option<u32> {
    let rest = token.strip_prefix(prefix)?;
    let num_str = rest.split(',').next().unwrap_or(rest);
    num_str.parse::<u32>().ok()
}

fn parse_diff_lines_for_ui(patch: &str, max_lines: usize) -> Vec<ParsedDiffLine> {
    let mut out = Vec::new();
    let mut old_line: u32 = 0;
    let mut new_line: u32 = 0;

    for raw in patch.lines() {
        if out.len() >= max_lines {
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Hunk,
                line_number: None,
                side: "RIGHT",
                text: format!("[diff truncated at {max_lines} lines]"),
            });
            break;
        }
        if raw.starts_with("@@") {
            for tok in raw.split_whitespace() {
                if let Some(n) = parse_hunk_start(tok, '-') {
                    old_line = n;
                } else if let Some(n) = parse_hunk_start(tok, '+') {
                    new_line = n;
                }
            }
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Hunk,
                line_number: None,
                side: "RIGHT",
                text: raw.to_string(),
            });
        } else if raw.starts_with('+') && !raw.starts_with("+++") {
            let ln = if new_line > 0 { Some(new_line) } else { None };
            if new_line > 0 {
                new_line = new_line.saturating_add(1);
            }
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Added,
                line_number: ln,
                side: "RIGHT",
                text: raw.to_string(),
            });
        } else if raw.starts_with('-') && !raw.starts_with("---") {
            let ln = if old_line > 0 { Some(old_line) } else { None };
            if old_line > 0 {
                old_line = old_line.saturating_add(1);
            }
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Removed,
                line_number: ln,
                side: "LEFT",
                text: raw.to_string(),
            });
        } else {
            let ln = if new_line > 0 { Some(new_line) } else { None };
            if old_line > 0 {
                old_line = old_line.saturating_add(1);
            }
            if new_line > 0 {
                new_line = new_line.saturating_add(1);
            }
            out.push(ParsedDiffLine {
                kind: DiffLineKind::Context,
                line_number: ln,
                side: "RIGHT",
                text: raw.to_string(),
            });
        }
    }

    if out.is_empty() {
        out.push(ParsedDiffLine {
            kind: DiffLineKind::Context,
            line_number: None,
            side: "RIGHT",
            text: "(no text diff available)".to_string(),
        });
    }
    out
}
