//! Desktop Repo Hub (`仓库中心`) Native Shell (`nsh`) host and shared compact
//! 5-state Branch PR/CI card renderer for `RightRailMode::Git`.
//!
//! Mounts [`vibex_forge_ui::ForgeHubRoot`] inside `apps/desktop` via
//! `nsh_platform_gpui::AppView`, pushing immutable [`ForgeHubSnapshot`] updates
//! over a typed [`ForgeHubBridge`] and executing [`ForgeHubCommand`] actions
//! against [`BackendFacade`]. All legacy GPUI Kit Repo Hub page views have been
//! removed.

use std::sync::Arc;

use futures_util::StreamExt as _;
use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Task, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use vibex_backend::{BackendFacade, DisconnectedBackend};
use vibex_core::{
    BranchForgeStatus, ChangeRequestDetail, ChangeRequestListQuery, ChangeRequestState,
    ChangeRequestSummary, CiRunListQuery, CloseChangeRequestInput, CreateChangeRequestInput,
    CreateIssueInput, DispatchIssueToBotInput, ForgeCapabilities, ForgeDiffFile, ForgeEntityKind,
    ForgeIssueDetail, ForgeIssueSummary, ForgeProjectBoard, ForgeReadiness, ForgeReleaseSummary,
    ForgeRepoConventions, ForgeRepoRef, ForgeReviewDraft, ForgeWorkflowRun, IssueListQuery,
    MergeChangeRequestInput, MergeMethod, PostCommentInput, PreviewPrInput, PreviewPrOutcome,
    RedactedLogTail, RerunCiInput, ReviewEvent, SubmitReviewInput, TeardownPrPreviewInput,
    WorkspaceId, unix_timestamp_ms,
};
use vibex_forge_ui::{
    CreateComposerMode, ForgeHubAppearance, ForgeHubBridge, ForgeHubCommand, ForgeHubLocale,
    ForgeHubRoot, ForgeHubSnapshot, ForgeHubThemePalette, PendingForkPreviewConfirmation,
    PendingMergeConfirmation, PrQuickFilter, PrSubTab, ThemeRgba,
};
use vibex_ui::{
    BranchForgeCardAction, BranchForgeCardModel, ForgeStatusTone, RepoHubTab, build_fix_ci_prompt,
    build_work_on_issue_prompt, project_branch_forge_card,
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

struct ForgeNshHostState {
    nsh_view: Entity<nsh_platform_gpui::AppView>,
    bridge: Arc<ForgeHubBridge>,
    _command_task: Task<()>,
    last_dark: bool,
    last_theme_overrides: Option<String>,
    last_font_scale: f32,
    last_nsh_locale: Option<nsh_core::platform::Locale>,
    text_system_font_count: usize,
    last_snapshot: Option<ForgeHubSnapshot>,
    revision: u64,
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
    quick_filter: Option<PrQuickFilter>,
    search_query: String,
    loading: bool,
    loading_more: bool,
    busy_action: bool,
    error_message: Option<String>,
    notice_message: Option<String>,
    snapshot_now_ms: i64,

    prs: Vec<ChangeRequestSummary>,
    pr_next_cursor: Option<String>,
    selected_pr_number: Option<u64>,
    selected_pr_detail: Option<ChangeRequestDetail>,
    selected_pr_diff: Vec<ForgeDiffFile>,
    selected_pr_drafts: Vec<ForgeReviewDraft>,
    pr_sub_tab: PrSubTab,
    active_preview: Option<PreviewPrOutcome>,

    issues: Vec<ForgeIssueSummary>,
    issue_next_cursor: Option<String>,
    selected_issue_number: Option<u64>,
    selected_issue_detail: Option<ForgeIssueDetail>,

    ci_runs: Vec<ForgeWorkflowRun>,
    selected_ci_run_id: Option<u64>,
    selected_log_tail: Option<RedactedLogTail>,

    releases: Vec<ForgeReleaseSummary>,
    selected_release_tag: Option<String>,

    project_boards: Vec<ForgeProjectBoard>,
    selected_board_id: Option<String>,

    create_mode: CreateComposerMode,
    pending_merge: Option<PendingMergeConfirmation>,
    pending_fork_preview: Option<PendingForkPreviewConfirmation>,

    nsh_host: Option<ForgeNshHostState>,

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
    pub(crate) fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            backend: Arc::new(DisconnectedBackend::facade()),
            workspace_id: None,
            all_projects_scope: false,
            readiness: None,
            capabilities: ForgeCapabilities::github(),
            repo: None,
            conventions: ForgeRepoConventions::default(),
            active_tab: RepoHubTab::ChangeRequests,
            state_filter: "open".to_string(),
            quick_filter: None,
            search_query: String::new(),
            loading: false,
            loading_more: false,
            busy_action: false,
            error_message: None,
            notice_message: None,
            snapshot_now_ms: unix_timestamp_ms(),
            prs: Vec::new(),
            pr_next_cursor: None,
            selected_pr_number: None,
            selected_pr_detail: None,
            selected_pr_diff: Vec::new(),
            selected_pr_drafts: Vec::new(),
            pr_sub_tab: PrSubTab::Overview,
            active_preview: None,
            issues: Vec::new(),
            issue_next_cursor: None,
            selected_issue_number: None,
            selected_issue_detail: None,
            ci_runs: Vec::new(),
            selected_ci_run_id: None,
            selected_log_tail: None,
            releases: Vec::new(),
            selected_release_tag: None,
            project_boards: Vec::new(),
            selected_board_id: None,
            create_mode: CreateComposerMode::None,
            pending_merge: None,
            pending_fork_preview: None,
            nsh_host: None,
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
        self.pr_next_cursor = None;
        self.selected_pr_number = None;
        self.selected_pr_detail = None;
        self.selected_pr_diff.clear();
        self.selected_pr_drafts.clear();
        self.active_preview = None;
        self.issues.clear();
        self.issue_next_cursor = None;
        self.selected_issue_number = None;
        self.selected_issue_detail = None;
        self.ci_runs.clear();
        self.selected_ci_run_id = None;
        self.selected_log_tail = None;
        self.releases.clear();
        self.selected_release_tag = None;
        self.project_boards.clear();
        self.selected_board_id = None;
        self.create_mode = CreateComposerMode::None;
        self.pending_merge = None;
        self.pending_fork_preview = None;
        self.loading = false;
        self.loading_more = false;
        self.busy_action = false;
        self.error_message = None;
        self.notice_message = None;
        self.snapshot_now_ms = unix_timestamp_ms();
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
    /// or opening the Create PR modal.
    pub(crate) fn activate(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        focus_pr_number: Option<u64>,
        open_create_pr: bool,
        cx: &mut Context<Self>,
    ) {
        let workspace_changed = self.workspace_id != workspace_id;
        self.workspace_id = workspace_id;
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
            self.selected_pr_drafts.clear();
            self.selected_issue_number = None;
            self.selected_issue_detail = None;
            self.selected_ci_run_id = None;
            self.selected_log_tail = None;
            self.selected_release_tag = None;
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
        self.selected_ci_run_id = Some(run_id);
        self.refresh_all(None, cx);
        self.load_failed_ci_log(run_id, None, false, cx);
    }

    pub(crate) fn refresh_all(&mut self, focus_pr_number: Option<u64>, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            self.loading = false;
            cx.notify();
            return;
        };
        self.loading = true;
        self.loading_more = false;
        self.error_message = None;
        self.snapshot_now_ms = unix_timestamp_ms();
        cx.notify();

        let backend = self.backend.clone();
        let active_tab = self.active_tab;
        let state_filter = self.state_filter.clone();
        let quick_filter = self.quick_filter;
        let search = {
            let trimmed = self.search_query.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        };
        let all_projects_scope = self.all_projects_scope;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let probe = backend.forge().probe_readiness(ws_id.clone()).await;
            let changed_paths: Vec<String> = backend
                .git()
                .git_status(ws_id.clone())
                .await
                .map(|status| status.changes.into_iter().map(|c| c.path).collect())
                .unwrap_or_default();
            let conventions = backend
                .forge()
                .discover_conventions(ws_id.clone(), changed_paths)
                .await
                .unwrap_or_default();

            let (readiness, capabilities, repo) = match probe {
                Ok((r, c, repo)) => (Some(r), c, repo),
                Err(err) => return Err(err.message),
            };

            let is_ready = readiness.as_ref().is_some_and(ForgeReadiness::is_ready);
            let active_login = readiness.as_ref().and_then(|r| r.active_login.clone());
            let author_filter = if quick_filter == Some(PrQuickFilter::Mine) {
                active_login.clone()
            } else {
                None
            };
            let review_requested = quick_filter == Some(PrQuickFilter::ReviewRequested);
            let draft_only = quick_filter == Some(PrQuickFilter::Draft);
            let mut prs = Vec::new();
            let mut pr_next_cursor: Option<String> = None;
            let mut issues = Vec::new();
            let mut issue_next_cursor: Option<String> = None;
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
                                            author: author_filter.clone(),
                                            review_requested,
                                            search: search.clone(),
                                            limit: 20,
                                            cursor: None,
                                        })
                                        .await
                                {
                                    prs.extend(page.items);
                                }
                            }
                            if draft_only {
                                prs.retain(|p| p.state == ChangeRequestState::Draft);
                            }
                            prs.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
                        } else if repo.is_some() {
                            match backend
                                .forge()
                                .list_change_requests(ChangeRequestListQuery {
                                    workspace_id: Some(ws_id.clone()),
                                    repo: repo.clone(),
                                    state: Some(state_filter),
                                    author: author_filter,
                                    review_requested,
                                    search,
                                    limit: 30,
                                    cursor: None,
                                })
                                .await
                            {
                                Ok(page) => {
                                    pr_next_cursor = page.next_cursor;
                                    prs = page.items;
                                    if draft_only {
                                        prs.retain(|p| p.state == ChangeRequestState::Draft);
                                    }
                                }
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
                                            search: search.clone(),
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
                                    search,
                                    limit: 30,
                                    cursor: None,
                                })
                                .await
                            {
                                Ok(page) => {
                                    issue_next_cursor = page.next_cursor;
                                    issues = page.items;
                                }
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
                pr_next_cursor,
                issues,
                issue_next_cursor,
                ci_runs,
                releases,
                project_boards,
            ))
        });

        self._load_task =
            Some(cx.spawn(async move |this, cx| {
                let outcome = runner.await;
                let _ =
                    this.update(cx, |view, cx| {
                        view.loading = false;
                        view.snapshot_now_ms = unix_timestamp_ms();
                        let (
                            readiness,
                            capabilities,
                            repo,
                            conventions,
                            fetch_error,
                            prs,
                            pr_next_cursor,
                            issues,
                            issue_next_cursor,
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
                                view.pr_next_cursor = pr_next_cursor;
                                let target_num = focus_pr_number
                                    .or(view.selected_pr_number)
                                    .filter(|n| view.prs.iter().any(|p| p.number == *n))
                                    .or_else(|| view.prs.first().map(|p| p.number));
                                if let Some(num) = target_num {
                                    view.select_pr(num, cx);
                                } else {
                                    view.selected_pr_number = None;
                                    view.selected_pr_detail = None;
                                    view.selected_pr_diff.clear();
                                    view.selected_pr_drafts.clear();
                                }
                            }
                            RepoHubTab::Issues => {
                                view.issues = issues;
                                view.issue_next_cursor = issue_next_cursor;
                                let target_num = view
                                    .selected_issue_number
                                    .filter(|n| view.issues.iter().any(|i| i.number == *n))
                                    .or_else(|| view.issues.first().map(|i| i.number));
                                if let Some(num) = target_num {
                                    view.select_issue(num, cx);
                                } else {
                                    view.selected_issue_number = None;
                                    view.selected_issue_detail = None;
                                }
                            }
                            RepoHubTab::CiRuns => {
                                view.ci_runs = ci_runs;
                                if view
                                    .selected_ci_run_id
                                    .is_none_or(|id| !view.ci_runs.iter().any(|r| r.run_id == id))
                                {
                                    view.selected_ci_run_id =
                                        view.ci_runs.first().map(|r| r.run_id);
                                }
                            }
                            RepoHubTab::Releases => {
                                view.releases = releases;
                                if view.selected_release_tag.as_deref().is_none_or(|tag| {
                                    !view.releases.iter().any(|r| r.tag_name == tag)
                                }) {
                                    view.selected_release_tag =
                                        view.releases.first().map(|r| r.tag_name.clone());
                                }
                            }
                            RepoHubTab::Projects => {
                                view.project_boards = project_boards;
                                if view.selected_board_id.as_ref().is_none_or(|id| {
                                    !view.project_boards.iter().any(|b| &b.id == id)
                                }) {
                                    view.selected_board_id =
                                        view.project_boards.first().map(|b| b.id.clone());
                                }
                            }
                        }
                        cx.notify();
                    });
            }));
    }

    // -----------------------------------------------------------------------
    // NSH Host Lifecycle & Bridge Sync
    // -----------------------------------------------------------------------

    fn ensure_nsh_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // On Linux, loading a new system font updates GPUI's TextSystem.
        // Recreating the embedded NSH host refreshes its cached font table.
        let text_system_font_count = cx.text_system().all_font_names().len();
        if self
            .nsh_host
            .as_ref()
            .is_some_and(|host| host.text_system_font_count != text_system_font_count)
            && let Some(old_host) = self.nsh_host.take()
        {
            old_host.nsh_view.read(cx).stop();
        }

        let is_dark = cx.theme().is_dark();
        let reduced_motion = crate::motion::reduced_motion(cx);
        let snapshot = self.build_snapshot(reduced_motion, cx);
        let font_scale = snapshot.appearance.ui_font_scale();
        let nsh_locale = forge_locale_to_nsh_locale(snapshot.locale);
        let theme_overrides_json = build_forge_nsh_theme_overrides_json(&snapshot.appearance, cx);

        if self.nsh_host.is_none() {
            let mut initial = snapshot.clone();
            initial.revision = 1;
            let (bridge, mut command_rx) = ForgeHubBridge::new(initial);
            bridge.set_reduced_motion(reduced_motion);

            let appearance = if is_dark {
                nsh_platform_gpui::Appearance::Dark
            } else {
                nsh_platform_gpui::Appearance::Light
            };

            let options = nsh_platform_gpui::AppOptions {
                inline_root: true,
                app_id: "ai.vibex.forge-hub".to_owned(),
                appearance,
                context: nsh_core::element::EngineContext::default().with(bridge.clone()),
                ..Default::default()
            };
            let overrides_init = theme_overrides_json.clone();
            let nsh_view = cx.new(|cx| {
                let view = nsh_platform_gpui::AppView::new(options, window, cx);
                let mut root =
                    nsh_platform_gpui::Root::of::<ForgeHubRoot>().app_id("ai.vibex.forge-hub");
                if let Ok(tokens) = nsh_base::tokens_of(None) {
                    root = root.tokens(tokens);
                }
                view.load(nsh_platform_gpui::App::Rust(root));
                let _ = view.set_theme_overrides(Some(&overrides_init), cx);
                view.set_font_scale(Some(font_scale), cx);
                view.set_locale(nsh_locale, cx);
                view
            });

            let command_task = cx.spawn(async move |this, cx| {
                while let Some(cmd) = command_rx.next().await {
                    let alive = this.update(cx, |this, cx| {
                        this.handle_nsh_command(cmd, cx);
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            });

            self.nsh_host = Some(ForgeNshHostState {
                nsh_view,
                bridge,
                _command_task: command_task,
                last_dark: is_dark,
                last_theme_overrides: Some(theme_overrides_json),
                last_font_scale: font_scale,
                last_nsh_locale: nsh_locale,
                text_system_font_count,
                last_snapshot: Some(snapshot),
                revision: 1,
            });
        } else if let Some(host) = self.nsh_host.as_mut() {
            host.bridge.set_reduced_motion(reduced_motion);
            if host.last_dark != is_dark {
                host.last_dark = is_dark;
                let appearance = if is_dark {
                    nsh_platform_gpui::Appearance::Dark
                } else {
                    nsh_platform_gpui::Appearance::Light
                };
                host.nsh_view.update(cx, |v, cx| {
                    v.set_appearance(appearance, cx);
                });
            }

            if host.last_theme_overrides.as_deref() != Some(theme_overrides_json.as_str()) {
                host.last_theme_overrides = Some(theme_overrides_json.clone());
                host.nsh_view.update(cx, |v, cx| {
                    let _ = v.set_theme_overrides(Some(&theme_overrides_json), cx);
                });
            }

            if (host.last_font_scale - font_scale).abs() > 1e-4 {
                host.last_font_scale = font_scale;
                host.nsh_view.update(cx, |v, cx| {
                    v.set_font_scale(Some(font_scale), cx);
                });
            }

            if host.last_nsh_locale != nsh_locale {
                host.last_nsh_locale = nsh_locale;
                host.nsh_view.update(cx, |v, cx| {
                    v.set_locale(nsh_locale, cx);
                });
            }

            if host.last_snapshot.as_ref() != Some(&snapshot) {
                host.last_snapshot = Some(snapshot.clone());
                host.revision = host.revision.saturating_add(1);
                let mut next = snapshot;
                next.revision = host.revision;
                host.bridge.push_snapshot(next);
            }
        }
    }

    fn build_snapshot(&self, reduced_motion: bool, cx: &Context<Self>) -> ForgeHubSnapshot {
        let t = cx.theme();
        let is_dark = t.is_dark();
        let iface_px = f32::from(t.font_size).round().clamp(11.0, 22.0) as u16;
        let mono_px = f32::from(t.mono_font_size).round().clamp(10.0, 22.0) as u16;
        let code_font_family = {
            let trimmed = t.mono_font_family.as_ref().trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(".SystemUIFont") {
                None
            } else {
                Some(trimmed.to_string())
            }
        };

        ForgeHubSnapshot {
            revision: 0,
            locale: ForgeHubLocale::from_shared(locale::shared_locale()),
            dark_mode: is_dark,
            theme_palette: Some(build_forge_theme_palette(cx)),
            appearance: ForgeHubAppearance {
                interface_font_size_px: iface_px,
                code_font_size_px: mono_px,
                window_scale_percent: 100,
                code_font_family,
                reduced_motion,
            },
            now_ms: self.snapshot_now_ms,
            workspace_id: self.workspace_id.clone(),
            all_projects_scope: self.all_projects_scope,
            readiness: self.readiness.clone(),
            capabilities: self.capabilities.clone(),
            repo: self.repo.clone(),
            conventions: self.conventions.clone(),
            active_tab: self.active_tab,
            state_filter: self.state_filter.clone(),
            quick_filter: self.quick_filter,
            search_query: self.search_query.clone(),
            loading: self.loading,
            loading_more: self.loading_more,
            busy_action: self.busy_action,
            error_message: self.error_message.clone(),
            notice_message: self.notice_message.clone(),
            prs: self.prs.clone(),
            pr_next_cursor: self.pr_next_cursor.clone(),
            selected_pr_number: self.selected_pr_number,
            selected_pr_detail: self.selected_pr_detail.clone(),
            selected_pr_diff: self.selected_pr_diff.clone(),
            selected_pr_drafts: self.selected_pr_drafts.clone(),
            pr_sub_tab: self.pr_sub_tab,
            active_preview: self.active_preview.clone(),
            issues: self.issues.clone(),
            issue_next_cursor: self.issue_next_cursor.clone(),
            selected_issue_number: self.selected_issue_number,
            selected_issue_detail: self.selected_issue_detail.clone(),
            ci_runs: self.ci_runs.clone(),
            selected_ci_run_id: self.selected_ci_run_id,
            selected_log_tail: self.selected_log_tail.clone(),
            releases: self.releases.clone(),
            selected_release_tag: self.selected_release_tag.clone(),
            project_boards: self.project_boards.clone(),
            selected_board_id: self.selected_board_id.clone(),
            create_mode: self.create_mode,
            pending_merge: self.pending_merge.clone(),
            pending_fork_preview: self.pending_fork_preview.clone(),
        }
    }

    fn handle_nsh_command(&mut self, cmd: ForgeHubCommand, cx: &mut Context<Self>) {
        match cmd {
            ForgeHubCommand::Refresh => self.refresh(cx),
            ForgeHubCommand::SetAllProjectsScope(all) => self.toggle_all_projects_scope(all, cx),
            ForgeHubCommand::SelectTab(tab) => self.select_tab(tab, cx),
            ForgeHubCommand::SelectStateFilter(state) => self.select_filter(&state, cx),
            ForgeHubCommand::ToggleQuickFilter(filter) => self.toggle_quick_filter(filter, cx),
            ForgeHubCommand::ApplySearch(query) => {
                self.search_query = query.trim().to_string();
                self.refresh_all(None, cx);
            }
            ForgeHubCommand::ClearSearch => {
                if !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.refresh_all(None, cx);
                }
            }
            ForgeHubCommand::LoadMore => self.load_more_items(cx),

            ForgeHubCommand::SelectPr(num) => self.select_pr(num, cx),
            ForgeHubCommand::SelectPrSubTab(tab) => {
                self.pr_sub_tab = tab;
                cx.notify();
            }
            ForgeHubCommand::ToggleFileViewed {
                file_path,
                currently_viewed,
            } => self.toggle_file_viewed(file_path, currently_viewed, cx),
            ForgeHubCommand::AddReviewDraft {
                file_path,
                line_number,
                side,
                body,
            } => self.add_local_review_draft(file_path, line_number, side, body, cx),
            ForgeHubCommand::DeleteReviewDraft(draft_id) => {
                self.delete_local_review_draft(draft_id, cx);
            }
            ForgeHubCommand::SubmitPrReview { event, body } => {
                self.submit_pr_review(event, body, cx);
            }
            ForgeHubCommand::OpenMergeModal => {
                if let Some(detail) = self.selected_pr_detail.as_ref() {
                    self.pending_merge = Some(PendingMergeConfirmation {
                        repo: detail.summary.repo.clone(),
                        pr_number: detail.summary.number,
                        head_sha: detail.summary.head_sha.clone(),
                        title: detail.summary.title.clone(),
                        method: MergeMethod::Squash,
                        delete_branch: true,
                    });
                    cx.notify();
                }
            }
            ForgeHubCommand::CancelMergeModal => {
                self.pending_merge = None;
                cx.notify();
            }
            ForgeHubCommand::SetMergeMethod(method) => {
                if let Some(m) = self.pending_merge.as_mut() {
                    m.method = method;
                    cx.notify();
                }
            }
            ForgeHubCommand::SetMergeDeleteBranch(delete_branch) => {
                if let Some(m) = self.pending_merge.as_mut() {
                    m.delete_branch = delete_branch;
                    cx.notify();
                }
            }
            ForgeHubCommand::ConfirmMergePr => self.confirm_merge_pr(cx),
            ForgeHubCommand::CloseSelectedPr => self.close_selected_pr(cx),
            ForgeHubCommand::StartPrPreview {
                confirmed_external_fork,
            } => self.start_pr_preview(confirmed_external_fork, cx),
            ForgeHubCommand::CancelForkPreviewModal => {
                self.pending_fork_preview = None;
                cx.notify();
            }
            ForgeHubCommand::TeardownPrPreview => self.teardown_pr_preview(cx),

            ForgeHubCommand::SelectIssue(num) => self.select_issue(num, cx),
            ForgeHubCommand::SubmitIssueComment { body } => self.submit_issue_comment(body, cx),
            ForgeHubCommand::WorkOnSelectedIssue => self.work_on_selected_issue(cx),
            ForgeHubCommand::DispatchSelectedIssueToBot => self.dispatch_selected_issue_to_bot(cx),

            ForgeHubCommand::SelectCiRun(run_id) => {
                self.selected_ci_run_id = Some(run_id);
                if self
                    .selected_log_tail
                    .as_ref()
                    .is_some_and(|t| t.run_id != run_id)
                {
                    self.selected_log_tail = None;
                }
                cx.notify();
            }
            ForgeHubCommand::LoadFailedCiLog {
                run_id,
                repo,
                send_to_agent,
            } => {
                self.selected_ci_run_id = Some(run_id);
                self.load_failed_ci_log(run_id, repo, send_to_agent, cx);
            }
            ForgeHubCommand::RerunCiRun { run_id, repo } => self.rerun_ci_run(run_id, repo, cx),

            ForgeHubCommand::SelectRelease(tag) => {
                self.selected_release_tag = Some(tag);
                cx.notify();
            }
            ForgeHubCommand::SelectProjectBoard(board_id) => {
                self.selected_board_id = Some(board_id);
                cx.notify();
            }
            ForgeHubCommand::WorkOnBoardIssue {
                issue_number,
                title,
            } => {
                if let Some(ws_id) = self.workspace_id.clone() {
                    cx.emit(ForgeHubEvent::StartSessionWithPrompt {
                        workspace_id: ws_id,
                        prompt: format!("Work on issue #{issue_number}: {title}"),
                    });
                }
            }
            ForgeHubCommand::DispatchBoardIssueToBot { issue_number } => {
                self.dispatch_board_issue_to_bot(issue_number, cx);
            }

            ForgeHubCommand::OpenCreateModal(mode) => {
                self.create_mode = mode;
                self.error_message = None;
                cx.notify();
            }
            ForgeHubCommand::CloseCreateModal => {
                self.create_mode = CreateComposerMode::None;
                cx.notify();
            }
            ForgeHubCommand::SubmitCreate { title, body, draft } => {
                self.submit_create_composer(title, body, draft, cx);
            }

            ForgeHubCommand::CopyText { text, toast } => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.notice_message = Some(toast.clone());
                cx.emit(ForgeHubEvent::StatusToast {
                    message: toast,
                    is_error: false,
                });
                cx.notify();
            }
            ForgeHubCommand::OpenExternalUrl(url) => {
                cx.emit(ForgeHubEvent::OpenExternalUrl { url });
            }
            ForgeHubCommand::InsertComposerSnippet(text) => {
                cx.emit(ForgeHubEvent::InsertComposerSnippet { text });
            }
            ForgeHubCommand::DismissBanner => {
                self.error_message = None;
                self.notice_message = None;
                cx.notify();
            }
        }
    }

    // -----------------------------------------------------------------------
    // Backend Actions
    // -----------------------------------------------------------------------

    fn toggle_all_projects_scope(&mut self, all_projects: bool, cx: &mut Context<Self>) {
        if self.all_projects_scope == all_projects {
            return;
        }
        self.all_projects_scope = all_projects;
        self.pr_next_cursor = None;
        self.issue_next_cursor = None;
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

    fn toggle_quick_filter(&mut self, filter: PrQuickFilter, cx: &mut Context<Self>) {
        self.quick_filter = if self.quick_filter == Some(filter) {
            None
        } else {
            Some(filter)
        };
        self.refresh_all(None, cx);
    }

    fn load_more_items(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.loading_more || self.all_projects_scope {
            return;
        }
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let active_tab = self.active_tab;
        let state_filter = self.state_filter.clone();
        let quick_filter = self.quick_filter;
        let search = {
            let trimmed = self.search_query.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        };
        let active_login = self.readiness.as_ref().and_then(|r| r.active_login.clone());
        let cursor = match active_tab {
            RepoHubTab::ChangeRequests => self.pr_next_cursor.clone(),
            RepoHubTab::Issues => self.issue_next_cursor.clone(),
            _ => None,
        };
        let Some(cursor) = cursor else {
            return;
        };

        self.loading_more = true;
        cx.notify();
        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            match active_tab {
                RepoHubTab::ChangeRequests => {
                    let author = if quick_filter == Some(PrQuickFilter::Mine) {
                        active_login
                    } else {
                        None
                    };
                    let review_requested = quick_filter == Some(PrQuickFilter::ReviewRequested);
                    let draft_only = quick_filter == Some(PrQuickFilter::Draft);
                    let page = backend
                        .forge()
                        .list_change_requests(ChangeRequestListQuery {
                            workspace_id: Some(ws_id),
                            repo: Some(repo),
                            state: Some(state_filter),
                            author,
                            review_requested,
                            search,
                            limit: 30,
                            cursor: Some(cursor),
                        })
                        .await
                        .map_err(|err| err.message)?;
                    let mut items = page.items;
                    if draft_only {
                        items.retain(|p| p.state == ChangeRequestState::Draft);
                    }
                    Ok((Some((items, page.next_cursor)), None))
                }
                RepoHubTab::Issues => {
                    let page = backend
                        .forge()
                        .list_issues(IssueListQuery {
                            workspace_id: Some(ws_id),
                            repo: Some(repo),
                            state: Some(state_filter),
                            assignee: None,
                            label: None,
                            search,
                            limit: 30,
                            cursor: Some(cursor),
                        })
                        .await
                        .map_err(|err| err.message)?;
                    Ok((None, Some((page.items, page.next_cursor))))
                }
                _ => Ok((None, None)),
            }
        });

        self._load_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.loading_more = false;
                view.snapshot_now_ms = unix_timestamp_ms();
                match outcome {
                    Ok(Ok((Some((more_prs, next)), _))) => {
                        for pr in more_prs {
                            if !view.prs.iter().any(|existing| {
                                existing.repo.repo_key() == pr.repo.repo_key()
                                    && existing.number == pr.number
                            }) {
                                view.prs.push(pr);
                            }
                        }
                        view.pr_next_cursor = next;
                    }
                    Ok(Ok((_, Some((more_issues, next))))) => {
                        for issue in more_issues {
                            if !view.issues.iter().any(|existing| {
                                existing.repo.repo_key() == issue.repo.repo_key()
                                    && existing.number == issue.number
                            }) {
                                view.issues.push(issue);
                            }
                        }
                        view.issue_next_cursor = next;
                    }
                    Ok(Ok((None, None))) => {}
                    Ok(Err(message)) => view.error_message = Some(message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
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
                view.snapshot_now_ms = unix_timestamp_ms();
                match outcome {
                    Ok(Ok((detail, diff, drafts))) => {
                        if view.selected_pr_number == Some(pr_number) {
                            view.selected_pr_detail = Some(detail);
                            view.selected_pr_diff = diff;
                            view.selected_pr_drafts = drafts;
                        }
                    }
                    Ok(Err(message)) => view.error_message = Some(message),
                    Err(err) => view.error_message = Some(err.to_string()),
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
                view.snapshot_now_ms = unix_timestamp_ms();
                match outcome {
                    Ok(Ok(detail)) => {
                        if view.selected_issue_number == Some(issue_number) {
                            view.selected_issue_detail = Some(detail);
                        }
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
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
        line_number: Option<u32>,
        side: Option<String>,
        body: String,
        cx: &mut Context<Self>,
    ) {
        if body.trim().is_empty() {
            return;
        }
        let Some(detail) = self.selected_pr_detail.as_ref() else {
            return;
        };
        let repo_key = detail.summary.repo.repo_key();
        let pr_number = detail.summary.number;
        let head_sha = detail.summary.head_sha.clone();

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

    fn submit_pr_review(&mut self, event: ReviewEvent, body: String, cx: &mut Context<Self>) {
        let Some(detail) = self.selected_pr_detail.as_ref() else {
            return;
        };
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
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn confirm_merge_pr(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = self.pending_merge.clone() else {
            return;
        };
        let input = MergeChangeRequestInput {
            repo: confirm.repo,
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
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn close_selected_pr(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self.selected_pr_detail.as_ref() else {
            return;
        };
        let input = CloseChangeRequestInput {
            repo: detail.summary.repo.clone(),
            pr_number: detail.summary.number,
            comment: None,
        };
        let key = format!(
            "close:{}:{}:{}",
            input.repo.repo_key(),
            input.pr_number,
            unix_timestamp_ms()
        );
        self.busy_action = true;
        self.pending_merge = None;
        cx.notify();

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().close_change_request(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.notice_message = Some(
                            locale::text("Pull request closed", "PR 已关闭", "PR 已關閉")
                                .to_string(),
                        );
                        view.refresh_all(None, cx);
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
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
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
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
            worktree_path: preview.worktree_path,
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

    fn submit_issue_comment(&mut self, body: String, cx: &mut Context<Self>) {
        let Some(detail) = self.selected_issue_detail.as_ref() else {
            return;
        };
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
        self.dispatch_issue_to_bot_inner(
            ws_id,
            detail.summary.repo.clone(),
            detail.summary.number,
            cx,
        );
    }

    fn dispatch_board_issue_to_bot(&mut self, issue_number: u64, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        let Some(repo) = self.repo.clone() else {
            return;
        };
        self.dispatch_issue_to_bot_inner(ws_id, repo, issue_number, cx);
    }

    fn dispatch_issue_to_bot_inner(
        &mut self,
        workspace_id: WorkspaceId,
        repo: ForgeRepoRef,
        issue_number: u64,
        cx: &mut Context<Self>,
    ) {
        let input = DispatchIssueToBotInput {
            workspace_id,
            repo,
            issue_number,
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

    fn load_failed_ci_log(
        &mut self,
        run_id: u64,
        repo_override: Option<ForgeRepoRef>,
        send_to_agent: bool,
        cx: &mut Context<Self>,
    ) {
        let ws_id = self.workspace_id.clone();
        let ws_id_for_runner = ws_id.clone();
        let pr_summary = self.selected_pr_detail.as_ref().map(|d| d.summary.clone());
        let repo = repo_override
            .or_else(|| pr_summary.as_ref().map(|pr| pr.repo.clone()))
            .or_else(|| self.repo.clone());
        let backend = self.backend.clone();
        self.busy_action = true;
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .forge()
                .get_failed_log_tail(ws_id_for_runner, repo, run_id, 262_144)
                .await
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(tail)) => {
                        if send_to_agent && let Some(ws) = ws_id {
                            let prompt = if let Some(pr) = pr_summary {
                                build_fix_ci_prompt(&pr, &tail)
                            } else {
                                format!(
                                    "Fix failed CI run #{} based on the redacted log tail below:\n\n```\n{}\n```",
                                    tail.run_id, tail.content
                                )
                            };
                            cx.emit(ForgeHubEvent::StartSessionWithPrompt {
                                workspace_id: ws,
                                prompt,
                            });
                        }
                        view.selected_log_tail = Some(tail);
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn rerun_ci_run(
        &mut self,
        run_id: u64,
        repo_override: Option<ForgeRepoRef>,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = repo_override
            .or_else(|| {
                self.selected_pr_detail
                    .as_ref()
                    .map(|d| d.summary.repo.clone())
            })
            .or_else(|| self.repo.clone())
        else {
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

    fn submit_create_composer(
        &mut self,
        title: String,
        body: String,
        draft: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let title = title.trim().to_string();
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
                                view.active_tab = RepoHubTab::ChangeRequests;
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
                                view.active_tab = RepoHubTab::Issues;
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
    }
}

impl Render for ForgeHubView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_nsh_host(window, cx);
        let nsh_view = self
            .nsh_host
            .as_ref()
            .expect("forge nsh_host initialized")
            .nsh_view
            .clone();

        div()
            .id("forge-hub-view")
            .track_focus(&self.focus_handle)
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(nsh_view)
    }
}

// ---------------------------------------------------------------------------
// Theme, Locale & NSH Bridge Helpers
// ---------------------------------------------------------------------------

fn forge_locale_to_nsh_locale(locale: ForgeHubLocale) -> Option<nsh_core::platform::Locale> {
    let tag = match locale {
        ForgeHubLocale::En => "en-US",
        ForgeHubLocale::ZhCn => "zh-CN",
        ForgeHubLocale::ZhTw => "zh-TW",
        ForgeHubLocale::Ja => "ja-JP",
        ForgeHubLocale::Ko => "ko-KR",
        ForgeHubLocale::De => "de-DE",
        ForgeHubLocale::Fr => "fr-FR",
        ForgeHubLocale::Es => "es-ES",
        ForgeHubLocale::PtBr => "pt-BR",
        ForgeHubLocale::Ru => "ru-RU",
    };
    nsh_core::platform::Locale::parse(tag)
}

fn hsla_to_theme_rgba(color: gpui::Hsla) -> ThemeRgba {
    let rgba: gpui::Rgba = color.into();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (rgba.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    ThemeRgba((r << 24) | (g << 16) | (b << 8) | a)
}

fn hsla_to_css_hex(color: gpui::Hsla) -> String {
    let rgba: gpui::Rgba = color.into();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    let a = (rgba.a.clamp(0.0, 1.0) * 255.0).round() as u8;
    if a >= 254 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

fn build_forge_theme_palette<T>(cx: &Context<T>) -> ForgeHubThemePalette {
    let t = cx.theme();
    let is_dark = t.is_dark();
    let card_surface = crate::theme::semantic_color("card", is_dark);
    let composer_surface = crate::theme::semantic_color("composer-surface", is_dark);
    let input_bg = if is_dark {
        crate::motion::mix(
            composer_surface,
            crate::theme::semantic_color("foreground", is_dark),
            0.055,
        )
    } else {
        composer_surface
    };

    ForgeHubThemePalette {
        dark: is_dark,
        sidebar_bg: hsla_to_theme_rgba(t.sidebar),
        canvas_bg: hsla_to_theme_rgba(t.background),
        surface_card: hsla_to_theme_rgba(card_surface),
        surface_elevated: hsla_to_theme_rgba(t.popover),
        surface_subtle: hsla_to_theme_rgba(t.muted.opacity(if is_dark { 0.45 } else { 0.55 })),
        surface_hover: hsla_to_theme_rgba(crate::theme::hover_wash(is_dark)),
        surface_active: hsla_to_theme_rgba(crate::theme::active_wash(is_dark)),
        pill_track: hsla_to_theme_rgba(crate::theme::tab_strip_plate(t)),
        input_bg: hsla_to_theme_rgba(input_bg),
        border: hsla_to_theme_rgba(t.border),
        border_subtle: hsla_to_theme_rgba(t.border.opacity(0.60)),
        border_strong: hsla_to_theme_rgba(t.foreground.opacity(if is_dark { 0.24 } else { 0.22 })),
        fg: hsla_to_theme_rgba(t.foreground),
        fg_secondary: hsla_to_theme_rgba(t.secondary_foreground),
        fg_muted: hsla_to_theme_rgba(t.muted_foreground),
        primary: hsla_to_theme_rgba(t.primary),
        primary_hover: hsla_to_theme_rgba(t.primary_hover),
        primary_fg: hsla_to_theme_rgba(t.primary_foreground),
        info: hsla_to_theme_rgba(t.info),
        success: hsla_to_theme_rgba(t.success),
        warning: hsla_to_theme_rgba(t.warning),
        danger: hsla_to_theme_rgba(t.danger),
        danger_fg: hsla_to_theme_rgba(t.danger_foreground),
        merged: hsla_to_theme_rgba(t.primary),
        scrim: ThemeRgba(if is_dark { 0x00000099 } else { 0x00000059 }),
    }
}

fn build_forge_nsh_theme_overrides_json<T>(
    appearance: &ForgeHubAppearance,
    cx: &Context<T>,
) -> String {
    let t = cx.theme();
    let is_dark = t.is_dark();
    let mut theme = serde_json::Map::new();
    theme.insert(
        "background".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.background)),
    );
    theme.insert(
        "foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.foreground)),
    );
    theme.insert(
        "card".to_string(),
        serde_json::Value::String(hsla_to_css_hex(crate::theme::semantic_color(
            "card", is_dark,
        ))),
    );
    theme.insert(
        "card-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.foreground)),
    );
    theme.insert(
        "popover".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.popover)),
    );
    theme.insert(
        "popover-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.popover_foreground)),
    );
    theme.insert(
        "primary".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.primary)),
    );
    theme.insert(
        "primary-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.primary_foreground)),
    );
    theme.insert(
        "secondary".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.secondary)),
    );
    theme.insert(
        "secondary-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.secondary_foreground)),
    );
    theme.insert(
        "muted".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.muted)),
    );
    theme.insert(
        "muted-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.muted_foreground)),
    );
    theme.insert(
        "accent".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.accent)),
    );
    theme.insert(
        "accent-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.accent_foreground)),
    );
    theme.insert(
        "destructive".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.danger)),
    );
    theme.insert(
        "destructive-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.danger_foreground)),
    );
    theme.insert(
        "border".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.border)),
    );
    theme.insert(
        "input".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.input)),
    );
    theme.insert(
        "ring".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.ring)),
    );

    let sans = t.font_family.as_ref().trim();
    if !sans.is_empty() && !sans.eq_ignore_ascii_case(".SystemUIFont") {
        theme.insert(
            "font-sans".to_string(),
            serde_json::Value::String(sans.to_string()),
        );
    }
    if let Some(mono) = appearance.code_font_family.as_deref()
        && !mono.trim().is_empty()
    {
        theme.insert(
            "font-mono".to_string(),
            serde_json::Value::String(mono.trim().to_string()),
        );
    }

    serde_json::json!({
        "cssVars": {
            "theme": theme,
        }
    })
    .to_string()
}

// ---------------------------------------------------------------------------
// Shared Compact Branch PR/CI Card (RightRailMode::Git)
// ---------------------------------------------------------------------------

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
    let is_dark = cx.theme().is_dark();

    v_flex()
        .id("git-rail-branch-forge-card")
        .mx_3()
        .my_2()
        .p_2p5()
        .gap_1p5()
        .rounded(px(9.0))
        .bg(crate::theme::module_surface(is_dark))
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
                        .py(px(1.5))
                        .rounded(px(999.0))
                        .flex_none()
                        .bg(badge_color.opacity(if is_dark { 0.16 } else { 0.12 }))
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
                .gap_1p5()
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
