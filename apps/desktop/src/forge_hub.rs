//! Desktop Repo Hub (`仓库中心`) Native Shell (`nsh`) host and shared compact
//! 5-state Branch PR/CI card renderer for `RightRailMode::Git`.
//!
//! Mounts [`vibex_forge_ui::ForgeHubRoot`] inside `apps/desktop` via
//! `nsh_platform_gpui::AppView`, pushing immutable [`ForgeHubSnapshot`] updates
//! over a typed [`ForgeHubBridge`] and executing [`ForgeHubCommand`] actions
//! against [`BackendFacade`]. All legacy GPUI Kit Repo Hub page views have been
//! removed.

use std::collections::HashMap;
use std::sync::Arc;

use futures_util::{StreamExt as _, future};
use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Task, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use vibex_backend::{BackendFacade, DisconnectedBackend, MutationRequest, WorkspaceSummary};
use vibex_core::{
    AddProjectDraftIssueInput, AutomationRuleMode, BindRepoStewardInput, BotId, BotTemplateId,
    BranchForgeLifecycle, BranchForgeStatus, CancelCiRunInput, ChangeRequestDetail,
    ChangeRequestListQuery, ChangeRequestState, ChangeRequestSummary, CheckRollupState,
    CiRunListQuery, CiTriageOutcome, CloseChangeRequestInput, CreateBotRequest,
    CreateChangeRequestInput, CreateIssueInput, CreateReleaseDraftInput, DispatchIssueToBotInput,
    DispatchWorkflowInput, DraftChangeRequestInput, ForgeAutomationRun, ForgeCapabilities,
    ForgeCiJob, ForgeDiffFile, ForgeEntityKind, ForgeGitHubAppProfile, ForgeIssueDetail,
    ForgeIssueSummary, ForgeProjectBoard, ForgeReadiness, ForgeReleaseDetail, ForgeReleaseSummary,
    ForgeRepoConventions, ForgeRepoRef, ForgeReviewDraft, ForgeStewardWorkflow,
    ForgeWorkflowDefinition, ForgeWorkflowRun, GitBranchCheckoutRequest, GitBranchCreateRequest,
    GitBranchDeleteRequest, GitBranchRenameRequest, GitBranchSummary, GitCommitDetail,
    GitCommitDetailRequest, GitCommitSummary, GitHistoryRequest, GitRemoteActionKind,
    GitRemoteActionRequest, GitRemoteSummary, IssueListQuery, MergeChangeRequestInput,
    MergeCleanupStatus, MergeMethod, PostCommentInput, PreviewPrInput, PreviewPrOutcome,
    RedactedLogTail, ReplyReviewThreadInput, RepoAutomationPolicy, RepoStewardBinding,
    RerunCiInput, ReviewEvent, ReviewStrictness, RunAiPrReviewInput,
    SaveForgeGitHubAppProfileInput, SetIssueStateInput, SetReviewThreadResolvedInput,
    StewardAuthIdentity, SubmitReviewInput, TeardownPrPreviewInput, TriageCiRunInput,
    UpdateForgeEntityInput, UpdateProjectItemStatusInput, VibexSessionId, WorkspaceId,
    WorkspaceMode, unix_timestamp_ms,
};
use vibex_desktop_model::{
    RepoHubActiveTab, RepoHubCiStatusFilter, RepoHubPrQuickFilter, RepoHubPrSubTab,
    RepoHubStewardActivityFilter, RepoHubUiState,
};
use vibex_forge_ui::{
    CiStatusFilter, CreateComposerMode, DEFAULT_LIST_PANE_WIDTH, ForgeHubAppearance,
    ForgeHubBridge, ForgeHubCommand, ForgeHubLocale, ForgeHubRoot, ForgeHubSnapshot,
    ForgeHubThemePalette, ForgeHubWorkspaceOption, ForgeStewardBotOption, MAX_LIST_PANE_WIDTH,
    MIN_LIST_PANE_WIDTH, PendingForkPreviewConfirmation, PendingMergeConfirmation, PrQuickFilter,
    PrSubTab, PtrEqArc, ThemeRgba,
};
use vibex_ui::{
    BranchForgeCardAction, BranchForgeCardModel, ForgeStatusTone, RepoHubTab,
    StewardActivityFilter, StewardPendingOffer, build_address_review_prompt, build_fix_ci_prompt,
    build_resolve_conflicts_prompt, build_work_on_issue_prompt,
    extract_repo_steward_pending_offers, find_repo_steward_binding, project_branch_forge_card,
    repo_hub_title, select_canonical_project_workspaces,
};

use crate::locale;

const WORKSPACE_META_TTL_MS: i64 = 180_000;
const LIST_FRESH_TTL_MS: i64 = 45_000;
const LIST_SWR_TTL_MS: i64 = 300_000;
const DETAIL_FRESH_TTL_MS: i64 = 30_000;
const MAX_CACHED_LISTS: usize = 64;
const MAX_CACHED_DETAILS: usize = 48;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ListCacheKey {
    workspace_id: WorkspaceId,
    all_projects_scope: bool,
    tab: RepoHubTab,
    state_filter: String,
    quick_filter: Option<PrQuickFilter>,
    search_query: String,
}

#[derive(Clone)]
enum CachedListPayload {
    ChangeRequests {
        items: PtrEqArc<Vec<ChangeRequestSummary>>,
        next_cursor: Option<String>,
    },
    Issues {
        items: PtrEqArc<Vec<ForgeIssueSummary>>,
        next_cursor: Option<String>,
    },
    CiRuns {
        items: PtrEqArc<Vec<ForgeWorkflowRun>>,
    },
    Releases {
        items: PtrEqArc<Vec<ForgeReleaseSummary>>,
    },
    Projects {
        items: PtrEqArc<Vec<ForgeProjectBoard>>,
    },
}

#[derive(Clone)]
struct CachedListEntry {
    payload: CachedListPayload,
    error_message: Option<String>,
    fetched_at_ms: i64,
}

#[derive(Clone)]
struct CachedWorkspaceMeta {
    readiness: Option<ForgeReadiness>,
    capabilities: ForgeCapabilities,
    repo: Option<ForgeRepoRef>,
    conventions: Option<ForgeRepoConventions>,
    fetched_at_ms: i64,
}

#[derive(Clone)]
struct CachedPrDetail {
    detail: PtrEqArc<ChangeRequestDetail>,
    drafts: PtrEqArc<Vec<ForgeReviewDraft>>,
    fetched_at_ms: i64,
}

#[derive(Clone)]
struct CachedIssueDetail {
    detail: PtrEqArc<ForgeIssueDetail>,
    fetched_at_ms: i64,
}

#[derive(Clone)]
struct CachedCiJobs {
    jobs: PtrEqArc<Vec<ForgeCiJob>>,
    fetched_at_ms: i64,
}

#[derive(Clone)]
struct CachedReleaseDetail {
    detail: PtrEqArc<ForgeReleaseDetail>,
    fetched_at_ms: i64,
}

/// Events emitted by [`ForgeHubView`] back to `AppView` for cross-surface orchestration.
#[derive(Debug, Clone)]
pub(crate) enum ForgeHubEvent {
    StartSessionWithPrompt {
        workspace_id: WorkspaceId,
        prompt: String,
    },
    OpenSession {
        session_id: VibexSessionId,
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
    StateChanged {
        workspace_id: Option<WorkspaceId>,
        state: RepoHubUiState,
    },
    RequestOpenProjectFolder,
}

fn repo_hub_active_tab_from_tab(tab: RepoHubTab) -> RepoHubActiveTab {
    match tab {
        RepoHubTab::ChangeRequests => RepoHubActiveTab::ChangeRequests,
        RepoHubTab::Issues => RepoHubActiveTab::Issues,
        RepoHubTab::CiRuns => RepoHubActiveTab::CiRuns,
        RepoHubTab::Releases => RepoHubActiveTab::Releases,
        RepoHubTab::Projects => RepoHubActiveTab::Projects,
        RepoHubTab::Branches => RepoHubActiveTab::Branches,
        RepoHubTab::Automation => RepoHubActiveTab::Automation,
    }
}

fn repo_hub_tab_from_active(tab: RepoHubActiveTab) -> RepoHubTab {
    match tab {
        RepoHubActiveTab::ChangeRequests => RepoHubTab::ChangeRequests,
        RepoHubActiveTab::Issues => RepoHubTab::Issues,
        RepoHubActiveTab::CiRuns => RepoHubTab::CiRuns,
        RepoHubActiveTab::Releases => RepoHubTab::Releases,
        RepoHubActiveTab::Projects => RepoHubTab::Projects,
        RepoHubActiveTab::Branches => RepoHubTab::Branches,
        RepoHubActiveTab::Automation => RepoHubTab::Automation,
    }
}

fn repo_hub_quick_filter_from_ui(filter: PrQuickFilter) -> RepoHubPrQuickFilter {
    match filter {
        PrQuickFilter::Mine => RepoHubPrQuickFilter::Mine,
        PrQuickFilter::ReviewRequested => RepoHubPrQuickFilter::ReviewRequested,
        PrQuickFilter::Draft => RepoHubPrQuickFilter::Draft,
    }
}

fn pr_quick_filter_from_model(filter: RepoHubPrQuickFilter) -> PrQuickFilter {
    match filter {
        RepoHubPrQuickFilter::Mine => PrQuickFilter::Mine,
        RepoHubPrQuickFilter::ReviewRequested => PrQuickFilter::ReviewRequested,
        RepoHubPrQuickFilter::Draft => PrQuickFilter::Draft,
    }
}

fn repo_hub_pr_sub_tab_from_ui(tab: PrSubTab) -> RepoHubPrSubTab {
    match tab {
        PrSubTab::Overview => RepoHubPrSubTab::Overview,
        PrSubTab::Checks => RepoHubPrSubTab::Checks,
        PrSubTab::Files => RepoHubPrSubTab::Files,
    }
}

fn pr_sub_tab_from_model(tab: RepoHubPrSubTab) -> PrSubTab {
    match tab {
        RepoHubPrSubTab::Overview => PrSubTab::Overview,
        RepoHubPrSubTab::Checks => PrSubTab::Checks,
        RepoHubPrSubTab::Files => PrSubTab::Files,
    }
}

fn repo_hub_ci_status_from_ui(status: CiStatusFilter) -> RepoHubCiStatusFilter {
    match status {
        CiStatusFilter::All => RepoHubCiStatusFilter::All,
        CiStatusFilter::Failing => RepoHubCiStatusFilter::Failing,
        CiStatusFilter::Passing => RepoHubCiStatusFilter::Passing,
        CiStatusFilter::Running => RepoHubCiStatusFilter::Running,
    }
}

fn ci_status_from_model(status: RepoHubCiStatusFilter) -> CiStatusFilter {
    match status {
        RepoHubCiStatusFilter::All => CiStatusFilter::All,
        RepoHubCiStatusFilter::Failing => CiStatusFilter::Failing,
        RepoHubCiStatusFilter::Passing => CiStatusFilter::Passing,
        RepoHubCiStatusFilter::Running => CiStatusFilter::Running,
    }
}

fn repo_hub_steward_filter_from_ui(filter: StewardActivityFilter) -> RepoHubStewardActivityFilter {
    match filter {
        StewardActivityFilter::All => RepoHubStewardActivityFilter::All,
        StewardActivityFilter::WaitingApproval => RepoHubStewardActivityFilter::WaitingApproval,
        StewardActivityFilter::Failed => RepoHubStewardActivityFilter::Failed,
        StewardActivityFilter::Done => RepoHubStewardActivityFilter::Done,
    }
}

fn steward_filter_from_model(filter: RepoHubStewardActivityFilter) -> StewardActivityFilter {
    match filter {
        RepoHubStewardActivityFilter::All => StewardActivityFilter::All,
        RepoHubStewardActivityFilter::WaitingApproval => StewardActivityFilter::WaitingApproval,
        RepoHubStewardActivityFilter::Failed => StewardActivityFilter::Failed,
        RepoHubStewardActivityFilter::Done => StewardActivityFilter::Done,
    }
}

fn normalize_state_filter_for_tab(tab: RepoHubTab, state: &str) -> String {
    match state {
        "open" | "closed" | "all" => state.to_string(),
        "merged" if tab != RepoHubTab::Issues => "merged".to_string(),
        _ => "open".to_string(),
    }
}

struct ForgeNshHostState {
    nsh_view: Entity<nsh_platform_gpui::AppView>,
    bridge: Arc<ForgeHubBridge>,
    _command_task: Task<()>,
    last_dark: bool,
    last_theme_overrides: Option<String>,
    last_theme_overrides_key: Option<crate::nsh_host::NshThemeOverridesKey>,
    last_ui_scale: f32,
    last_font_scale: f32,
    last_nsh_locale: Option<nsh_core::platform::Locale>,
    last_font_table_generation: u64,
    last_theme_font_family: SharedString,
    last_theme_mono_font_family: SharedString,
    text_system_font_count: usize,
    last_snapshot: Option<Arc<ForgeHubSnapshot>>,
    revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingFallbackTarget {
    Pr {
        focus_pr_number: Option<u64>,
        open_create_pr: bool,
    },
    Issue(u64),
    CiRun(u64),
}

pub(crate) struct ForgeHubView {
    focus_handle: FocusHandle,
    backend: Arc<BackendFacade>,
    workspace_id: Option<WorkspaceId>,
    available_workspaces: PtrEqArc<Vec<ForgeHubWorkspaceOption>>,
    /// Maps every eligible workspace ID (including worktree workspaces) to its
    /// project's canonical entry ID in `available_workspaces`.
    workspace_canonical_map: HashMap<WorkspaceId, WorkspaceId>,
    pending_workspace_fallback: bool,
    pending_fallback_target: Option<PendingFallbackTarget>,
    all_projects_scope: bool,
    readiness: Option<ForgeReadiness>,
    capabilities: ForgeCapabilities,
    repo: Option<ForgeRepoRef>,
    conventions: ForgeRepoConventions,

    default_tab: RepoHubTab,
    tab_explicitly_chosen: bool,
    active_tab: RepoHubTab,
    state_filter: String,
    quick_filter: Option<PrQuickFilter>,
    search_query: String,
    loading: bool,
    refreshing: bool,
    loading_more: bool,
    detail_loading: bool,
    detail_refreshing: bool,
    diff_loading: bool,
    jobs_loading: bool,
    release_detail_loading: bool,
    log_loading: bool,
    busy_action: bool,
    error_message: Option<String>,
    notice_message: Option<String>,
    snapshot_now_ms: i64,

    prs: PtrEqArc<Vec<ChangeRequestSummary>>,
    pr_next_cursor: Option<String>,
    selected_pr_number: Option<u64>,
    selected_pr_detail: Option<PtrEqArc<ChangeRequestDetail>>,
    selected_pr_diff: PtrEqArc<Vec<ForgeDiffFile>>,
    selected_pr_drafts: PtrEqArc<Vec<ForgeReviewDraft>>,
    pr_sub_tab: PrSubTab,
    active_preview: Option<PreviewPrOutcome>,

    issues: PtrEqArc<Vec<ForgeIssueSummary>>,
    issue_next_cursor: Option<String>,
    selected_issue_number: Option<u64>,
    selected_issue_detail: Option<PtrEqArc<ForgeIssueDetail>>,

    ci_runs: PtrEqArc<Vec<ForgeWorkflowRun>>,
    ci_workflows: PtrEqArc<Vec<ForgeWorkflowDefinition>>,
    selected_ci_run_id: Option<u64>,
    ci_status_filter: CiStatusFilter,
    ci_workflow_filter: Option<String>,
    selected_ci_jobs: PtrEqArc<Vec<ForgeCiJob>>,
    selected_log_tail: Option<PtrEqArc<RedactedLogTail>>,
    ci_triage_running: bool,
    selected_ci_triage: Option<PtrEqArc<CiTriageOutcome>>,
    dispatch_workflow_open: bool,

    releases: PtrEqArc<Vec<ForgeReleaseSummary>>,
    selected_release_tag: Option<String>,
    selected_release_detail: Option<PtrEqArc<ForgeReleaseDetail>>,
    create_release_draft_open: bool,

    project_boards: PtrEqArc<Vec<ForgeProjectBoard>>,
    selected_board_id: Option<String>,

    is_git_repo: bool,
    git_branches: PtrEqArc<Vec<GitBranchSummary>>,
    git_remotes: PtrEqArc<Vec<GitRemoteSummary>>,
    git_history: PtrEqArc<Vec<GitCommitSummary>>,
    git_history_has_more: bool,
    git_history_all_branches: bool,
    git_history_branch_filter: Option<String>,
    git_history_search: String,
    git_loading: bool,
    git_mutating: bool,
    selected_commit_hash: Option<String>,
    selected_commit_detail: Option<PtrEqArc<GitCommitDetail>>,
    commit_detail_loading: bool,

    steward_binding: Option<RepoStewardBinding>,
    steward_runs: PtrEqArc<Vec<ForgeAutomationRun>>,
    steward_workflows: PtrEqArc<Vec<ForgeStewardWorkflow>>,
    steward_pending_offers: PtrEqArc<Vec<StewardPendingOffer>>,
    steward_active_worker_count: usize,
    steward_quota_resume_at_ms: Option<i64>,
    steward_bots: PtrEqArc<Vec<ForgeStewardBotOption>>,
    github_app_profiles: PtrEqArc<Vec<ForgeGitHubAppProfile>>,
    pending_steward_auth_identity: Option<StewardAuthIdentity>,
    github_app_modal_open: bool,
    github_app_saving: bool,
    github_app_error: Option<String>,
    steward_loading: bool,
    steward_saving: bool,
    steward_repo_key: Option<String>,
    steward_activity_filter: StewardActivityFilter,
    list_pane_width: Option<f32>,
    git_probed_workspace: Option<WorkspaceId>,
    has_user_interaction: bool,

    create_mode: CreateComposerMode,
    ai_review_running: bool,
    ai_draft_running: bool,
    drafted_pr_proposal: Option<(u64, String, String)>,
    draft_proposal_seq: u64,
    pending_merge: Option<PendingMergeConfirmation>,
    pending_fork_preview: Option<PendingForkPreviewConfirmation>,

    // In-memory SWR caches for instant tab/filter/workspace switch-back.
    workspace_meta_cache: HashMap<WorkspaceId, CachedWorkspaceMeta>,
    list_cache: HashMap<ListCacheKey, CachedListEntry>,
    pr_detail_cache: HashMap<(String, u64), CachedPrDetail>,
    pr_diff_cache: HashMap<(String, u64, String), PtrEqArc<Vec<ForgeDiffFile>>>,
    issue_detail_cache: HashMap<(String, u64), CachedIssueDetail>,
    ci_jobs_cache: HashMap<(String, u64), CachedCiJobs>,
    ci_log_cache: HashMap<(String, u64), PtrEqArc<RedactedLogTail>>,
    release_detail_cache: HashMap<(String, String), CachedReleaseDetail>,
    active_list_key: Option<ListCacheKey>,

    nsh_host: Option<ForgeNshHostState>,

    enter_seq: u64,
    page_visible: bool,
    load_seq: u64,
    detail_seq: u64,
    diff_seq: u64,
    jobs_seq: u64,
    release_detail_seq: u64,
    steward_seq: u64,
    workspaces_seq: u64,
    git_seq: u64,
    commit_detail_seq: u64,
    _load_task: Option<Task<()>>,
    _detail_task: Option<Task<()>>,
    _diff_task: Option<Task<()>>,
    _jobs_task: Option<Task<()>>,
    _release_detail_task: Option<Task<()>>,
    _conventions_task: Option<Task<()>>,
    _steward_task: Option<Task<()>>,
    _workflows_task: Option<Task<()>>,
    _triage_task: Option<Task<()>>,
    _action_task: Option<Task<()>>,
    _workspaces_task: Option<Task<()>>,
    _git_task: Option<Task<()>>,
    _commit_detail_task: Option<Task<()>>,
    _git_mutation_task: Option<Task<()>>,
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
            available_workspaces: PtrEqArc::default(),
            workspace_canonical_map: HashMap::new(),
            pending_workspace_fallback: false,
            pending_fallback_target: None,
            all_projects_scope: false,
            readiness: None,
            capabilities: ForgeCapabilities::github(),
            repo: None,
            conventions: ForgeRepoConventions::default(),
            default_tab: RepoHubTab::ChangeRequests,
            tab_explicitly_chosen: false,
            active_tab: RepoHubTab::ChangeRequests,
            state_filter: "open".to_string(),
            quick_filter: None,
            search_query: String::new(),
            loading: false,
            refreshing: false,
            loading_more: false,
            detail_loading: false,
            detail_refreshing: false,
            diff_loading: false,
            jobs_loading: false,
            release_detail_loading: false,
            log_loading: false,
            busy_action: false,
            error_message: None,
            notice_message: None,
            snapshot_now_ms: unix_timestamp_ms(),
            prs: PtrEqArc::default(),
            pr_next_cursor: None,
            selected_pr_number: None,
            selected_pr_detail: None,
            selected_pr_diff: PtrEqArc::default(),
            selected_pr_drafts: PtrEqArc::default(),
            pr_sub_tab: PrSubTab::Overview,
            active_preview: None,
            issues: PtrEqArc::default(),
            issue_next_cursor: None,
            selected_issue_number: None,
            selected_issue_detail: None,
            ci_runs: PtrEqArc::default(),
            ci_workflows: PtrEqArc::default(),
            selected_ci_run_id: None,
            ci_status_filter: CiStatusFilter::All,
            ci_workflow_filter: None,
            selected_ci_jobs: PtrEqArc::default(),
            selected_log_tail: None,
            ci_triage_running: false,
            selected_ci_triage: None,
            dispatch_workflow_open: false,
            releases: PtrEqArc::default(),
            selected_release_tag: None,
            selected_release_detail: None,
            create_release_draft_open: false,
            project_boards: PtrEqArc::default(),
            selected_board_id: None,
            is_git_repo: false,
            git_branches: PtrEqArc::default(),
            git_remotes: PtrEqArc::default(),
            git_history: PtrEqArc::default(),
            git_history_has_more: false,
            git_history_all_branches: true,
            git_history_branch_filter: None,
            git_history_search: String::new(),
            git_loading: false,
            git_mutating: false,
            selected_commit_hash: None,
            selected_commit_detail: None,
            commit_detail_loading: false,
            steward_binding: None,
            steward_runs: PtrEqArc::default(),
            steward_workflows: PtrEqArc::default(),
            steward_pending_offers: PtrEqArc::default(),
            steward_active_worker_count: 0,
            steward_quota_resume_at_ms: None,
            steward_bots: PtrEqArc::default(),
            github_app_profiles: PtrEqArc::default(),
            pending_steward_auth_identity: None,
            github_app_modal_open: false,
            github_app_saving: false,
            github_app_error: None,
            steward_loading: false,
            steward_saving: false,
            steward_repo_key: None,
            steward_activity_filter: StewardActivityFilter::All,
            list_pane_width: None,
            git_probed_workspace: None,
            has_user_interaction: false,
            create_mode: CreateComposerMode::None,
            ai_review_running: false,
            ai_draft_running: false,
            drafted_pr_proposal: None,
            draft_proposal_seq: 0,
            pending_merge: None,
            pending_fork_preview: None,
            workspace_meta_cache: HashMap::new(),
            list_cache: HashMap::new(),
            pr_detail_cache: HashMap::new(),
            pr_diff_cache: HashMap::new(),
            issue_detail_cache: HashMap::new(),
            ci_jobs_cache: HashMap::new(),
            ci_log_cache: HashMap::new(),
            release_detail_cache: HashMap::new(),
            active_list_key: None,
            nsh_host: None,
            enter_seq: 0,
            page_visible: true,
            load_seq: 0,
            detail_seq: 0,
            diff_seq: 0,
            jobs_seq: 0,
            release_detail_seq: 0,
            steward_seq: 0,
            workspaces_seq: 0,
            git_seq: 0,
            commit_detail_seq: 0,
            _load_task: None,
            _detail_task: None,
            _diff_task: None,
            _jobs_task: None,
            _release_detail_task: None,
            _conventions_task: None,
            _steward_task: None,
            _workflows_task: None,
            _triage_task: None,
            _action_task: None,
            _workspaces_task: None,
            _git_task: None,
            _commit_detail_task: None,
            _git_mutation_task: None,
        }
    }

    pub(crate) fn backend(&self) -> Arc<BackendFacade> {
        self.backend.clone()
    }

    pub(crate) fn current_workspace_id(&self) -> Option<WorkspaceId> {
        self.workspace_id.clone()
    }

    fn resolve_workspace_option_id<'a>(
        &'a self,
        ws_id: &'a WorkspaceId,
    ) -> Option<&'a WorkspaceId> {
        self.workspace_canonical_map.get(ws_id).or_else(|| {
            self.available_workspaces
                .iter()
                .find(|opt| &opt.workspace_id == ws_id)
                .map(|opt| &opt.workspace_id)
        })
    }

    fn active_workspace_option_id(&self) -> Option<WorkspaceId> {
        let ws_id = self.workspace_id.as_ref()?;
        self.resolve_workspace_option_id(ws_id)
            .cloned()
            .or_else(|| Some(ws_id.clone()))
    }

    pub(crate) fn persisted_state(&self) -> RepoHubUiState {
        let mut state = RepoHubUiState {
            all_projects_scope: self.all_projects_scope,
            active_tab: self
                .tab_explicitly_chosen
                .then(|| repo_hub_active_tab_from_tab(self.active_tab)),
            state_filter: normalize_state_filter_for_tab(self.active_tab, &self.state_filter),
            quick_filter: self.quick_filter.map(repo_hub_quick_filter_from_ui),
            pr_sub_tab: repo_hub_pr_sub_tab_from_ui(self.pr_sub_tab),
            selected_pr_number: self.selected_pr_number,
            selected_issue_number: self.selected_issue_number,
            selected_ci_run_id: self.selected_ci_run_id,
            ci_status_filter: repo_hub_ci_status_from_ui(self.ci_status_filter),
            ci_workflow_filter: self.ci_workflow_filter.clone(),
            selected_release_tag: self.selected_release_tag.clone(),
            selected_board_id: self.selected_board_id.clone(),
            git_history_all_branches: self.git_history_all_branches,
            git_history_branch_filter: if self.git_history_all_branches {
                None
            } else {
                self.git_history_branch_filter.clone()
            },
            selected_commit_hash: self.selected_commit_hash.clone(),
            steward_activity_filter: repo_hub_steward_filter_from_ui(self.steward_activity_filter),
            list_pane_width: self.list_pane_width,
        };
        state.normalize();
        state
    }

    fn emit_persisted_state(&mut self, cx: &mut Context<Self>) {
        self.has_user_interaction = true;
        cx.emit(ForgeHubEvent::StateChanged {
            workspace_id: self.workspace_id.clone(),
            state: self.persisted_state(),
        });
    }

    /// Restores the last selected project/scope and clicked Repo Hub state from
    /// persisted desktop UI state. When `force` is `false`, skips overwriting
    /// live selections if the user has already interacted with Repo Hub.
    pub(crate) fn restore_persisted_state(
        &mut self,
        default_tab: RepoHubTab,
        workspace_id: Option<WorkspaceId>,
        mut state: RepoHubUiState,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        self.default_tab = default_tab;
        if !force && self.has_user_interaction {
            cx.notify();
            return;
        }
        if force {
            self.has_user_interaction = false;
        }
        state.normalize();
        let workspace_changed = self.workspace_id != workspace_id;
        self.workspace_id = workspace_id;
        if workspace_changed {
            self.clear_displayed_workspace_data();
        }
        self.all_projects_scope = state.all_projects_scope;
        self.tab_explicitly_chosen = state.active_tab.is_some();
        let mut next_tab = state
            .active_tab
            .map(repo_hub_tab_from_active)
            .unwrap_or(default_tab);
        if self.all_projects_scope && next_tab == RepoHubTab::Branches {
            next_tab = RepoHubTab::ChangeRequests;
        }
        self.active_tab = next_tab;
        self.state_filter = normalize_state_filter_for_tab(self.active_tab, &state.state_filter);
        self.quick_filter = state.quick_filter.map(pr_quick_filter_from_model);
        self.pr_sub_tab = pr_sub_tab_from_model(state.pr_sub_tab);
        self.selected_pr_number = state.selected_pr_number;
        self.selected_issue_number = state.selected_issue_number;
        self.selected_ci_run_id = state.selected_ci_run_id;
        self.ci_status_filter = ci_status_from_model(state.ci_status_filter);
        self.ci_workflow_filter = state.ci_workflow_filter;
        self.selected_release_tag = state.selected_release_tag;
        self.selected_board_id = state.selected_board_id;
        self.git_history_all_branches = state.git_history_all_branches;
        self.git_history_branch_filter = state.git_history_branch_filter;
        self.selected_commit_hash = state.selected_commit_hash;
        self.steward_activity_filter = steward_filter_from_model(state.steward_activity_filter);
        self.list_pane_width = state.list_pane_width;
        self.create_mode = CreateComposerMode::None;
        self.pending_merge = None;
        self.pending_fork_preview = None;
        self.pending_fallback_target = None;
        cx.notify();
    }

    pub(crate) fn set_backend(&mut self, backend: Arc<BackendFacade>, cx: &mut Context<Self>) {
        self.backend = backend;
        self.clear_all_caches();
        self.clear_displayed_workspace_data();
        self.available_workspaces.clear_cow();
        self.workspace_canonical_map.clear();
        self.pending_workspace_fallback = false;
        self.pending_fallback_target = None;
        self.loading = self.workspace_id.is_some() && self.active_tab != RepoHubTab::Branches;
        self.refreshing = false;
        self.detail_loading = false;
        self.detail_refreshing = false;
        self.error_message = None;
        self.notice_message = None;
        self.load_seq = self.load_seq.saturating_add(1);
        self.workspaces_seq = self.workspaces_seq.saturating_add(1);
        self._load_task = None;
        self._workspaces_task = None;
        cx.notify();
        self.refresh_available_workspaces(true, cx);
    }

    fn apply_fallback_workspace_activation(
        &mut self,
        workspace_id: WorkspaceId,
        target: Option<PendingFallbackTarget>,
        cx: &mut Context<Self>,
    ) {
        match target {
            Some(PendingFallbackTarget::Issue(issue_number)) => {
                self.activate_issue_inner(Some(workspace_id), issue_number, false, cx);
            }
            Some(PendingFallbackTarget::CiRun(run_id)) => {
                self.activate_ci_run_inner(Some(workspace_id), run_id, false, cx);
            }
            Some(PendingFallbackTarget::Pr {
                focus_pr_number,
                open_create_pr,
            }) => {
                self.activate_inner(
                    Some(workspace_id),
                    focus_pr_number,
                    open_create_pr,
                    false,
                    cx,
                );
            }
            None => {
                self.activate_inner(Some(workspace_id), None, false, false, cx);
            }
        }
    }

    pub(crate) fn refresh_available_workspaces(
        &mut self,
        auto_select_fallback: bool,
        cx: &mut Context<Self>,
    ) {
        self.pending_workspace_fallback |= auto_select_fallback;
        self.workspaces_seq = self.workspaces_seq.saturating_add(1);
        let seq = self.workspaces_seq;
        let backend = self.backend.clone();
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.workspace().list_workspaces().await },
            );
        self._workspaces_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                if view.workspaces_seq != seq {
                    return;
                }
                let should_fallback = std::mem::take(&mut view.pending_workspace_fallback);
                let Ok(Ok(summaries)) = outcome else {
                    if should_fallback && let Some(ws) = view.workspace_id.clone() {
                        let target = view.pending_fallback_target.take();
                        view.apply_fallback_workspace_activation(ws, target, cx);
                    }
                    return;
                };

                let (options, canonical_map) = build_available_workspace_options(
                    &summaries,
                    view.workspace_id.as_ref(),
                    view.repo.as_ref(),
                    &view.workspace_meta_cache,
                );

                let options_changed = *view.available_workspaces != options;
                let canonical_changed = view.workspace_canonical_map != canonical_map;
                if options_changed {
                    view.available_workspaces = PtrEqArc::new(options);
                }
                if canonical_changed {
                    view.workspace_canonical_map = canonical_map;
                }

                let active_workspace_invalidated =
                    view.workspace_id.as_ref().is_some_and(|ws_id| {
                        !view.workspace_canonical_map.contains_key(ws_id)
                            && !view
                                .available_workspaces
                                .iter()
                                .any(|opt| &opt.workspace_id == ws_id)
                    });

                if should_fallback || active_workspace_invalidated {
                    let target = view.pending_fallback_target.take();
                    match resolve_fallback_workspace_selection(
                        view.workspace_id.as_ref(),
                        &view.available_workspaces,
                        &view.workspace_canonical_map,
                    ) {
                        FallbackWorkspaceDecision::KeepCurrent(ws) => {
                            view.apply_fallback_workspace_activation(ws, target, cx);
                        }
                        FallbackWorkspaceDecision::SelectFallback(fallback) => {
                            // Adopt a valid anchor workspace without overwriting the user's
                            // persisted selection or dropping an explicit All Projects scope.
                            view.apply_fallback_workspace_activation(fallback, target, cx);
                        }
                        FallbackWorkspaceDecision::Clear => {
                            view.workspace_id = None;
                            view.clear_displayed_workspace_data();
                            view.clear_workspace_selections();
                            view.loading = false;
                            view.refreshing = false;
                        }
                    }
                }
                if options_changed
                    || canonical_changed
                    || should_fallback
                    || active_workspace_invalidated
                {
                    cx.notify();
                }
            });
        }));
    }

    pub(crate) fn clear_backend(&mut self, cx: &mut Context<Self>) {
        self.backend = Arc::new(DisconnectedBackend::facade());
        self.clear_all_caches();
        self.clear_displayed_workspace_data();
        self.available_workspaces.clear_cow();
        self.workspace_canonical_map.clear();
        self.pending_workspace_fallback = false;
        self.pending_fallback_target = None;
        self.workspaces_seq = self.workspaces_seq.saturating_add(1);
        self.git_seq = self.git_seq.saturating_add(1);
        self.commit_detail_seq = self.commit_detail_seq.saturating_add(1);
        self._workspaces_task = None;
        self._git_task = None;
        self._commit_detail_task = None;
        self._git_mutation_task = None;
        self.create_mode = CreateComposerMode::None;
        self.ai_review_running = false;
        self.ai_draft_running = false;
        self.drafted_pr_proposal = None;
        self.pending_merge = None;
        self.pending_fork_preview = None;
        self.dispatch_workflow_open = false;
        self.create_release_draft_open = false;
        self.github_app_modal_open = false;
        self.github_app_saving = false;
        self.github_app_error = None;
        self.pending_steward_auth_identity = None;
        self.active_preview = None;
        self.loading = false;
        self.refreshing = false;
        self.loading_more = false;
        self.detail_loading = false;
        self.detail_refreshing = false;
        self.diff_loading = false;
        self.jobs_loading = false;
        self.release_detail_loading = false;
        self.log_loading = false;
        self.ci_triage_running = false;
        self.steward_loading = false;
        self.steward_saving = false;
        self.busy_action = false;
        self.error_message = None;
        self.notice_message = None;
        self.snapshot_now_ms = unix_timestamp_ms();
        self.load_seq = self.load_seq.saturating_add(1);
        self.detail_seq = self.detail_seq.saturating_add(1);
        self.diff_seq = self.diff_seq.saturating_add(1);
        self.jobs_seq = self.jobs_seq.saturating_add(1);
        self.release_detail_seq = self.release_detail_seq.saturating_add(1);
        self.steward_seq = self.steward_seq.saturating_add(1);
        self._load_task = None;
        self._detail_task = None;
        self._diff_task = None;
        self._jobs_task = None;
        self._release_detail_task = None;
        self._conventions_task = None;
        self._steward_task = None;
        self._workflows_task = None;
        self._triage_task = None;
        self._action_task = None;
        cx.notify();
    }

    fn clear_all_caches(&mut self) {
        self.workspace_meta_cache.clear();
        self.list_cache.clear();
        self.pr_detail_cache.clear();
        self.pr_diff_cache.clear();
        self.issue_detail_cache.clear();
        self.ci_jobs_cache.clear();
        self.ci_log_cache.clear();
        self.release_detail_cache.clear();
        self.active_list_key = None;
    }

    fn clear_displayed_workspace_data(&mut self) {
        self.readiness = None;
        self.capabilities = ForgeCapabilities::github();
        self.repo = None;
        self.conventions = ForgeRepoConventions::default();
        self.prs.clear_cow();
        self.pr_next_cursor = None;
        self.selected_pr_detail = None;
        self.selected_pr_diff.clear_cow();
        self.selected_pr_drafts.clear_cow();
        self.issues.clear_cow();
        self.issue_next_cursor = None;
        self.selected_issue_detail = None;
        self.ci_runs.clear_cow();
        self.ci_workflows.clear_cow();
        self.selected_ci_jobs.clear_cow();
        self.selected_log_tail = None;
        self.ci_triage_running = false;
        self.selected_ci_triage = None;
        self.dispatch_workflow_open = false;
        self.releases.clear_cow();
        self.selected_release_detail = None;
        self.create_release_draft_open = false;
        self.github_app_modal_open = false;
        self.github_app_error = None;
        self.pending_steward_auth_identity = None;
        self.project_boards.clear_cow();
        self.is_git_repo = false;
        self.git_branches.clear_cow();
        self.git_remotes.clear_cow();
        self.git_history.clear_cow();
        self.git_history_has_more = false;
        self.git_loading = false;
        self.git_mutating = false;
        self.selected_commit_detail = None;
        self.commit_detail_loading = false;
        self.steward_binding = None;
        self.steward_runs.clear_cow();
        self.steward_workflows.clear_cow();
        self.steward_pending_offers.clear_cow();
        self.steward_active_worker_count = 0;
        self.steward_quota_resume_at_ms = None;
        self.steward_repo_key = None;
        self.git_probed_workspace = None;
        self.active_list_key = None;
    }

    fn clear_workspace_selections(&mut self) {
        self.selected_pr_number = None;
        self.selected_issue_number = None;
        self.selected_ci_run_id = None;
        self.ci_workflow_filter = None;
        self.selected_release_tag = None;
        self.selected_board_id = None;
        self.git_history_all_branches = true;
        self.git_history_branch_filter = None;
        self.git_history_search.clear();
        self.selected_commit_hash = None;
    }

    fn clear_displayed_workspace_state(&mut self) {
        self.clear_displayed_workspace_data();
        self.clear_workspace_selections();
    }

    fn clear_displayed_tab_state(&mut self, tab: RepoHubTab, preserve_number: Option<u64>) {
        match tab {
            RepoHubTab::ChangeRequests => {
                self.prs.clear_cow();
                self.pr_next_cursor = None;
                if let Some(num) = preserve_number {
                    self.selected_pr_number = Some(num);
                }
                self.selected_pr_detail = None;
                self.selected_pr_diff.clear_cow();
                self.selected_pr_drafts.clear_cow();
                self.detail_loading = false;
                self.detail_refreshing = false;
                self.diff_loading = false;
            }
            RepoHubTab::Issues => {
                self.issues.clear_cow();
                self.issue_next_cursor = None;
                if let Some(num) = preserve_number {
                    self.selected_issue_number = Some(num);
                }
                self.selected_issue_detail = None;
                self.detail_loading = false;
                self.detail_refreshing = false;
            }
            RepoHubTab::CiRuns => {
                self.ci_runs.clear_cow();
                self.selected_ci_jobs.clear_cow();
                self.selected_log_tail = None;
                self.ci_triage_running = false;
                self.selected_ci_triage = None;
                self.jobs_loading = false;
                self.log_loading = false;
            }
            RepoHubTab::Releases => {
                self.releases.clear_cow();
                self.selected_release_detail = None;
                self.release_detail_loading = false;
            }
            RepoHubTab::Projects => {
                self.project_boards.clear_cow();
            }
            RepoHubTab::Branches | RepoHubTab::Automation => {}
        }
    }

    fn current_list_cache_key(&self, ws_id: &WorkspaceId, tab: RepoHubTab) -> ListCacheKey {
        let (state_filter, quick_filter, search_query, all_projects_scope) = match tab {
            RepoHubTab::ChangeRequests => (
                self.state_filter.clone(),
                self.quick_filter,
                self.search_query.trim().to_string(),
                self.all_projects_scope,
            ),
            RepoHubTab::Issues => (
                self.state_filter.clone(),
                None,
                self.search_query.trim().to_string(),
                self.all_projects_scope,
            ),
            RepoHubTab::CiRuns
            | RepoHubTab::Releases
            | RepoHubTab::Projects
            | RepoHubTab::Branches
            | RepoHubTab::Automation => (String::new(), None, String::new(), false),
        };
        ListCacheKey {
            workspace_id: ws_id.clone(),
            all_projects_scope,
            tab,
            state_filter,
            quick_filter,
            search_query,
        }
    }

    fn is_tab_list_empty(&self, tab: RepoHubTab) -> bool {
        match tab {
            RepoHubTab::ChangeRequests => self.prs.is_empty(),
            RepoHubTab::Issues => self.issues.is_empty(),
            RepoHubTab::CiRuns => self.ci_runs.is_empty(),
            RepoHubTab::Releases => self.releases.is_empty(),
            RepoHubTab::Projects => self.project_boards.is_empty(),
            RepoHubTab::Branches => self.git_history.is_empty(),
            RepoHubTab::Automation => self.steward_runs.is_empty(),
        }
    }

    fn invalidate_list_cache_for_tab(&mut self, tab: RepoHubTab) {
        if let Some(ws_id) = self.workspace_id.as_ref() {
            self.list_cache.retain(|k, _| {
                !(k.tab == tab && (k.workspace_id == *ws_id || k.all_projects_scope))
            });
        } else {
            self.list_cache.retain(|k, _| k.tab != tab);
        }
    }

    fn store_list_cache(&mut self, key: ListCacheKey, payload: CachedListPayload, now_ms: i64) {
        if self.list_cache.len() >= MAX_CACHED_LISTS
            && !self.list_cache.contains_key(&key)
            && let Some(oldest_key) = self
                .list_cache
                .iter()
                .min_by_key(|(_, v)| v.fetched_at_ms)
                .map(|(k, _)| k.clone())
        {
            self.list_cache.remove(&oldest_key);
        }
        self.list_cache.insert(
            key,
            CachedListEntry {
                payload,
                error_message: None,
                fetched_at_ms: now_ms,
            },
        );
    }

    fn apply_list_payload(
        &mut self,
        payload: CachedListPayload,
        focus_number: Option<u64>,
        force_detail_refresh: bool,
        cx: &mut Context<Self>,
    ) {
        match payload {
            CachedListPayload::ChangeRequests { items, next_cursor } => {
                self.prs = items;
                self.pr_next_cursor = next_cursor;
                let target_num = focus_number
                    .or_else(|| {
                        self.selected_pr_number
                            .filter(|n| self.prs.iter().any(|p| p.number == *n))
                    })
                    .or_else(|| self.prs.first().map(|p| p.number));
                if let Some(num) = target_num {
                    self.select_pr_inner(num, force_detail_refresh, cx);
                } else {
                    self.selected_pr_number = None;
                    self.selected_pr_detail = None;
                    self.selected_pr_diff.clear_cow();
                    self.selected_pr_drafts.clear_cow();
                    self.detail_loading = false;
                    self.detail_refreshing = false;
                    self.diff_loading = false;
                }
            }
            CachedListPayload::Issues { items, next_cursor } => {
                self.issues = items;
                self.issue_next_cursor = next_cursor;
                let target_num = focus_number
                    .or_else(|| {
                        self.selected_issue_number
                            .filter(|n| self.issues.iter().any(|i| i.number == *n))
                    })
                    .or_else(|| self.issues.first().map(|i| i.number));
                if let Some(num) = target_num {
                    self.select_issue_inner(num, force_detail_refresh, cx);
                } else {
                    self.selected_issue_number = None;
                    self.selected_issue_detail = None;
                    self.detail_loading = false;
                    self.detail_refreshing = false;
                }
            }
            CachedListPayload::CiRuns { items } => {
                self.ci_runs = items;
                let target_run = self
                    .selected_ci_run_id
                    .filter(|id| self.ci_runs.iter().any(|r| r.run_id == *id))
                    .or_else(|| self.ci_runs.first().map(|r| r.run_id));
                if let Some(run_id) = target_run {
                    self.select_ci_run_inner(run_id, force_detail_refresh, cx);
                } else {
                    self.selected_ci_run_id = None;
                    self.selected_ci_jobs.clear_cow();
                    self.selected_log_tail = None;
                    self.jobs_loading = false;
                    self.log_loading = false;
                }
            }
            CachedListPayload::Releases { items } => {
                self.releases = items;
                let target_tag = self
                    .selected_release_tag
                    .as_deref()
                    .filter(|tag| self.releases.iter().any(|r| r.tag_name == *tag))
                    .map(String::from)
                    .or_else(|| self.releases.first().map(|r| r.tag_name.clone()));
                if let Some(tag) = target_tag {
                    self.select_release_inner(tag, force_detail_refresh, cx);
                } else {
                    self.selected_release_tag = None;
                    self.selected_release_detail = None;
                    self.release_detail_loading = false;
                }
            }
            CachedListPayload::Projects { items } => {
                self.project_boards = items;
                if self
                    .selected_board_id
                    .as_ref()
                    .is_none_or(|id| !self.project_boards.iter().any(|b| &b.id == id))
                {
                    self.selected_board_id = self.project_boards.first().map(|b| b.id.clone());
                }
            }
        }
    }

    pub(crate) fn set_page_visible(&mut self, visible: bool, _cx: &mut Context<Self>) {
        if self.page_visible == visible {
            return;
        }
        self.page_visible = visible;
        if let Some(host) = self.nsh_host.as_mut()
            && let Some(prev) = host.last_snapshot.as_deref()
        {
            let mut next = prev.clone();
            next.page_visible = visible;
            host.revision = host.revision.saturating_add(1);
            next.revision = host.revision;
            let shared = Arc::new(next);
            host.last_snapshot = Some(Arc::clone(&shared));
            host.bridge.push_snapshot(shared);
        }
    }

    pub(crate) fn trigger_page_enter(&mut self, cx: &mut Context<Self>) {
        self.page_visible = true;
        self.enter_seq = self.enter_seq.saturating_add(1);
        if self.nsh_host.is_some() {
            let reduced_motion = crate::motion::reduced_motion(cx);
            let mut next = self.build_snapshot(reduced_motion, cx);
            if let Some(host) = self.nsh_host.as_mut() {
                host.revision = host.revision.saturating_add(1);
                next.revision = host.revision;
                let shared = Arc::new(next);
                host.last_snapshot = Some(Arc::clone(&shared));
                host.bridge.push_snapshot(shared);
            }
        }
        cx.notify();
    }

    pub(crate) fn set_default_tab(&mut self, tab: RepoHubTab, cx: &mut Context<Self>) {
        if self.default_tab == tab {
            return;
        }
        self.default_tab = tab;
        self.tab_explicitly_chosen = false;
        if self.active_tab != tab {
            self.active_tab = tab;
            self.state_filter = normalize_state_filter_for_tab(tab, &self.state_filter);
            self.create_mode = CreateComposerMode::None;
            self.pending_merge = None;
            self.pending_fork_preview = None;
        }
        cx.notify();
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.loading || self.refreshing
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        let focus_pr = self.selected_pr_number;
        self.refresh_available_workspaces(false, cx);
        if self.active_tab == RepoHubTab::Branches {
            self.load_local_git_state(false, cx);
        } else {
            self.load_active_tab(focus_pr, true, cx);
            self.load_steward_state(true, cx);
        }
    }

    pub(crate) fn activate_tab(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        tab: RepoHubTab,
        cx: &mut Context<Self>,
    ) {
        self.tab_explicitly_chosen = true;
        self.active_tab = tab;
        self.state_filter = normalize_state_filter_for_tab(tab, &self.state_filter);
        self.all_projects_scope = false;
        self.activate(workspace_id, None, false, cx);
        self.emit_persisted_state(cx);
    }

    pub(crate) fn set_all_projects_scope_false(&mut self) {
        self.all_projects_scope = false;
    }

    /// Activates Repo Hub for a workspace, optionally jumping straight to a PR
    /// or opening the Create PR modal. Reuses cached workspace/list/detail data
    /// immediately so switching away and back never blanks or stalls the UI.
    pub(crate) fn activate(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        focus_pr_number: Option<u64>,
        open_create_pr: bool,
        cx: &mut Context<Self>,
    ) {
        self.activate_inner(workspace_id, focus_pr_number, open_create_pr, true, cx);
    }

    fn activate_inner(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        focus_pr_number: Option<u64>,
        open_create_pr: bool,
        refresh_workspaces: bool,
        cx: &mut Context<Self>,
    ) {
        let workspace_changed = self.workspace_id != workspace_id;
        self.workspace_id = workspace_id.clone();
        self.error_message = None;
        self.notice_message = None;
        self.pending_merge = None;
        self.pending_fork_preview = None;

        if workspace_changed {
            self.clear_displayed_workspace_data();
            if self.all_projects_scope {
                // In All Projects scope, PR/Issue selections belong to the
                // cross-project feed rather than the anchor workspace.
                let preserved_pr = self.selected_pr_number;
                let preserved_issue = self.selected_issue_number;
                self.clear_workspace_selections();
                self.selected_pr_number = preserved_pr;
                self.selected_issue_number = preserved_issue;
            } else {
                self.clear_workspace_selections();
            }
            self.load_seq = self.load_seq.saturating_add(1);
            self.detail_seq = self.detail_seq.saturating_add(1);
            self.diff_seq = self.diff_seq.saturating_add(1);
            self.jobs_seq = self.jobs_seq.saturating_add(1);
            self.release_detail_seq = self.release_detail_seq.saturating_add(1);
            self._load_task = None;
            self._detail_task = None;
            self._diff_task = None;
            self._jobs_task = None;
            self._release_detail_task = None;
            self._conventions_task = None;
            if let Some(ws_id) = workspace_id.as_ref()
                && let Some(meta) = self.workspace_meta_cache.get(ws_id).cloned()
            {
                self.readiness = meta.readiness;
                self.capabilities = meta.capabilities;
                self.repo = meta.repo;
                self.conventions = meta.conventions.unwrap_or_default();
            }
        }

        if open_create_pr {
            self.create_mode = CreateComposerMode::CreatePr;
            self.active_tab = RepoHubTab::ChangeRequests;
            self.ensure_conventions_loaded(cx);
        } else if focus_pr_number.is_some() {
            self.create_mode = CreateComposerMode::None;
            self.tab_explicitly_chosen = true;
            self.active_tab = RepoHubTab::ChangeRequests;
            self.selected_pr_number = focus_pr_number;
        } else if !self.tab_explicitly_chosen {
            self.active_tab = self.default_tab;
        }

        if workspace_id.is_none() && (focus_pr_number.is_some() || open_create_pr) {
            self.pending_fallback_target = Some(PendingFallbackTarget::Pr {
                focus_pr_number,
                open_create_pr,
            });
        } else {
            self.pending_fallback_target = None;
        }

        if refresh_workspaces {
            self.refresh_available_workspaces(workspace_id.is_none(), cx);
        }

        if self.workspace_id.is_some()
            && (workspace_changed
                || self.git_probed_workspace.as_ref() != self.workspace_id.as_ref()
                || self.active_tab == RepoHubTab::Branches)
        {
            self.load_local_git_state(false, cx);
        }

        if self.active_tab != RepoHubTab::Branches {
            self.load_active_tab(focus_pr_number, false, cx);
        } else if self.workspace_id.is_some() && self.readiness.is_none() && self.repo.is_none() {
            // Probe remote forge readiness quietly when starting on Branches so
            // remote tabs appear in the header for remote-backed repositories.
            self.load_active_tab(None, false, cx);
        } else {
            self.loading = false;
            self.refreshing = false;
            cx.notify();
        }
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

    pub(crate) fn cached_repo_name(&self) -> Option<String> {
        self.repo.as_ref().map(|repo| repo.full_name())
    }

    pub(crate) fn activate_issue(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        issue_number: u64,
        cx: &mut Context<Self>,
    ) {
        self.activate_issue_inner(workspace_id, issue_number, true, cx);
    }

    fn activate_issue_inner(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        issue_number: u64,
        refresh_workspaces: bool,
        cx: &mut Context<Self>,
    ) {
        let workspace_changed = self.workspace_id != workspace_id;
        self.workspace_id = workspace_id.clone();
        if workspace_changed {
            self.clear_displayed_workspace_state();
            if let Some(ws_id) = workspace_id.as_ref()
                && let Some(meta) = self.workspace_meta_cache.get(ws_id).cloned()
            {
                self.readiness = meta.readiness;
                self.capabilities = meta.capabilities;
                self.repo = meta.repo;
                self.conventions = meta.conventions.unwrap_or_default();
            }
        }
        self.error_message = None;
        self.notice_message = None;
        self.create_mode = CreateComposerMode::None;
        self.tab_explicitly_chosen = true;
        self.active_tab = RepoHubTab::Issues;
        self.state_filter = normalize_state_filter_for_tab(RepoHubTab::Issues, &self.state_filter);
        self.selected_issue_number = Some(issue_number);
        self.pending_fallback_target = workspace_id
            .is_none()
            .then_some(PendingFallbackTarget::Issue(issue_number));
        if refresh_workspaces {
            self.refresh_available_workspaces(workspace_id.is_none(), cx);
        }
        self.load_active_tab(None, false, cx);
        self.select_issue_inner(issue_number, false, cx);
        self.emit_persisted_state(cx);
    }

    pub(crate) fn activate_ci_run(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        run_id: u64,
        cx: &mut Context<Self>,
    ) {
        self.activate_ci_run_inner(workspace_id, run_id, true, cx);
    }

    fn activate_ci_run_inner(
        &mut self,
        workspace_id: Option<WorkspaceId>,
        run_id: u64,
        refresh_workspaces: bool,
        cx: &mut Context<Self>,
    ) {
        let workspace_changed = self.workspace_id != workspace_id;
        self.workspace_id = workspace_id.clone();
        if workspace_changed {
            self.clear_displayed_workspace_state();
            if let Some(ws_id) = workspace_id.as_ref()
                && let Some(meta) = self.workspace_meta_cache.get(ws_id).cloned()
            {
                self.readiness = meta.readiness;
                self.capabilities = meta.capabilities;
                self.repo = meta.repo;
                self.conventions = meta.conventions.unwrap_or_default();
            }
        }
        self.error_message = None;
        self.notice_message = None;
        self.create_mode = CreateComposerMode::None;
        self.tab_explicitly_chosen = true;
        self.active_tab = RepoHubTab::CiRuns;
        self.selected_ci_run_id = Some(run_id);
        self.pending_fallback_target = workspace_id
            .is_none()
            .then_some(PendingFallbackTarget::CiRun(run_id));
        if refresh_workspaces {
            self.refresh_available_workspaces(workspace_id.is_none(), cx);
        }
        self.load_active_tab(None, false, cx);
        self.load_failed_ci_log(run_id, None, false, cx);
        self.emit_persisted_state(cx);
    }

    /// Lazily loads repository PR templates & CODEOWNERS only when the user
    /// actually opens the Create PR modal, keeping normal tab/filter switches
    /// free of `git status` subprocesses and filesystem scans.
    fn ensure_conventions_loaded(&mut self, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        if let Some(meta) = self.workspace_meta_cache.get(&ws_id)
            && let Some(conventions) = meta.conventions.as_ref()
        {
            self.conventions = conventions.clone();
            return;
        }
        let backend = self.backend.clone();
        let ws_for_task = ws_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let changed_paths: Vec<String> = backend
                .git()
                .git_status(ws_for_task.clone())
                .await
                .map(|status| status.changes.into_iter().map(|c| c.path).collect())
                .unwrap_or_default();
            backend
                .forge()
                .discover_conventions(ws_for_task, changed_paths)
                .await
                .unwrap_or_default()
        });
        self._conventions_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(conventions) = runner.await {
                let _ = this.update(cx, |view, cx| {
                    if let Some(meta) = view.workspace_meta_cache.get_mut(&ws_id) {
                        meta.conventions = Some(conventions.clone());
                    }
                    if view.workspace_id.as_ref() == Some(&ws_id) {
                        view.conventions = conventions;
                        cx.notify();
                    }
                });
            }
        }));
    }

    fn load_active_tab(
        &mut self,
        focus_pr_number: Option<u64>,
        force_refresh: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(ws_id) = self.workspace_id.clone() else {
            self.loading = false;
            self.refreshing = false;
            cx.notify();
            return;
        };

        let now_ms = unix_timestamp_ms();
        self.snapshot_now_ms = now_ms;
        self.loading_more = false;
        let active_tab = self.active_tab;
        let cache_key = self.current_list_cache_key(&ws_id, active_tab);
        let key_changed = self.active_list_key.as_ref() != Some(&cache_key);
        if !force_refresh
            && focus_pr_number.is_none()
            && !key_changed
            && self._load_task.is_some()
            && (self.loading || active_tab == RepoHubTab::Branches)
        {
            return;
        }

        // Hydrate workspace readiness/repo metadata from cache if still fresh.
        let cached_meta = self
            .workspace_meta_cache
            .get(&ws_id)
            .filter(|m| {
                m.readiness.as_ref().is_some_and(ForgeReadiness::is_ready)
                    && now_ms.saturating_sub(m.fetched_at_ms) < WORKSPACE_META_TTL_MS
            })
            .cloned();

        if let Some(meta) = cached_meta.as_ref() {
            self.readiness = meta.readiness.clone();
            self.capabilities = meta.capabilities.clone();
            self.repo = meta.repo.clone();
            if let Some(conv) = meta.conventions.as_ref() {
                self.conventions = conv.clone();
            }
        }

        // Check in-memory SWR list cache before hitting the backend.
        let cached_list = self.list_cache.get(&cache_key).cloned();
        if let Some(entry) = cached_list.as_ref() {
            let age_ms = now_ms.saturating_sub(entry.fetched_at_ms);
            if !force_refresh && age_ms < LIST_FRESH_TTL_MS {
                self.active_list_key = Some(cache_key);
                self.loading = false;
                self.refreshing = false;
                self.error_message = entry.error_message.clone();
                if key_changed || self.is_tab_list_empty(active_tab) || focus_pr_number.is_some() {
                    self.apply_list_payload(entry.payload.clone(), focus_pr_number, false, cx);
                } else {
                    match active_tab {
                        RepoHubTab::ChangeRequests => {
                            if let Some(num) = self.selected_pr_number {
                                self.select_pr_inner(num, false, cx);
                            }
                        }
                        RepoHubTab::Issues => {
                            if let Some(num) = self.selected_issue_number {
                                self.select_issue_inner(num, false, cx);
                            }
                        }
                        _ => {}
                    }
                }
                if self.repo.is_some() {
                    self.load_steward_state(active_tab == RepoHubTab::Automation, cx);
                }
                cx.notify();
                return;
            }

            if age_ms < LIST_SWR_TTL_MS || force_refresh {
                // Stale-while-revalidate: paint cached data immediately and refresh quietly.
                self.active_list_key = Some(cache_key.clone());
                self.loading = false;
                self.refreshing = true;
                self.error_message = None;
                if key_changed || self.is_tab_list_empty(active_tab) || focus_pr_number.is_some() {
                    self.apply_list_payload(entry.payload.clone(), focus_pr_number, false, cx);
                }
                cx.notify();
            } else {
                // Expired beyond SWR window: clear stale list and show crisp skeletons.
                self.active_list_key = Some(cache_key.clone());
                self.clear_displayed_tab_state(active_tab, focus_pr_number);
                self.loading = active_tab != RepoHubTab::Branches;
                self.refreshing = false;
                self.error_message = None;
                cx.notify();
            }
        } else {
            let has_visible_same_key = !key_changed && !self.is_tab_list_empty(active_tab);
            self.active_list_key = Some(cache_key.clone());
            if force_refresh && has_visible_same_key {
                self.loading = false;
                self.refreshing = true;
            } else {
                // Cache miss on new tab/filter/search/workspace: clear old items immediately
                // so the user sees clean skeletons instead of stuck stale rows.
                self.clear_displayed_tab_state(active_tab, focus_pr_number);
                self.loading = active_tab != RepoHubTab::Branches;
                self.refreshing = false;
            }
            self.error_message = None;
            cx.notify();
        }

        // Skip redundant `probe_readiness` when workspace metadata is already ready & warm.
        let need_probe = cached_meta.is_none()
            || !self
                .readiness
                .as_ref()
                .is_some_and(ForgeReadiness::is_ready)
            || (self.repo.is_none() && !self.all_projects_scope);
        let preloaded_meta = if need_probe {
            None
        } else {
            Some((
                self.readiness.clone(),
                self.capabilities.clone(),
                self.repo.clone(),
            ))
        };

        self.load_seq = self.load_seq.saturating_add(1);
        let seq = self.load_seq;
        let backend = self.backend.clone();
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
        let ws_for_fetch = ws_id.clone();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let (readiness, capabilities, repo, probed_fresh) =
                if let Some((r, c, repo)) = preloaded_meta {
                    (r, c, repo, false)
                } else {
                    match backend.forge().probe_readiness(ws_for_fetch.clone()).await {
                        Ok((r, c, repo)) => (Some(r), c, repo, true),
                        Err(err) => return Err(err.message),
                    }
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
            let mut fetch_error: Option<String> = None;
            let mut payload: Option<CachedListPayload> = None;

            if is_ready && (repo.is_some() || all_projects_scope) {
                match active_tab {
                    RepoHubTab::ChangeRequests => {
                        if all_projects_scope {
                            let targets = probe_all_project_repos(&backend).await;
                            let pages = future::join_all(targets.into_iter().map(
                                |(target_ws, ws_repo)| {
                                    let backend = backend.clone();
                                    let state_filter = state_filter.clone();
                                    let author_filter = author_filter.clone();
                                    let search = search.clone();
                                    async move {
                                        backend
                                            .forge()
                                            .list_change_requests(ChangeRequestListQuery {
                                                workspace_id: Some(target_ws),
                                                repo: Some(ws_repo),
                                                state: Some(state_filter),
                                                author: author_filter,
                                                review_requested,
                                                search,
                                                limit: 20,
                                                cursor: None,
                                            })
                                            .await
                                    }
                                },
                            ))
                            .await;
                            let mut prs = Vec::new();
                            for page in pages.into_iter().flatten() {
                                prs.extend(page.items);
                            }
                            if draft_only {
                                prs.retain(|p| p.state == ChangeRequestState::Draft);
                            }
                            prs.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
                            payload = Some(CachedListPayload::ChangeRequests {
                                items: PtrEqArc::new(prs),
                                next_cursor: None,
                            });
                        } else if repo.is_some() {
                            match backend
                                .forge()
                                .list_change_requests(ChangeRequestListQuery {
                                    workspace_id: Some(ws_for_fetch.clone()),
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
                                    let mut items = page.items;
                                    if draft_only {
                                        items.retain(|p| p.state == ChangeRequestState::Draft);
                                    }
                                    payload = Some(CachedListPayload::ChangeRequests {
                                        items: PtrEqArc::new(items),
                                        next_cursor: page.next_cursor,
                                    });
                                }
                                Err(err) => fetch_error = Some(err.message),
                            }
                        }
                    }
                    RepoHubTab::Issues => {
                        if all_projects_scope {
                            let targets = probe_all_project_repos(&backend).await;
                            let pages = future::join_all(targets.into_iter().map(
                                |(target_ws, ws_repo)| {
                                    let backend = backend.clone();
                                    let state_filter = state_filter.clone();
                                    let search = search.clone();
                                    async move {
                                        backend
                                            .forge()
                                            .list_issues(IssueListQuery {
                                                workspace_id: Some(target_ws),
                                                repo: Some(ws_repo),
                                                state: Some(state_filter),
                                                author: None,
                                                assignee: None,
                                                label: None,
                                                search,
                                                limit: 20,
                                                cursor: None,
                                            })
                                            .await
                                    }
                                },
                            ))
                            .await;
                            let mut issues = Vec::new();
                            for page in pages.into_iter().flatten() {
                                issues.extend(page.items);
                            }
                            issues.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
                            payload = Some(CachedListPayload::Issues {
                                items: PtrEqArc::new(issues),
                                next_cursor: None,
                            });
                        } else if repo.is_some() {
                            match backend
                                .forge()
                                .list_issues(IssueListQuery {
                                    workspace_id: Some(ws_for_fetch.clone()),
                                    repo: repo.clone(),
                                    state: Some(state_filter),
                                    author: None,
                                    assignee: None,
                                    label: None,
                                    search,
                                    limit: 30,
                                    cursor: None,
                                })
                                .await
                            {
                                Ok(page) => {
                                    payload = Some(CachedListPayload::Issues {
                                        items: PtrEqArc::new(page.items),
                                        next_cursor: page.next_cursor,
                                    });
                                }
                                Err(err) => fetch_error = Some(err.message),
                            }
                        }
                    }
                    RepoHubTab::CiRuns => {
                        match backend
                            .forge()
                            .list_ci_runs(CiRunListQuery {
                                workspace_id: Some(ws_for_fetch.clone()),
                                repo: repo.clone(),
                                branch: None,
                                limit: 25,
                                cursor: None,
                            })
                            .await
                        {
                            Ok(page) => {
                                payload = Some(CachedListPayload::CiRuns {
                                    items: PtrEqArc::new(page.items),
                                });
                            }
                            Err(err) => fetch_error = Some(err.message),
                        }
                    }
                    RepoHubTab::Releases => {
                        match backend
                            .forge()
                            .list_releases(Some(ws_for_fetch.clone()), repo.clone(), 20)
                            .await
                        {
                            Ok(items) => {
                                payload = Some(CachedListPayload::Releases {
                                    items: PtrEqArc::new(items),
                                });
                            }
                            Err(err) => fetch_error = Some(err.message),
                        }
                    }
                    RepoHubTab::Projects => {
                        match backend
                            .forge()
                            .list_project_boards(Some(ws_for_fetch.clone()), repo.clone(), 20)
                            .await
                        {
                            Ok(items) => {
                                payload = Some(CachedListPayload::Projects {
                                    items: PtrEqArc::new(items),
                                });
                            }
                            Err(err) => fetch_error = Some(err.message),
                        }
                    }
                    RepoHubTab::Branches | RepoHubTab::Automation => {}
                }
            }

            Ok::<_, String>((
                readiness,
                capabilities,
                repo,
                probed_fresh,
                fetch_error,
                payload,
            ))
        });

        self._load_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                if view.load_seq != seq {
                    return;
                }
                let finished_at_ms = unix_timestamp_ms();
                view.loading = false;
                view.refreshing = false;
                view.snapshot_now_ms = finished_at_ms;
                let (readiness, capabilities, repo, probed_fresh, fetch_error, payload) =
                    match outcome {
                        Ok(Ok(data)) => data,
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

                view.readiness = readiness.clone();
                view.capabilities = capabilities.clone();
                view.repo = repo.clone();
                view.error_message = fetch_error.clone();

                if let Some(resolved_repo) = repo.as_ref() {
                    let target_option_id = view
                        .resolve_workspace_option_id(&ws_id)
                        .unwrap_or(&ws_id)
                        .clone();
                    let next_full_name = resolved_repo.full_name();
                    let needs_update = view.available_workspaces.iter().any(|opt| {
                        opt.workspace_id == target_option_id
                            && opt.repo_full_name.as_deref() != Some(next_full_name.as_str())
                    });
                    if needs_update
                        && let Some(opt) = view
                            .available_workspaces
                            .make_mut()
                            .iter_mut()
                            .find(|opt| opt.workspace_id == target_option_id)
                    {
                        opt.repo_full_name = Some(next_full_name);
                    }
                }

                if probed_fresh {
                    let existing_conventions = view
                        .workspace_meta_cache
                        .get(&ws_id)
                        .and_then(|m| m.conventions.clone());
                    view.workspace_meta_cache.insert(
                        ws_id.clone(),
                        CachedWorkspaceMeta {
                            readiness,
                            capabilities,
                            repo,
                            conventions: existing_conventions,
                            fetched_at_ms: finished_at_ms,
                        },
                    );
                }

                if let Some(payload) = payload {
                    if fetch_error.is_none() {
                        view.store_list_cache(cache_key.clone(), payload.clone(), finished_at_ms);
                    }
                    view.active_list_key = Some(cache_key);
                    view.apply_list_payload(payload, focus_pr_number, force_refresh, cx);
                } else if let Some(err) = fetch_error.as_deref()
                    && err.to_ascii_lowercase().contains("not authenticated")
                {
                    view.workspace_meta_cache.remove(&ws_id);
                }
                if view.repo.is_some() {
                    let force_steward = active_tab == RepoHubTab::Automation;
                    view.load_steward_state(force_steward, cx);
                    if active_tab == RepoHubTab::CiRuns {
                        view.load_ci_workflows(force_refresh, cx);
                    }
                } else if !view.all_projects_scope
                    && view.is_git_repo
                    && !view.tab_explicitly_chosen
                {
                    // Local-only Git repositories open directly into Branches & History
                    // instead of dead-ending on missing remote forge / CLI setup.
                    view.active_tab = RepoHubTab::Branches;
                    if view.git_history.is_empty() && !view.git_loading {
                        view.load_local_git_state(false, cx);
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
        self.page_visible = true;
        // On Linux, loading a new system font updates GPUI's TextSystem.
        // Recreating the embedded NSH host refreshes its cached font table.
        // Guard the `all_font_names()` allocation behind the monotonic font
        // table generation and active theme font families so steady-state
        // frames skip OS font enumeration completely.
        let font_table_generation = crate::platform::font_table_generation();
        let theme_font_family = cx.theme().font_family.clone();
        let theme_mono_font_family = cx.theme().mono_font_family.clone();
        let should_probe_font_count = self.nsh_host.as_ref().is_some_and(|host| {
            host.last_font_table_generation != font_table_generation
                || host.last_theme_font_family != theme_font_family
                || host.last_theme_mono_font_family != theme_mono_font_family
        });
        let mut probed_font_count = None;
        if should_probe_font_count {
            let text_system_font_count = cx.text_system().all_font_names().len();
            probed_font_count = Some(text_system_font_count);
            if self
                .nsh_host
                .as_ref()
                .is_some_and(|host| host.text_system_font_count != text_system_font_count)
                && let Some(old_host) = self.nsh_host.take()
            {
                old_host.nsh_view.read(cx).stop();
            } else if let Some(host) = self.nsh_host.as_mut() {
                host.last_font_table_generation = font_table_generation;
                host.last_theme_font_family = theme_font_family.clone();
                host.last_theme_mono_font_family = theme_mono_font_family.clone();
            }
        }

        let is_dark = cx.theme().is_dark();
        let reduced_motion = crate::motion::reduced_motion(cx);
        let snapshot = self.build_snapshot(reduced_motion, cx);
        let ui_scale = snapshot.appearance.ui_scale();
        let font_scale = snapshot.appearance.font_scale();
        let nsh_locale = forge_locale_to_nsh_locale(snapshot.locale);
        let (override_colors, font_sans, font_mono) =
            resolve_forge_nsh_theme_override_parts(&snapshot.appearance, &theme_font_family, cx);

        if self.nsh_host.is_none() {
            let text_system_font_count =
                probed_font_count.unwrap_or_else(|| cx.text_system().all_font_names().len());
            let theme_overrides_json = build_forge_nsh_theme_overrides_json_from_parts(
                &override_colors,
                font_sans,
                font_mono,
            );
            let theme_overrides_key = crate::nsh_host::NshThemeOverridesKey::from_parts(
                is_dark,
                false,
                override_colors,
                font_sans,
                font_mono,
            );
            install_nsh_image_transport();
            let mut initial = snapshot;
            initial.revision = 1;
            let shared_initial = Arc::new(initial);
            let (bridge, mut command_rx) = ForgeHubBridge::new(Arc::clone(&shared_initial));
            bridge.set_reduced_motion(reduced_motion);

            let appearance = if is_dark {
                nsh_platform_gpui::Appearance::Dark
            } else {
                nsh_platform_gpui::Appearance::Light
            };

            let options = nsh_platform_gpui::AppOptions {
                inline_root: true,
                transparent: true,
                app_id: "ai.vibex.forge-hub".to_owned(),
                appearance: nsh_platform_gpui::Appearance::System,
                context: nsh_core::element::EngineContext::default().with(bridge.clone()),
                ..Default::default()
            };
            let overrides_init = theme_overrides_json.clone();
            let nsh_view = cx.new(|cx| {
                let view = nsh_platform_gpui::AppView::new(options, window, cx);
                view.set_appearance(appearance, cx);
                let _ = view.set_theme_overrides(Some(&overrides_init), cx);
                view.set_ui_scale(ui_scale, cx);
                view.set_font_scale(Some(font_scale), cx);
                view.set_locale(nsh_locale, cx);
                let mut root =
                    nsh_platform_gpui::Root::of::<ForgeHubRoot>().app_id("ai.vibex.forge-hub");
                if let Ok(tokens) = nsh_base::tokens_of(None) {
                    root = root.tokens(tokens);
                }
                view.load(nsh_platform_gpui::App::Rust(root));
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
                last_theme_overrides_key: Some(theme_overrides_key),
                last_ui_scale: ui_scale,
                last_font_scale: font_scale,
                last_nsh_locale: nsh_locale,
                last_font_table_generation: font_table_generation,
                last_theme_font_family: theme_font_family,
                last_theme_mono_font_family: theme_mono_font_family,
                text_system_font_count,
                last_snapshot: Some(shared_initial),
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

            if let Some(theme_overrides_json) = crate::nsh_host::sync_cached_theme_overrides(
                &mut host.last_theme_overrides_key,
                &mut host.last_theme_overrides,
                is_dark,
                false,
                override_colors,
                font_sans,
                font_mono,
                || {
                    build_forge_nsh_theme_overrides_json_from_parts(
                        &override_colors,
                        font_sans,
                        font_mono,
                    )
                },
            ) {
                host.nsh_view.update(cx, |v, cx| {
                    let _ = v.set_theme_overrides(Some(theme_overrides_json), cx);
                });
            }

            if (host.last_ui_scale - ui_scale).abs() > 1e-4 {
                host.last_ui_scale = ui_scale;
                host.nsh_view.update(cx, |v, cx| {
                    v.set_ui_scale(ui_scale, cx);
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

            let mut next = snapshot;
            next.revision = host.revision;
            if host.last_snapshot.as_deref() != Some(&next) {
                host.revision = host.revision.saturating_add(1);
                next.revision = host.revision;
                let shared = Arc::new(next);
                host.last_snapshot = Some(Arc::clone(&shared));
                host.bridge.push_snapshot(shared);
            }
        }
    }

    fn build_snapshot(&self, reduced_motion: bool, cx: &Context<Self>) -> ForgeHubSnapshot {
        let t = cx.theme();
        let is_dark = t.is_dark();
        let fallback_iface_px = f32::from(t.font_size).round().clamp(11.0, 22.0) as u16;
        let fallback_mono_px = f32::from(t.mono_font_size).round().clamp(10.0, 22.0) as u16;
        let iface_px = crate::theme::active_interface_font_size_px(fallback_iface_px);
        let mono_px = crate::theme::active_code_font_size_px(fallback_mono_px);
        let window_scale_percent = crate::theme::active_window_scale_percent();
        let code_font_family = {
            let trimmed = t.mono_font_family.as_ref().trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(".SystemUIFont") {
                None
            } else {
                Some(trimmed.to_string())
            }
        };

        let open_pr_count = if self.active_tab == RepoHubTab::ChangeRequests
            && self.state_filter == "open"
            && self.quick_filter.is_none()
            && self.search_query.trim().is_empty()
            && !self.loading
        {
            Some(self.prs.len())
        } else {
            self.workspace_id.as_ref().and_then(|ws_id| {
                let key = ListCacheKey {
                    workspace_id: ws_id.clone(),
                    all_projects_scope: self.all_projects_scope,
                    tab: RepoHubTab::ChangeRequests,
                    state_filter: "open".to_string(),
                    quick_filter: None,
                    search_query: String::new(),
                };
                match self.list_cache.get(&key).map(|e| &e.payload) {
                    Some(CachedListPayload::ChangeRequests { items, .. }) => Some(items.len()),
                    _ => None,
                }
            })
        };

        let open_issue_count = if self.active_tab == RepoHubTab::Issues
            && self.state_filter == "open"
            && self.search_query.trim().is_empty()
            && !self.loading
        {
            Some(self.issues.len())
        } else {
            self.workspace_id.as_ref().and_then(|ws_id| {
                let key = ListCacheKey {
                    workspace_id: ws_id.clone(),
                    all_projects_scope: self.all_projects_scope,
                    tab: RepoHubTab::Issues,
                    state_filter: "open".to_string(),
                    quick_filter: None,
                    search_query: String::new(),
                };
                match self.list_cache.get(&key).map(|e| &e.payload) {
                    Some(CachedListPayload::Issues { items, .. }) => Some(items.len()),
                    _ => None,
                }
            })
        };

        ForgeHubSnapshot {
            revision: 0,
            enter_seq: self.enter_seq,
            page_visible: self.page_visible,
            locale: ForgeHubLocale::from_shared(locale::shared_locale()),
            dark_mode: is_dark,
            theme_palette: Some(build_forge_theme_palette(cx)),
            appearance: ForgeHubAppearance {
                interface_font_size_px: iface_px,
                code_font_size_px: mono_px,
                window_scale_percent,
                code_font_family,
                reduced_motion,
            },
            now_ms: self.snapshot_now_ms,
            workspace_id: self.workspace_id.clone(),
            active_workspace_option_id: self.active_workspace_option_id(),
            available_workspaces: self.available_workspaces.clone(),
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
            refreshing: self.refreshing,
            loading_more: self.loading_more,
            detail_loading: self.detail_loading,
            detail_refreshing: self.detail_refreshing,
            diff_loading: self.diff_loading,
            jobs_loading: self.jobs_loading,
            release_detail_loading: self.release_detail_loading,
            log_loading: self.log_loading,
            busy_action: self.busy_action,
            error_message: self.error_message.clone(),
            notice_message: self.notice_message.clone(),
            open_pr_count,
            open_issue_count,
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
            ci_workflows: self.ci_workflows.clone(),
            selected_ci_run_id: self.selected_ci_run_id,
            ci_status_filter: self.ci_status_filter,
            ci_workflow_filter: self.ci_workflow_filter.clone(),
            selected_ci_jobs: self.selected_ci_jobs.clone(),
            selected_log_tail: self.selected_log_tail.clone(),
            ci_triage_running: self.ci_triage_running,
            selected_ci_triage: self.selected_ci_triage.clone(),
            dispatch_workflow_open: self.dispatch_workflow_open,
            releases: self.releases.clone(),
            selected_release_tag: self.selected_release_tag.clone(),
            selected_release_detail: self.selected_release_detail.clone(),
            create_release_draft_open: self.create_release_draft_open,
            project_boards: self.project_boards.clone(),
            selected_board_id: self.selected_board_id.clone(),
            is_git_repo: self.is_git_repo,
            git_branches: self.git_branches.clone(),
            git_remotes: self.git_remotes.clone(),
            git_history: self.git_history.clone(),
            git_history_has_more: self.git_history_has_more,
            git_history_all_branches: self.git_history_all_branches,
            git_history_branch_filter: self.git_history_branch_filter.clone(),
            git_history_search: self.git_history_search.clone(),
            git_loading: self.git_loading,
            git_mutating: self.git_mutating,
            selected_commit_hash: self.selected_commit_hash.clone(),
            selected_commit_detail: self.selected_commit_detail.clone(),
            commit_detail_loading: self.commit_detail_loading,
            steward_binding: self.steward_binding.clone(),
            steward_runs: self.steward_runs.clone(),
            steward_workflows: self.steward_workflows.clone(),
            steward_pending_offers: self.steward_pending_offers.clone(),
            steward_active_worker_count: self.steward_active_worker_count,
            steward_quota_resume_at_ms: self.steward_quota_resume_at_ms,
            steward_bots: self.steward_bots.clone(),
            github_app_profiles: self.github_app_profiles.clone(),
            pending_steward_auth_identity: self.pending_steward_auth_identity.clone(),
            github_app_modal_open: self.github_app_modal_open,
            github_app_saving: self.github_app_saving,
            github_app_error: self.github_app_error.clone(),
            steward_loading: self.steward_loading,
            steward_saving: self.steward_saving,
            steward_activity_filter: self.steward_activity_filter,
            list_pane_width: self.list_pane_width.unwrap_or(DEFAULT_LIST_PANE_WIDTH),
            create_mode: self.create_mode,
            ai_review_running: self.ai_review_running,
            ai_draft_running: self.ai_draft_running,
            drafted_pr_proposal: self.drafted_pr_proposal.clone(),
            pending_merge: self.pending_merge.clone(),
            pending_fork_preview: self.pending_fork_preview.clone(),
        }
    }

    fn handle_nsh_command(&mut self, cmd: ForgeHubCommand, cx: &mut Context<Self>) {
        match cmd {
            ForgeHubCommand::Refresh => self.refresh(cx),
            ForgeHubCommand::SetAllProjectsScope(all) => self.toggle_all_projects_scope(all, cx),
            ForgeHubCommand::SelectWorkspace(ws_id) => {
                let workspace_changed = self.workspace_id.as_ref() != Some(&ws_id);
                self.all_projects_scope = false;
                self.pr_next_cursor = None;
                self.issue_next_cursor = None;
                if workspace_changed {
                    self.clear_workspace_selections();
                }
                self.activate(Some(ws_id), None, false, cx);
                self.emit_persisted_state(cx);
            }
            ForgeHubCommand::OpenProjectFolder => {
                cx.emit(ForgeHubEvent::RequestOpenProjectFolder);
            }
            ForgeHubCommand::SelectTab(tab) => self.select_tab(tab, cx),
            ForgeHubCommand::SelectStateFilter(state) => self.select_filter(&state, cx),
            ForgeHubCommand::ToggleQuickFilter(filter) => self.toggle_quick_filter(filter, cx),
            ForgeHubCommand::ApplySearch(query) => {
                self.search_query = query.trim().to_string();
                self.load_active_tab(None, false, cx);
            }
            ForgeHubCommand::ClearSearch => {
                if !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.load_active_tab(None, false, cx);
                }
            }
            ForgeHubCommand::LoadMore => self.load_more_items(cx),

            ForgeHubCommand::SelectPr(num) => {
                self.select_pr(num, cx);
                self.emit_persisted_state(cx);
            }
            ForgeHubCommand::OpenLinkedPr(num) => {
                self.tab_explicitly_chosen = true;
                self.active_tab = RepoHubTab::ChangeRequests;
                self.pr_sub_tab = PrSubTab::Overview;
                self.selected_pr_number = Some(num);
                self.create_mode = CreateComposerMode::None;
                self.pending_merge = None;
                self.pending_fork_preview = None;
                self.load_active_tab(Some(num), false, cx);
                self.emit_persisted_state(cx);
            }
            ForgeHubCommand::SelectPrSubTab(tab) => {
                if self.pr_sub_tab != tab {
                    self.pr_sub_tab = tab;
                    self.emit_persisted_state(cx);
                    cx.notify();
                }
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
            ForgeHubCommand::ReplyReviewThread {
                pr_number,
                thread_id,
                body,
            } => self.reply_review_thread(pr_number, thread_id, body, cx),
            ForgeHubCommand::SetReviewThreadResolved {
                pr_number,
                thread_id,
                resolved,
            } => self.set_review_thread_resolved(pr_number, thread_id, resolved, cx),
            ForgeHubCommand::HandoffAddressReview => self.handoff_address_review(cx),
            ForgeHubCommand::HandoffResolveConflicts => self.handoff_resolve_conflicts(cx),
            ForgeHubCommand::RunDeepAiPrReview { deep_multi_expert } => {
                self.run_deep_ai_pr_review(deep_multi_expert, cx);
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
            ForgeHubCommand::UpdatePrMetadata {
                pr_number,
                title,
                body,
                add_labels,
                remove_labels,
                add_assignees,
                remove_assignees,
            } => self.update_pr_metadata(
                pr_number,
                title,
                body,
                add_labels,
                remove_labels,
                add_assignees,
                remove_assignees,
                cx,
            ),
            ForgeHubCommand::StartPrPreview {
                confirmed_external_fork,
            } => self.start_pr_preview(confirmed_external_fork, cx),
            ForgeHubCommand::CancelForkPreviewModal => {
                self.pending_fork_preview = None;
                cx.notify();
            }
            ForgeHubCommand::TeardownPrPreview => self.teardown_pr_preview(cx),

            ForgeHubCommand::SelectIssue(num) => {
                self.select_issue(num, cx);
                self.emit_persisted_state(cx);
            }
            ForgeHubCommand::OpenLinkedIssue(num) => {
                self.tab_explicitly_chosen = true;
                self.active_tab = RepoHubTab::Issues;
                self.state_filter =
                    normalize_state_filter_for_tab(RepoHubTab::Issues, &self.state_filter);
                self.selected_issue_number = Some(num);
                self.create_mode = CreateComposerMode::None;
                self.pending_merge = None;
                self.pending_fork_preview = None;
                self.load_active_tab(Some(num), false, cx);
                self.emit_persisted_state(cx);
            }
            ForgeHubCommand::SubmitIssueComment { body } => self.submit_issue_comment(body, cx),
            ForgeHubCommand::UpdateIssueMetadata {
                issue_number,
                title,
                body,
                add_labels,
                remove_labels,
                add_assignees,
                remove_assignees,
            } => self.update_issue_metadata(
                issue_number,
                title,
                body,
                add_labels,
                remove_labels,
                add_assignees,
                remove_assignees,
                cx,
            ),
            ForgeHubCommand::SetIssueState {
                issue_number,
                closed,
            } => self.set_issue_state(issue_number, closed, cx),
            ForgeHubCommand::WorkOnSelectedIssue => self.work_on_selected_issue(cx),
            ForgeHubCommand::DispatchSelectedIssueToBot => self.dispatch_selected_issue_to_bot(cx),

            ForgeHubCommand::SelectCiRun(run_id) => {
                self.select_ci_run_inner(run_id, false, cx);
                self.emit_persisted_state(cx);
            }
            ForgeHubCommand::SetCiStatusFilter(status) => {
                if self.ci_status_filter != status {
                    self.ci_status_filter = status;
                    self.emit_persisted_state(cx);
                    cx.notify();
                }
            }
            ForgeHubCommand::SetCiWorkflowFilter(workflow) => {
                let normalized = workflow
                    .map(|w| w.trim().to_string())
                    .filter(|w| !w.is_empty());
                if self.ci_workflow_filter != normalized {
                    self.ci_workflow_filter = normalized;
                    self.emit_persisted_state(cx);
                    cx.notify();
                }
            }
            ForgeHubCommand::ResetCiFilters => {
                if self.ci_status_filter != CiStatusFilter::All || self.ci_workflow_filter.is_some()
                {
                    self.ci_status_filter = CiStatusFilter::All;
                    self.ci_workflow_filter = None;
                    self.emit_persisted_state(cx);
                    cx.notify();
                }
            }
            ForgeHubCommand::LoadFailedCiLog {
                run_id,
                repo,
                send_to_agent,
            } => {
                self.selected_ci_run_id = Some(run_id);
                self.load_failed_ci_log(run_id, repo, send_to_agent, cx);
                self.emit_persisted_state(cx);
            }
            ForgeHubCommand::RerunCiRun { run_id, repo } => self.rerun_ci_run(run_id, repo, cx),
            ForgeHubCommand::CancelCiRun { run_id, repo } => self.cancel_ci_run(run_id, repo, cx),
            ForgeHubCommand::TriageCiRun { run_id, repo } => {
                self.selected_ci_run_id = Some(run_id);
                self.triage_ci_run(run_id, repo, cx);
                self.emit_persisted_state(cx);
            }
            ForgeHubCommand::OpenDispatchWorkflowModal => {
                self.dispatch_workflow_open = true;
                if self.ci_workflows.is_empty() {
                    self.load_ci_workflows(false, cx);
                }
                cx.notify();
            }
            ForgeHubCommand::CloseDispatchWorkflowModal => {
                self.dispatch_workflow_open = false;
                cx.notify();
            }
            ForgeHubCommand::DispatchWorkflow {
                workflow_id,
                git_ref,
                inputs,
            } => self.dispatch_workflow(workflow_id, git_ref, inputs, cx),

            ForgeHubCommand::SelectRelease(tag) => {
                self.select_release_inner(tag, false, cx);
                self.emit_persisted_state(cx);
            }
            ForgeHubCommand::OpenCreateReleaseDraftModal => {
                self.create_release_draft_open = true;
                cx.notify();
            }
            ForgeHubCommand::CloseCreateReleaseDraftModal => {
                self.create_release_draft_open = false;
                cx.notify();
            }
            ForgeHubCommand::CreateReleaseDraft {
                tag_name,
                target_commitish,
                title,
                notes,
                prerelease,
            } => {
                self.create_release_draft(tag_name, target_commitish, title, notes, prerelease, cx)
            }
            ForgeHubCommand::SelectProjectBoard(board_id) => {
                self.selected_board_id = Some(board_id);
                self.emit_persisted_state(cx);
                cx.notify();
            }
            ForgeHubCommand::MoveProjectItemStatus {
                board_id,
                item_id,
                field_id,
                option_id,
                target_column_name,
            } => self.move_project_item_status(
                board_id,
                item_id,
                field_id,
                option_id,
                target_column_name,
                cx,
            ),
            ForgeHubCommand::CreateProjectDraftIssue {
                board_id,
                title,
                body,
                status_field_id,
                status_option_id,
            } => self.create_project_draft_issue(
                board_id,
                title,
                body,
                status_field_id,
                status_option_id,
                cx,
            ),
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

            ForgeHubCommand::RefreshLocalGit => {
                self.refresh_available_workspaces(false, cx);
                self.load_local_git_state(false, cx);
            }
            ForgeHubCommand::SelectGitHistoryScope {
                all_branches,
                ref_name,
            } => {
                self.git_history_all_branches = all_branches;
                self.git_history_branch_filter = if all_branches { None } else { ref_name };
                self.selected_commit_hash = None;
                self.selected_commit_detail = None;
                self.load_local_git_state(false, cx);
                self.emit_persisted_state(cx);
            }
            ForgeHubCommand::SearchGitHistory(query) => {
                self.git_history_search = query.trim().to_string();
                self.selected_commit_hash = None;
                self.selected_commit_detail = None;
                self.load_local_git_state(false, cx);
            }
            ForgeHubCommand::LoadMoreGitHistory => {
                if self.git_history_has_more && !self.git_loading && !self.loading_more {
                    self.load_local_git_state(true, cx);
                }
            }
            ForgeHubCommand::SelectGitCommit(hash) => {
                self.select_git_commit(hash, cx);
                self.emit_persisted_state(cx);
            }
            ForgeHubCommand::CheckoutGitBranch(name) => self.checkout_git_branch(name, cx),
            ForgeHubCommand::CreateGitBranch {
                name,
                base_ref,
                checkout,
            } => self.create_git_branch(name, base_ref, checkout, cx),
            ForgeHubCommand::RenameGitBranch { old_name, new_name } => {
                self.rename_git_branch(old_name, new_name, cx);
            }
            ForgeHubCommand::DeleteGitBranch { name, force } => {
                self.delete_git_branch(name, force, cx);
            }
            ForgeHubCommand::FetchGitRemotes => self.fetch_git_remotes(cx),

            ForgeHubCommand::BindRepoSteward {
                bot_id,
                also_grant_project,
                policy,
                poll_interval_secs,
                daily_budget_micro_usd,
                max_concurrent_workers,
            } => self.bind_repo_steward(
                bot_id,
                also_grant_project,
                policy,
                poll_interval_secs,
                daily_budget_micro_usd,
                max_concurrent_workers,
                cx,
            ),
            ForgeHubCommand::CreateAndBindRepoSteward {
                also_grant_project,
                policy,
                poll_interval_secs,
                daily_budget_micro_usd,
                max_concurrent_workers,
            } => self.create_and_bind_repo_steward(
                also_grant_project,
                policy,
                poll_interval_secs,
                daily_budget_micro_usd,
                max_concurrent_workers,
                cx,
            ),
            ForgeHubCommand::UnbindRepoSteward => self.unbind_repo_steward(cx),
            ForgeHubCommand::SetRepoStewardEnabled(enabled) => {
                self.set_repo_steward_enabled(enabled, cx);
            }
            ForgeHubCommand::RefreshSteward => {
                self.refresh_available_workspaces(false, cx);
                self.load_steward_state(true, cx);
            }
            ForgeHubCommand::OpenGitHubAppModal => {
                self.github_app_modal_open = true;
                self.github_app_error = None;
                cx.notify();
            }
            ForgeHubCommand::CloseGitHubAppModal => {
                if !self.github_app_saving {
                    self.github_app_modal_open = false;
                    self.github_app_error = None;
                    cx.notify();
                }
            }
            ForgeHubCommand::SaveGitHubAppProfile {
                host,
                app_id,
                private_key_path,
                private_key_pem,
            } => self.save_github_app_profile(host, app_id, private_key_path, private_key_pem, cx),
            ForgeHubCommand::DeleteGitHubAppProfile { profile_id } => {
                self.delete_github_app_profile(profile_id, cx);
            }
            ForgeHubCommand::SelectStewardGitHubApp { profile_id } => {
                self.select_steward_github_app(profile_id, cx);
            }
            ForgeHubCommand::SelectStewardInheritedCli => {
                self.select_steward_inherited_cli(cx);
            }
            ForgeHubCommand::AcceptStewardOffer { bot_id, offer_id } => {
                self.accept_steward_offer(bot_id, offer_id, cx);
            }
            ForgeHubCommand::OpenLinkedSession(session_id) => {
                cx.emit(ForgeHubEvent::OpenSession { session_id });
            }
            ForgeHubCommand::SetStewardActivityFilter(filter) => {
                if self.steward_activity_filter != filter {
                    self.steward_activity_filter = filter;
                    self.emit_persisted_state(cx);
                    cx.notify();
                }
            }
            ForgeHubCommand::SetListPaneWidth(width) => {
                if width.is_finite() {
                    let clamped = width.clamp(MIN_LIST_PANE_WIDTH, MAX_LIST_PANE_WIDTH);
                    let next = if (clamped - DEFAULT_LIST_PANE_WIDTH).abs() < 0.5 {
                        None
                    } else {
                        Some(clamped)
                    };
                    if self.list_pane_width != next {
                        self.list_pane_width = next;
                        self.emit_persisted_state(cx);
                        cx.notify();
                    }
                }
            }

            ForgeHubCommand::OpenCreateModal(mode) => {
                self.create_mode = mode;
                self.error_message = None;
                if mode == CreateComposerMode::CreatePr {
                    self.ensure_conventions_loaded(cx);
                }
                cx.notify();
            }
            ForgeHubCommand::CloseCreateModal => {
                self.create_mode = CreateComposerMode::None;
                cx.notify();
            }
            ForgeHubCommand::DraftPrWithAi => self.draft_pr_with_ai(cx),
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

    fn load_steward_state(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            self.steward_binding = None;
            self.steward_runs.clear_cow();
            self.steward_workflows.clear_cow();
            self.steward_pending_offers.clear_cow();
            self.steward_active_worker_count = 0;
            self.steward_quota_resume_at_ms = None;
            self.steward_repo_key = None;
            self.steward_loading = false;
            cx.notify();
            return;
        };
        let repo_key = repo.repo_key();
        if !force
            && self
                .steward_repo_key
                .as_deref()
                .is_some_and(|existing| existing.eq_ignore_ascii_case(&repo_key))
            && !self.steward_loading
        {
            return;
        }
        self.steward_repo_key = Some(repo_key.clone());
        self.steward_loading = true;
        self.steward_seq = self.steward_seq.saturating_add(1);
        let seq = self.steward_seq;
        let backend = self.backend.clone();
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let (stewards_res, runs_res, workflows_res, bots_res, app_profiles_res) =
                future::join5(
                    backend.forge().list_repo_stewards(),
                    backend
                        .forge()
                        .list_automation_runs(Some(repo_key.clone()), 50),
                    backend
                        .forge()
                        .list_steward_workflows(Some(repo_key.clone()), false, 30),
                    backend.bot().list_bots(false),
                    backend.forge().list_github_app_profiles(),
                )
                .await;

            let binding_res = stewards_res
                .map(|list| find_repo_steward_binding(&list, &repo_key).cloned())
                .map_err(|err| err.message);
            let runs = runs_res.unwrap_or_default();
            let workflows = workflows_res.unwrap_or_default();
            let app_profiles_res = app_profiles_res.map_err(|err| err.message);

            let (pending_offers, active_worker_count, quota_resume_at_ms) =
                if let Ok(Some(ref bound)) = binding_res {
                    match backend.bot().get_bot_status(bound.bot_id.clone()).await {
                        Ok(status) => (
                            extract_repo_steward_pending_offers(
                                &bound.bot_id,
                                &bound.repo_key,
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

            let mut bots: Vec<ForgeStewardBotOption> = bots_res
                .unwrap_or_default()
                .into_iter()
                .map(|bot| ForgeStewardBotOption {
                    id: bot.id,
                    name: bot.name,
                    slug: bot.slug,
                    avatar: bot.avatar,
                    paused: bot.paused,
                    is_repo_steward_template: bot.template_id == Some(BotTemplateId::RepoSteward),
                })
                .collect();
            bots.sort_by(|a, b| {
                b.is_repo_steward_template
                    .cmp(&a.is_repo_steward_template)
                    .then_with(|| a.paused.cmp(&b.paused))
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });
            (
                binding_res,
                runs,
                workflows,
                pending_offers,
                active_worker_count,
                quota_resume_at_ms,
                bots,
                app_profiles_res,
            )
        });

        self._steward_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                if view.steward_seq != seq {
                    return;
                }
                view.steward_loading = false;
                view.snapshot_now_ms = unix_timestamp_ms();
                if let Ok((
                    binding_res,
                    runs,
                    workflows,
                    pending_offers,
                    active_worker_count,
                    quota_resume_at_ms,
                    bots,
                    app_profiles_res,
                )) = outcome
                {
                    let loaded_binding_ok = binding_res.is_ok();
                    apply_steward_binding_refresh(
                        &mut view.steward_binding,
                        &mut view.pending_steward_auth_identity,
                        &mut view.error_message,
                        binding_res,
                    );
                    view.steward_runs = PtrEqArc::new(runs);
                    view.steward_workflows = PtrEqArc::new(workflows);
                    if loaded_binding_ok {
                        view.steward_pending_offers = PtrEqArc::new(pending_offers);
                        view.steward_active_worker_count = active_worker_count;
                        view.steward_quota_resume_at_ms = quota_resume_at_ms;
                    }
                    view.steward_bots = PtrEqArc::new(bots);
                    match app_profiles_res {
                        Ok(app_profiles) => view.github_app_profiles = PtrEqArc::new(app_profiles),
                        Err(err) if view.error_message.is_none() => {
                            view.error_message = Some(err);
                        }
                        Err(_) => {}
                    }
                }
                cx.notify();
            });
        }));
    }

    fn accept_steward_offer(&mut self, bot_id: BotId, offer_id: String, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        self.steward_saving = true;
        self.error_message = None;
        self.notice_message = None;
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .accept_offer(bot_id, offer_id, None)
                .await
                .map_err(|err| err.message)
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.steward_saving = false;
                match outcome {
                    Ok(Ok(_)) => {
                        let msg = locale::text(
                            "Steward approval accepted and dispatched.",
                            "已批准并触发管家执行。",
                            "已核准並觸發管家執行。",
                        )
                        .to_string();
                        view.notice_message = Some(msg.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: msg,
                            is_error: false,
                        });
                        view.load_steward_state(true, cx);
                    }
                    Ok(Err(message)) => view.error_message = Some(message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn bind_repo_steward(
        &mut self,
        bot_id: BotId,
        also_grant_project: bool,
        policy: RepoAutomationPolicy,
        poll_interval_secs: u32,
        daily_budget_micro_usd: Option<u64>,
        max_concurrent_workers: u32,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let ws_id = self.workspace_id.clone();
        let account_login = self.readiness.as_ref().and_then(|r| r.active_login.clone());
        let auth_identity = self.pending_steward_auth_identity.clone();
        let backend = self.backend.clone();
        self.steward_saving = true;
        self.error_message = None;
        self.notice_message = None;
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let primary_project_id = if also_grant_project {
                if let Some(target_ws) = ws_id.as_ref() {
                    backend
                        .workspace()
                        .list_workspaces()
                        .await
                        .ok()
                        .and_then(|list| {
                            list.into_iter()
                                .find(|entry| &entry.workspace.id == target_ws)
                                .map(|entry| entry.workspace.project_id)
                        })
                } else {
                    None
                }
            } else {
                None
            };
            backend
                .forge()
                .bind_repo_steward(BindRepoStewardInput {
                    repo,
                    bot_id,
                    primary_project_id,
                    primary_workspace_id: if also_grant_project { ws_id } else { None },
                    account_login,
                    auth_identity,
                    also_grant_project,
                    policy: Some(policy),
                    poll_interval_secs: Some(poll_interval_secs),
                    daily_budget_micro_usd,
                    max_concurrent_workers: Some(max_concurrent_workers),
                })
                .await
                .map_err(|err| err.message)
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.steward_saving = false;
                match outcome {
                    Ok(Ok(res)) => {
                        view.steward_binding = Some(res.binding);
                        view.pending_steward_auth_identity = None;
                        let msg = if res.remote_only_mode {
                            locale::text(
                                "Repo Steward saved (remote-only mode).",
                                "仓库管家策略已保存（仅远程模式）。",
                                "倉庫管家策略已儲存（僅遠端模式）。",
                            )
                            .to_string()
                        } else {
                            locale::text(
                                "Repo Steward binding and policy saved.",
                                "仓库管家绑定与策略已保存。",
                                "倉庫管家綁定與策略已儲存。",
                            )
                            .to_string()
                        };
                        view.notice_message = Some(msg.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: msg,
                            is_error: false,
                        });
                        view.load_steward_state(true, cx);
                    }
                    Ok(Err(message)) => view.error_message = Some(message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn create_and_bind_repo_steward(
        &mut self,
        also_grant_project: bool,
        policy: RepoAutomationPolicy,
        poll_interval_secs: u32,
        daily_budget_micro_usd: Option<u64>,
        max_concurrent_workers: u32,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let ws_id = self.workspace_id.clone();
        let account_login = self.readiness.as_ref().and_then(|r| r.active_login.clone());
        let auth_identity = self.pending_steward_auth_identity.clone();
        let backend = self.backend.clone();
        self.steward_saving = true;
        self.error_message = None;
        self.notice_message = None;
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let primary_project_id = if also_grant_project {
                if let Some(target_ws) = ws_id.as_ref() {
                    backend
                        .workspace()
                        .list_workspaces()
                        .await
                        .ok()
                        .and_then(|list| {
                            list.into_iter()
                                .find(|entry| &entry.workspace.id == target_ws)
                                .map(|entry| entry.workspace.project_id)
                        })
                } else {
                    None
                }
            } else {
                None
            };
            let allowed_project_ids = primary_project_id.iter().cloned().collect();
            let bot = backend
                .bot()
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
                    allowed_project_ids,
                    skill_project_ids: Vec::new(),
                    memory_config: None,
                    look_around: None,
                })
                .await
                .map_err(|err| err.message)?;

            let bind_outcome = backend
                .forge()
                .bind_repo_steward(BindRepoStewardInput {
                    repo,
                    bot_id: bot.id,
                    primary_project_id,
                    primary_workspace_id: if also_grant_project { ws_id } else { None },
                    account_login,
                    auth_identity,
                    also_grant_project,
                    policy: Some(policy),
                    poll_interval_secs: Some(poll_interval_secs),
                    daily_budget_micro_usd,
                    max_concurrent_workers: Some(max_concurrent_workers),
                })
                .await
                .map_err(|err| err.message)?;
            Ok::<_, String>((bot.name, bind_outcome))
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.steward_saving = false;
                match outcome {
                    Ok(Ok((bot_name, res))) => {
                        view.steward_binding = Some(res.binding);
                        view.pending_steward_auth_identity = None;
                        let msg = crate::locale::text_filled(
                            "Created and assigned {name} as Repo Steward.",
                            "已创建并指派「{name}」为仓库管家。",
                            "已建立並指派「{name}」為倉庫管家。",
                            &[("name", bot_name)],
                        );
                        view.notice_message = Some(msg.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: msg,
                            is_error: false,
                        });
                        view.load_steward_state(true, cx);
                    }
                    Ok(Err(message)) => view.error_message = Some(message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn unbind_repo_steward(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let backend = self.backend.clone();
        self.steward_saving = true;
        self.error_message = None;
        self.notice_message = None;
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .forge()
                .unbind_repo_steward(repo.repo_key())
                .await
                .map_err(|err| err.message)
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.steward_saving = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.steward_binding = None;
                        view.pending_steward_auth_identity = None;
                        let msg = locale::text(
                            "Repo Steward unbound from this repository.",
                            "已解除当前仓库的管家绑定。",
                            "已解除目前儲存庫的管家綁定。",
                        )
                        .to_string();
                        view.notice_message = Some(msg.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: msg,
                            is_error: false,
                        });
                        view.load_steward_state(true, cx);
                    }
                    Ok(Err(message)) => view.error_message = Some(message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn save_github_app_profile(
        &mut self,
        host: String,
        app_id: u64,
        private_key_path: Option<String>,
        private_key_pem: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let verify_repo = self.repo.clone();
        let existing_binding = self.steward_binding.clone();
        let backend = self.backend.clone();
        self.github_app_saving = true;
        self.github_app_error = None;
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let saved = backend
                .forge()
                .save_github_app_profile(SaveForgeGitHubAppProfileInput {
                    host,
                    app_id,
                    private_key_pem,
                    private_key_path,
                    verify_repo: verify_repo.clone(),
                })
                .await
                .map_err(|err| (err.message, None::<Vec<ForgeGitHubAppProfile>>))?;

            let profiles = backend
                .forge()
                .list_github_app_profiles()
                .await
                .unwrap_or_default();

            let mut updated_binding = None;
            let mut cleared_stale_binding = false;
            let pending_identity =
                if saved.installed_on_repo
                    && let Some(installation_id) = saved.installation_id
                {
                    let identity = StewardAuthIdentity::GitHubApp {
                        app_profile_id: saved.profile.id.clone(),
                        installation_id,
                        bot_login: saved.profile.bot_login.clone(),
                        bot_user_id: saved.profile.bot_user_id,
                    };
                    let target_binding =
                        match existing_binding {
                            Some(binding) => Some(binding),
                            None => match verify_repo.as_ref() {
                                Some(repo) => {
                                    let repo_key = repo.repo_key();
                                    backend.forge().list_repo_stewards().await.ok().and_then(
                                        |list| find_repo_steward_binding(&list, &repo_key).cloned(),
                                    )
                                }
                                None => None,
                            },
                        };
                    if let Some(binding) = target_binding {
                        let stale_repo_key = binding.repo_key.clone();
                        match backend
                            .forge()
                            .bind_repo_steward(BindRepoStewardInput {
                                repo: binding.repo,
                                bot_id: binding.bot_id,
                                primary_project_id: binding.primary_project_id.clone(),
                                primary_workspace_id: binding.primary_workspace_id,
                                account_login: binding.account_login,
                                auth_identity: Some(identity.clone()),
                                also_grant_project: binding.primary_project_id.is_some(),
                                policy: Some(binding.policy),
                                poll_interval_secs: Some(binding.poll_interval_secs),
                                daily_budget_micro_usd: binding.daily_budget_micro_usd,
                                max_concurrent_workers: Some(binding.max_concurrent_workers),
                            })
                            .await
                        {
                            Ok(res) => {
                                updated_binding = Some(res.binding);
                                None
                            }
                            Err(err) if err.code == "bot_not_found" => {
                                let _ = backend.forge().unbind_repo_steward(stale_repo_key).await;
                                cleared_stale_binding = true;
                                Some(identity)
                            }
                            Err(err) => {
                                return Err((err.message, Some(profiles)));
                            }
                        }
                    } else {
                        Some(identity)
                    }
                } else {
                    None
                };

            Ok::<_, (String, Option<Vec<ForgeGitHubAppProfile>>)>((
                saved,
                profiles,
                updated_binding,
                pending_identity,
                cleared_stale_binding,
            ))
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.github_app_saving = false;
                match outcome {
                    Ok(Ok((
                        saved,
                        profiles,
                        updated_binding,
                        pending_identity,
                        cleared_stale_binding,
                    ))) => {
                        let persisted = updated_binding.is_some();
                        view.github_app_profiles = PtrEqArc::new(profiles);
                        view.github_app_modal_open = false;
                        view.github_app_error = None;
                        if let Some(binding) = updated_binding {
                            view.steward_binding = Some(binding);
                            view.pending_steward_auth_identity = None;
                        } else {
                            if cleared_stale_binding {
                                view.steward_binding = None;
                            }
                            if let Some(identity) = pending_identity {
                                view.pending_steward_auth_identity = Some(identity);
                            }
                        }
                        let msg = if cleared_stale_binding {
                            locale::text_filled(
                                "Saved GitHub App {bot}. The previous Repo Steward Bot no longer exists — select a Bot to activate it.",
                                "已验证并保存 GitHub App {bot}。原仓库管家 Bot 已不存在，请重新选择一个 Bot 启用。",
                                "已驗證並儲存 GitHub App {bot}。原倉庫管家 Bot 已不存在，請重新選擇一個 Bot 啟用。",
                                &[("bot", saved.profile.bot_login)],
                            )
                        } else if persisted {
                            locale::text_filled(
                                "Connected GitHub App {bot} for Repo Steward.",
                                "已连接 GitHub App {bot} 作为仓库管家执行身份。",
                                "已連接 GitHub App {bot} 作為倉庫管家執行身份。",
                                &[("bot", saved.profile.bot_login)],
                            )
                        } else if saved.installed_on_repo {
                            locale::text_filled(
                                "Saved and selected {bot}. Click \"Assign Steward\" below to save and activate.",
                                "已保存并暂选 {bot}，点击下方「指派仓库管家」后保存生效。",
                                "已儲存並暫選 {bot}，點擊下方「指派倉庫管家」後儲存生效。",
                                &[("bot", saved.profile.bot_login)],
                            )
                        } else {
                            let repo_name = view
                                .repo
                                .as_ref()
                                .map(|r| r.full_name())
                                .unwrap_or_default();
                            locale::text_filled(
                                "Saved {bot}, but it is not installed on {repo} yet. Install the App on GitHub then click it to activate.",
                                "已保存 {bot}，但尚未安装到 {repo}。请先在 GitHub 安装该 App 后再点击切换。",
                                "已儲存 {bot}，但尚未安裝至 {repo}。請先於 GitHub 安裝該 App 後再點擊切換。",
                                &[("bot", saved.profile.bot_login), ("repo", repo_name)],
                            )
                        };
                        view.notice_message = Some(msg.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: msg,
                            is_error: false,
                        });
                        view.load_steward_state(true, cx);
                    }
                    Ok(Err((message, refreshed_profiles))) => {
                        if let Some(profiles) = refreshed_profiles {
                            view.github_app_profiles = PtrEqArc::new(profiles);
                        }
                        view.github_app_error = Some(message);
                    }
                    Err(err) => {
                        view.github_app_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn select_steward_github_app(&mut self, profile_id: String, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let repo_key = repo.repo_key();
        let existing_binding = self.steward_binding.clone();
        let backend = self.backend.clone();
        self.steward_saving = true;
        self.error_message = None;
        self.notice_message = None;
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let resolved = backend
                .forge()
                .resolve_github_app_installation(profile_id, repo)
                .await
                .map_err(|err| err.message)?;
            let identity = StewardAuthIdentity::GitHubApp {
                app_profile_id: resolved.profile.id.clone(),
                installation_id: resolved.installation_id,
                bot_login: resolved.profile.bot_login.clone(),
                bot_user_id: resolved.profile.bot_user_id,
            };
            let target_binding = match existing_binding {
                Some(binding) => Some(binding),
                None => backend
                    .forge()
                    .list_repo_stewards()
                    .await
                    .ok()
                    .and_then(|list| find_repo_steward_binding(&list, &repo_key).cloned()),
            };
            let mut cleared_stale_binding = false;
            let updated_binding = if let Some(binding) = target_binding {
                let stale_repo_key = binding.repo_key.clone();
                match backend
                    .forge()
                    .bind_repo_steward(BindRepoStewardInput {
                        repo: binding.repo,
                        bot_id: binding.bot_id,
                        primary_project_id: binding.primary_project_id.clone(),
                        primary_workspace_id: binding.primary_workspace_id,
                        account_login: binding.account_login,
                        auth_identity: Some(identity.clone()),
                        also_grant_project: binding.primary_project_id.is_some(),
                        policy: Some(binding.policy),
                        poll_interval_secs: Some(binding.poll_interval_secs),
                        daily_budget_micro_usd: binding.daily_budget_micro_usd,
                        max_concurrent_workers: Some(binding.max_concurrent_workers),
                    })
                    .await
                {
                    Ok(res) => Some(res.binding),
                    Err(err) if err.code == "bot_not_found" => {
                        let _ = backend.forge().unbind_repo_steward(stale_repo_key).await;
                        cleared_stale_binding = true;
                        None
                    }
                    Err(err) => return Err(err.message),
                }
            } else {
                None
            };
            Ok::<_, String>((
                resolved.profile.bot_login,
                identity,
                updated_binding,
                cleared_stale_binding,
            ))
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.steward_saving = false;
                match outcome {
                    Ok(Ok((bot_login, identity, updated_binding, cleared_stale_binding))) => {
                        let persisted = updated_binding.is_some();
                        if let Some(binding) = updated_binding {
                            view.steward_binding = Some(binding);
                            view.pending_steward_auth_identity = None;
                        } else {
                            if cleared_stale_binding {
                                view.steward_binding = None;
                            }
                            view.pending_steward_auth_identity = Some(identity);
                        }
                        let msg = if cleared_stale_binding {
                            locale::text_filled(
                                "Selected {bot}. The previous Repo Steward Bot no longer exists — select a Bot to bind.",
                                "已选中 {bot}。原仓库管家 Bot 已不存在，请重新选择一个 Bot 绑定。",
                                "已選中 {bot}。原倉庫管家 Bot 已不存在，請重新選擇一個 Bot 綁定。",
                                &[("bot", bot_login)],
                            )
                        } else if persisted {
                            locale::text_filled(
                                "Repo Steward execution identity switched to {bot}.",
                                "仓库管家执行身份已切换为 {bot}。",
                                "倉庫管家執行身份已切換為 {bot}。",
                                &[("bot", bot_login)],
                            )
                        } else {
                            locale::text_filled(
                                "Selected {bot} as execution identity. Click \"Assign Steward\" below to save and activate.",
                                "已暂选 {bot} 作为执行身份，点击下方「指派仓库管家」后保存生效。",
                                "已暫選 {bot} 作為執行身份，點擊下方「指派倉庫管家」後儲存生效。",
                                &[("bot", bot_login)],
                            )
                        };
                        view.notice_message = Some(msg.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: msg,
                            is_error: false,
                        });
                        if cleared_stale_binding {
                            view.load_steward_state(true, cx);
                        }
                    }
                    Ok(Err(message)) => view.error_message = Some(message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn select_steward_inherited_cli(&mut self, cx: &mut Context<Self>) {
        self.pending_steward_auth_identity = None;
        let Some(binding) = self.steward_binding.clone() else {
            cx.notify();
            return;
        };
        if !binding.auth_identity.is_github_app() {
            cx.notify();
            return;
        }
        let backend = self.backend.clone();
        self.steward_saving = true;
        self.error_message = None;
        self.notice_message = None;
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let stale_repo_key = binding.repo_key.clone();
            match backend
                .forge()
                .bind_repo_steward(BindRepoStewardInput {
                    repo: binding.repo,
                    bot_id: binding.bot_id,
                    primary_project_id: binding.primary_project_id.clone(),
                    primary_workspace_id: binding.primary_workspace_id,
                    account_login: binding.account_login,
                    auth_identity: Some(StewardAuthIdentity::InheritedCli),
                    also_grant_project: binding.primary_project_id.is_some(),
                    policy: Some(binding.policy),
                    poll_interval_secs: Some(binding.poll_interval_secs),
                    daily_budget_micro_usd: binding.daily_budget_micro_usd,
                    max_concurrent_workers: Some(binding.max_concurrent_workers),
                })
                .await
            {
                Ok(res) => Ok(Some(res.binding)),
                Err(err) if err.code == "bot_not_found" => {
                    let _ = backend.forge().unbind_repo_steward(stale_repo_key).await;
                    Ok(None)
                }
                Err(err) => Err(err.message),
            }
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.steward_saving = false;
                match outcome {
                    Ok(Ok(binding)) => {
                        let cleared_stale = binding.is_none();
                        view.steward_binding = binding;
                        let msg = locale::text(
                            "Repo Steward switched back to personal gh CLI.",
                            "仓库管家已切回个人 gh CLI 身份。",
                            "倉庫管家已切回個人 gh CLI 身份。",
                        )
                        .to_string();
                        view.notice_message = Some(msg.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: msg,
                            is_error: false,
                        });
                        if cleared_stale {
                            view.load_steward_state(true, cx);
                        }
                    }
                    Ok(Err(message)) => view.error_message = Some(message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn delete_github_app_profile(&mut self, profile_id: String, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        self.steward_saving = true;
        self.error_message = None;
        self.notice_message = None;
        cx.notify();

        let target_id = profile_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .forge()
                .delete_github_app_profile(profile_id)
                .await
                .map_err(|err| err.message)
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.steward_saving = false;
                match outcome {
                    Ok(Ok(_)) => {
                        if view
                            .pending_steward_auth_identity
                            .as_ref()
                            .and_then(StewardAuthIdentity::app_profile_id)
                            == Some(target_id.as_str())
                        {
                            view.pending_steward_auth_identity = None;
                        }
                        let msg = locale::text(
                            "Removed GitHub App profile.",
                            "已移除 GitHub App 配置。",
                            "已移除 GitHub App 設定。",
                        )
                        .to_string();
                        view.notice_message = Some(msg.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: msg,
                            is_error: false,
                        });
                        view.load_steward_state(true, cx);
                    }
                    Ok(Err(message)) => view.error_message = Some(message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn set_repo_steward_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let backend = self.backend.clone();
        self.steward_saving = true;
        self.error_message = None;
        self.notice_message = None;
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .forge()
                .set_repo_steward_enabled(repo.repo_key(), enabled)
                .await
                .map_err(|err| err.message)
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.steward_saving = false;
                match outcome {
                    Ok(Ok(binding)) => {
                        view.steward_binding = binding;
                        let msg = if enabled {
                            locale::text(
                                "Repo Steward resumed.",
                                "仓库管家已恢复运行。",
                                "倉庫管家已恢復執行。",
                            )
                            .to_string()
                        } else {
                            locale::text(
                                "Repo Steward paused.",
                                "仓库管家已暂停运行。",
                                "倉庫管家已暫停執行。",
                            )
                            .to_string()
                        };
                        view.notice_message = Some(msg.clone());
                        cx.emit(ForgeHubEvent::StatusToast {
                            message: msg,
                            is_error: false,
                        });
                    }
                    Ok(Err(message)) => view.error_message = Some(message),
                    Err(err) => view.error_message = Some(err.to_string()),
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
        if all_projects && self.active_tab == RepoHubTab::Branches {
            self.active_tab = RepoHubTab::ChangeRequests;
        }
        self.pr_next_cursor = None;
        self.issue_next_cursor = None;
        self.selected_pr_number = None;
        self.selected_issue_number = None;
        self.load_active_tab(None, false, cx);
        self.emit_persisted_state(cx);
    }

    fn select_tab(&mut self, tab: RepoHubTab, cx: &mut Context<Self>) {
        let was_explicit = self.tab_explicitly_chosen;
        self.tab_explicitly_chosen = true;
        if self.active_tab == tab {
            if !was_explicit {
                self.emit_persisted_state(cx);
            }
            return;
        }
        self.active_tab = tab;
        self.state_filter = normalize_state_filter_for_tab(tab, &self.state_filter);
        self.create_mode = CreateComposerMode::None;
        self.pending_merge = None;
        self.pending_fork_preview = None;
        if tab == RepoHubTab::Automation {
            self.load_steward_state(true, cx);
            cx.notify();
        } else if tab == RepoHubTab::Branches {
            self.load_local_git_state(false, cx);
            cx.notify();
        } else {
            self.load_active_tab(None, false, cx);
        }
        self.emit_persisted_state(cx);
    }

    fn load_local_git_state(&mut self, append_history: bool, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        self.git_seq = self.git_seq.saturating_add(1);
        let seq = self.git_seq;
        if append_history {
            self.loading_more = true;
        } else {
            self.git_loading = true;
        }
        let all_branches = self.git_history_all_branches;
        let ref_name = if all_branches {
            None
        } else {
            self.git_history_branch_filter.clone()
        };
        let before_commit = (!all_branches && append_history)
            .then(|| self.git_history.last().map(|c| c.hash.clone()))
            .flatten();
        let skip = (all_branches && append_history).then_some(self.git_history.len() as u32);
        let query = {
            let trimmed = self.git_history_search.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        let backend = self.backend.clone();
        let ws_for_task = ws_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let branch_res = backend.git().git_branch_list(ws_for_task.clone()).await;
            let Ok(branch_list) = branch_res else {
                return Ok::<_, String>(None);
            };
            let mut effective_all_branches = all_branches;
            let mut effective_ref_name = ref_name;
            let mut branch_filter_reset = false;
            if !effective_all_branches
                && let Some(ref target_branch) = effective_ref_name
                && !branch_list
                    .branches
                    .iter()
                    .any(|branch| branch.name == *target_branch)
            {
                effective_all_branches = true;
                effective_ref_name = None;
                branch_filter_reset = true;
            }
            let history = backend
                .git()
                .git_history(GitHistoryRequest {
                    workspace_id: ws_for_task,
                    limit: Some(60),
                    before_commit: if branch_filter_reset {
                        None
                    } else {
                        before_commit
                    },
                    ref_name: effective_ref_name,
                    all_branches: effective_all_branches,
                    skip: if branch_filter_reset { None } else { skip },
                    author: None,
                    query,
                    authored_after_ms: None,
                    authored_before_ms: None,
                })
                .await
                .map_err(|err| err.message)?;
            Ok(Some((branch_list, history, branch_filter_reset)))
        });
        cx.notify();

        self._git_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                if view.git_seq != seq || view.workspace_id.as_ref() != Some(&ws_id) {
                    return;
                }
                view.git_loading = false;
                view.loading_more = false;
                view.git_probed_workspace = Some(ws_id.clone());
                view.snapshot_now_ms = unix_timestamp_ms();
                match outcome {
                    Ok(Ok(Some((branch_list, history, branch_filter_reset)))) => {
                        view.is_git_repo = true;
                        view.git_branches = PtrEqArc::new(branch_list.branches);
                        view.git_remotes = PtrEqArc::new(branch_list.remotes);
                        view.git_history_has_more = history.has_more;
                        if branch_filter_reset {
                            view.git_history_all_branches = true;
                            view.git_history_branch_filter = None;
                        }
                        if append_history && !branch_filter_reset {
                            let new_commits: Vec<_> = history
                                .commits
                                .into_iter()
                                .filter(|commit| {
                                    !view.git_history.iter().any(|c| c.hash == commit.hash)
                                })
                                .collect();
                            if !new_commits.is_empty() {
                                view.git_history.make_mut().extend(new_commits);
                            }
                        } else {
                            view.git_history = PtrEqArc::new(history.commits);
                            if let Some(hash) = view.selected_commit_hash.clone() {
                                if view.git_history.iter().any(|c| c.hash == hash) {
                                    if view
                                        .selected_commit_detail
                                        .as_ref()
                                        .is_none_or(|detail| detail.summary.hash != hash)
                                    {
                                        view.select_git_commit(hash, cx);
                                    }
                                } else {
                                    view.selected_commit_hash = None;
                                    view.selected_commit_detail = None;
                                }
                            }
                        }
                        if view.repo.is_none()
                            && !view.all_projects_scope
                            && !view.tab_explicitly_chosen
                        {
                            view.active_tab = RepoHubTab::Branches;
                        }
                    }
                    Ok(Ok(None)) => {
                        view.is_git_repo = false;
                        view.git_branches.clear_cow();
                        view.git_remotes.clear_cow();
                        view.git_history.clear_cow();
                        view.git_history_has_more = false;
                    }
                    Ok(Err(msg)) => {
                        view.error_message = Some(msg);
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn select_git_commit(&mut self, hash: String, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        if self.selected_commit_hash.as_deref() == Some(hash.as_str())
            && self.selected_commit_detail.is_some()
        {
            return;
        }
        self.selected_commit_hash = Some(hash.clone());
        self.selected_commit_detail = None;
        self.commit_detail_loading = true;
        self.commit_detail_seq = self.commit_detail_seq.saturating_add(1);
        let seq = self.commit_detail_seq;
        let backend = self.backend.clone();
        let ws_for_task = ws_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .git()
                .git_commit_detail(GitCommitDetailRequest {
                    workspace_id: ws_for_task,
                    commit_hash: hash,
                    include_patch: false,
                })
                .await
                .map_err(|err| err.message)
        });
        cx.notify();

        self._commit_detail_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                if view.commit_detail_seq != seq || view.workspace_id.as_ref() != Some(&ws_id) {
                    return;
                }
                view.commit_detail_loading = false;
                match outcome {
                    Ok(Ok(detail)) => view.selected_commit_detail = Some(PtrEqArc::new(detail)),
                    Ok(Err(msg)) => view.error_message = Some(msg),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn checkout_git_branch(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        if self.git_mutating {
            return;
        }
        self.git_mutating = true;
        self.error_message = None;
        let backend = self.backend.clone();
        let branch_label = name.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .git()
                .git_branch_checkout(MutationRequest::new(GitBranchCheckoutRequest {
                    workspace_id: ws_id,
                    name,
                }))
                .await
                .map_err(|err| err.message)
        });
        cx.notify();
        self._git_mutation_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.git_mutating = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.notice_message = Some(format!(
                            "{} {}",
                            locale::text("Switched to branch", "已切换到分支", "已切換至分支"),
                            branch_label
                        ));
                        view.load_local_git_state(false, cx);
                        view.refresh_available_workspaces(false, cx);
                    }
                    Ok(Err(msg)) => view.error_message = Some(msg),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn create_git_branch(
        &mut self,
        name: String,
        base_ref: Option<String>,
        checkout: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        if self.git_mutating {
            return;
        }
        self.git_mutating = true;
        self.error_message = None;
        let backend = self.backend.clone();
        let branch_label = name.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .git()
                .git_branch_create(MutationRequest::new(GitBranchCreateRequest {
                    workspace_id: ws_id,
                    name,
                    base_ref,
                    checkout,
                }))
                .await
                .map_err(|err| err.message)
        });
        cx.notify();
        self._git_mutation_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.git_mutating = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.notice_message = Some(format!(
                            "{} {}",
                            locale::text("Created branch", "已创建分支", "已建立分支"),
                            branch_label
                        ));
                        view.load_local_git_state(false, cx);
                        view.refresh_available_workspaces(false, cx);
                    }
                    Ok(Err(msg)) => view.error_message = Some(msg),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn rename_git_branch(&mut self, old_name: String, new_name: String, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        if self.git_mutating {
            return;
        }
        self.git_mutating = true;
        self.error_message = None;
        let backend = self.backend.clone();
        let old_label = old_name.clone();
        let new_label = new_name.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .git()
                .git_branch_rename(MutationRequest::new(GitBranchRenameRequest {
                    workspace_id: ws_id,
                    old_name,
                    new_name,
                }))
                .await
                .map_err(|err| err.message)
        });
        cx.notify();
        self._git_mutation_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.git_mutating = false;
                match outcome {
                    Ok(Ok(_)) => {
                        if view.git_history_branch_filter.as_deref() == Some(old_label.as_str()) {
                            view.git_history_branch_filter = Some(new_label.clone());
                            view.emit_persisted_state(cx);
                        }
                        view.notice_message = Some(format!(
                            "{} {}",
                            locale::text(
                                "Renamed branch to",
                                "已将分支重命名为",
                                "已將分支重新命名為"
                            ),
                            new_label
                        ));
                        view.load_local_git_state(false, cx);
                    }
                    Ok(Err(msg)) => view.error_message = Some(msg),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn delete_git_branch(&mut self, name: String, force: bool, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        if self.git_mutating {
            return;
        }
        self.git_mutating = true;
        self.error_message = None;
        let backend = self.backend.clone();
        let branch_label = name.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .git()
                .git_branch_delete(MutationRequest::new(GitBranchDeleteRequest {
                    workspace_id: ws_id,
                    name,
                    force,
                }))
                .await
                .map_err(|err| err.message)
        });
        cx.notify();
        self._git_mutation_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.git_mutating = false;
                match outcome {
                    Ok(Ok(_)) => {
                        if view.git_history_branch_filter.as_deref() == Some(branch_label.as_str())
                        {
                            view.git_history_all_branches = true;
                            view.git_history_branch_filter = None;
                            view.emit_persisted_state(cx);
                        }
                        view.notice_message = Some(format!(
                            "{} {}",
                            locale::text("Deleted branch", "已删除分支", "已刪除分支"),
                            branch_label
                        ));
                        view.load_local_git_state(false, cx);
                    }
                    Ok(Err(msg)) => view.error_message = Some(msg),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn fetch_git_remotes(&mut self, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        if self.git_mutating {
            return;
        }
        self.git_mutating = true;
        self.error_message = None;
        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .git()
                .git_remote_action(MutationRequest::new(GitRemoteActionRequest {
                    workspace_id: ws_id,
                    kind: GitRemoteActionKind::Fetch,
                    remote: None,
                    branch: None,
                    pull_strategy: None,
                }))
                .await
                .map_err(|err| err.message)
        });
        cx.notify();
        self._git_mutation_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.git_mutating = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.notice_message = Some(
                            locale::text("Fetched remotes", "已拉取远程分支", "已拉取遠端分支")
                                .to_string(),
                        );
                        view.load_local_git_state(false, cx);
                    }
                    Ok(Err(msg)) => view.error_message = Some(msg),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn select_filter(&mut self, state: &str, cx: &mut Context<Self>) {
        let normalized = normalize_state_filter_for_tab(self.active_tab, state);
        if self.state_filter == normalized {
            return;
        }
        self.state_filter = normalized;
        self.load_active_tab(None, false, cx);
        self.emit_persisted_state(cx);
    }

    fn toggle_quick_filter(&mut self, filter: PrQuickFilter, cx: &mut Context<Self>) {
        self.quick_filter = if self.quick_filter == Some(filter) {
            None
        } else {
            Some(filter)
        };
        self.load_active_tab(None, false, cx);
        self.emit_persisted_state(cx);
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
        let cache_key = self.current_list_cache_key(&ws_id, active_tab);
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

        self.load_seq = self.load_seq.saturating_add(1);
        let seq = self.load_seq;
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
                            author: None,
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
                if view.load_seq != seq {
                    return;
                }
                view.loading_more = false;
                let now_ms = unix_timestamp_ms();
                view.snapshot_now_ms = now_ms;
                match outcome {
                    Ok(Ok((Some((more_prs, next)), _))) => {
                        let new_prs: Vec<_> = more_prs
                            .into_iter()
                            .filter(|pr| {
                                !view.prs.iter().any(|existing| {
                                    existing.repo.repo_key() == pr.repo.repo_key()
                                        && existing.number == pr.number
                                })
                            })
                            .collect();
                        if !new_prs.is_empty() {
                            view.prs.make_mut().extend(new_prs);
                        }
                        view.pr_next_cursor = next;
                        view.store_list_cache(
                            cache_key,
                            CachedListPayload::ChangeRequests {
                                items: view.prs.clone(),
                                next_cursor: view.pr_next_cursor.clone(),
                            },
                            now_ms,
                        );
                    }
                    Ok(Ok((_, Some((more_issues, next))))) => {
                        let new_issues: Vec<_> = more_issues
                            .into_iter()
                            .filter(|issue| {
                                !view.issues.iter().any(|existing| {
                                    existing.repo.repo_key() == issue.repo.repo_key()
                                        && existing.number == issue.number
                                })
                            })
                            .collect();
                        if !new_issues.is_empty() {
                            view.issues.make_mut().extend(new_issues);
                        }
                        view.issue_next_cursor = next;
                        view.store_list_cache(
                            cache_key,
                            CachedListPayload::Issues {
                                items: view.issues.clone(),
                                next_cursor: view.issue_next_cursor.clone(),
                            },
                            now_ms,
                        );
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
        self.select_pr_inner(pr_number, false, cx);
    }

    fn select_pr_inner(&mut self, pr_number: u64, force_refresh: bool, cx: &mut Context<Self>) {
        self.selected_pr_number = Some(pr_number);
        self.pending_merge = None;
        self.pending_fork_preview = None;
        self.selected_log_tail = None;
        self.log_loading = false;

        let summary = self.prs.iter().find(|p| p.number == pr_number).cloned();
        let repo = summary
            .as_ref()
            .map(|p| p.repo.clone())
            .or_else(|| self.repo.clone());
        let repo_key = repo.as_ref().map(ForgeRepoRef::repo_key);
        let summary_head_sha = summary
            .as_ref()
            .map(|p| p.head_sha.clone())
            .filter(|s| !s.is_empty());

        let now_ms = unix_timestamp_ms();
        self.snapshot_now_ms = now_ms;

        // 1) Check in-memory PR detail + drafts cache.
        let cached_detail = repo_key
            .as_ref()
            .and_then(|rk| self.pr_detail_cache.get(&(rk.clone(), pr_number)).cloned());

        let mut need_detail_fetch = true;
        if let Some(cached) = cached_detail.as_ref() {
            self.selected_pr_detail = Some(cached.detail.clone());
            self.selected_pr_drafts = cached.drafts.clone();
            self.detail_loading = false;
            let age_ms = now_ms.saturating_sub(cached.fetched_at_ms);
            let sha_unchanged = summary_head_sha
                .as_deref()
                .is_none_or(|sha| sha == cached.detail.summary.head_sha);
            if !force_refresh && sha_unchanged && age_ms < DETAIL_FRESH_TTL_MS {
                need_detail_fetch = false;
                self.detail_refreshing = false;
                self._detail_task = None;
            } else {
                self.detail_refreshing = true;
            }
        } else {
            // Never leave the previous PR's detail body stuck on screen.
            self.selected_pr_detail = None;
            self.selected_pr_drafts.clear_cow();
            self.detail_loading = true;
            self.detail_refreshing = false;
        }

        // 2) Check commit-addressed PR diff cache.
        let known_sha = summary_head_sha.or_else(|| {
            cached_detail
                .as_ref()
                .map(|c| c.detail.summary.head_sha.clone())
                .filter(|s| !s.is_empty())
        });
        let cached_diff = match (repo_key.as_ref(), known_sha.as_ref()) {
            (Some(rk), Some(sha)) => self
                .pr_diff_cache
                .get(&(rk.clone(), pr_number, sha.clone()))
                .cloned(),
            _ => None,
        };

        let mut diff_started = false;
        if let Some(diff) = cached_diff {
            self.selected_pr_diff = diff;
            self.diff_loading = false;
            self._diff_task = None;
            diff_started = true;
        } else {
            self.selected_pr_diff.clear_cow();
            if repo.is_some() {
                self.fetch_pr_diff(pr_number, repo.clone(), known_sha.clone(), cx);
                diff_started = true;
            } else {
                self.diff_loading = true;
            }
        }

        cx.notify();

        if !need_detail_fetch {
            return;
        }

        self.detail_seq = self.detail_seq.saturating_add(1);
        let detail_seq = self.detail_seq;
        let ws_id = self.workspace_id.clone();
        let backend = self.backend.clone();
        let repo_for_detail = repo.clone();
        let repo_key_for_drafts = repo_key.clone();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let detail_fut = backend.forge().get_change_request_detail(
                ws_id.clone(),
                repo_for_detail.clone(),
                pr_number,
            );
            if let Some(rk) = repo_key_for_drafts {
                let drafts_fut = backend.forge().list_review_drafts(rk, pr_number);
                let (detail_res, drafts_res) = future::join(detail_fut, drafts_fut).await;
                let detail = detail_res.map_err(|err| err.message)?;
                let drafts = drafts_res.unwrap_or_default();
                Ok::<_, String>((detail, drafts))
            } else {
                let detail = detail_fut.await.map_err(|err| err.message)?;
                let drafts = backend
                    .forge()
                    .list_review_drafts(detail.summary.repo.repo_key(), pr_number)
                    .await
                    .unwrap_or_default();
                Ok::<_, String>((detail, drafts))
            }
        });

        self._detail_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                if view.detail_seq != detail_seq {
                    return;
                }
                view.detail_loading = false;
                view.detail_refreshing = false;
                let finished_at_ms = unix_timestamp_ms();
                view.snapshot_now_ms = finished_at_ms;
                match outcome {
                    Ok(Ok((detail, drafts))) => {
                        let detail_repo = detail.summary.repo.clone();
                        let rk = detail_repo.repo_key();
                        let sha = detail.summary.head_sha.clone();
                        if view.pr_detail_cache.len() >= MAX_CACHED_DETAILS
                            && !view.pr_detail_cache.contains_key(&(rk.clone(), pr_number))
                            && let Some(oldest) = view
                                .pr_detail_cache
                                .iter()
                                .min_by_key(|(_, v)| v.fetched_at_ms)
                                .map(|(k, _)| k.clone())
                        {
                            view.pr_detail_cache.remove(&oldest);
                        }
                        let shared_detail = PtrEqArc::new(detail);
                        let shared_drafts = PtrEqArc::new(drafts);
                        view.pr_detail_cache.insert(
                            (rk.clone(), pr_number),
                            CachedPrDetail {
                                detail: shared_detail.clone(),
                                drafts: shared_drafts.clone(),
                                fetched_at_ms: finished_at_ms,
                            },
                        );

                        if view.selected_pr_number == Some(pr_number) {
                            view.selected_pr_detail = Some(shared_detail);
                            view.selected_pr_drafts = shared_drafts;
                            // If diff wasn't started yet or commit SHA changed while viewing,
                            // hydrate from diff cache or fetch the new commit's diff now.
                            let sha_changed = known_sha.as_deref() != Some(sha.as_str());
                            if !diff_started || (sha_changed && !sha.is_empty()) {
                                if let Some(cached_diff) = view
                                    .pr_diff_cache
                                    .get(&(rk, pr_number, sha.clone()))
                                    .cloned()
                                {
                                    view.selected_pr_diff = cached_diff;
                                    view.diff_loading = false;
                                } else {
                                    view.fetch_pr_diff(pr_number, Some(detail_repo), Some(sha), cx);
                                }
                            }
                        }
                    }
                    Ok(Err(message)) => view.error_message = Some(message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn fetch_pr_diff(
        &mut self,
        pr_number: u64,
        repo: Option<ForgeRepoRef>,
        head_sha: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.diff_seq = self.diff_seq.saturating_add(1);
        let diff_seq = self.diff_seq;
        self.diff_loading = true;
        let ws_id = self.workspace_id.clone();
        let backend = self.backend.clone();
        let repo_key = repo.as_ref().map(ForgeRepoRef::repo_key);
        let sha_for_cache = head_sha.clone();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .forge()
                .get_change_request_diff(ws_id, repo, pr_number, head_sha)
                .await
        });

        self._diff_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                if view.diff_seq != diff_seq {
                    return;
                }
                view.diff_loading = false;
                if let Ok(Ok(diff)) = outcome {
                    let shared_diff = PtrEqArc::new(diff);
                    let effective_rk = repo_key.or_else(|| {
                        view.selected_pr_detail
                            .as_ref()
                            .filter(|d| d.summary.number == pr_number)
                            .map(|d| d.summary.repo.repo_key())
                    });
                    let effective_sha = sha_for_cache.or_else(|| {
                        view.selected_pr_detail
                            .as_ref()
                            .filter(|d| d.summary.number == pr_number)
                            .map(|d| d.summary.head_sha.clone())
                            .filter(|s| !s.is_empty())
                    });
                    if let (Some(rk), Some(sha)) = (effective_rk, effective_sha) {
                        if view.pr_diff_cache.len() >= MAX_CACHED_DETAILS {
                            let key_to_drop = view.pr_diff_cache.keys().next().cloned();
                            if let Some(k) = key_to_drop {
                                view.pr_diff_cache.remove(&k);
                            }
                        }
                        view.pr_diff_cache
                            .insert((rk, pr_number, sha), shared_diff.clone());
                    }
                    if view.selected_pr_number == Some(pr_number) {
                        view.selected_pr_diff = shared_diff;
                    }
                }
                cx.notify();
            });
        }));
    }

    fn select_issue(&mut self, issue_number: u64, cx: &mut Context<Self>) {
        self.select_issue_inner(issue_number, false, cx);
    }

    fn select_issue_inner(
        &mut self,
        issue_number: u64,
        force_refresh: bool,
        cx: &mut Context<Self>,
    ) {
        self.selected_issue_number = Some(issue_number);
        let ws_id = self.workspace_id.clone();
        let repo = self
            .issues
            .iter()
            .find(|i| i.number == issue_number)
            .map(|i| i.repo.clone())
            .or_else(|| self.repo.clone());
        let repo_key = repo.as_ref().map(ForgeRepoRef::repo_key);
        let now_ms = unix_timestamp_ms();
        self.snapshot_now_ms = now_ms;

        let cached_issue = repo_key.as_ref().and_then(|rk| {
            self.issue_detail_cache
                .get(&(rk.clone(), issue_number))
                .cloned()
        });

        if let Some(cached) = cached_issue {
            self.selected_issue_detail = Some(cached.detail);
            self.detail_loading = false;
            let age_ms = now_ms.saturating_sub(cached.fetched_at_ms);
            if !force_refresh && age_ms < DETAIL_FRESH_TTL_MS {
                self.detail_refreshing = false;
                self._detail_task = None;
                cx.notify();
                return;
            }
            self.detail_refreshing = true;
        } else {
            // Never leave the previous Issue's body stuck on screen.
            self.selected_issue_detail = None;
            self.detail_loading = true;
            self.detail_refreshing = false;
        }

        self.detail_seq = self.detail_seq.saturating_add(1);
        let detail_seq = self.detail_seq;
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
                if view.detail_seq != detail_seq {
                    return;
                }
                view.detail_loading = false;
                view.detail_refreshing = false;
                let finished_at_ms = unix_timestamp_ms();
                view.snapshot_now_ms = finished_at_ms;
                match outcome {
                    Ok(Ok(detail)) => {
                        let rk = detail.summary.repo.repo_key();
                        if view.issue_detail_cache.len() >= MAX_CACHED_DETAILS
                            && !view
                                .issue_detail_cache
                                .contains_key(&(rk.clone(), issue_number))
                            && let Some(oldest) = view
                                .issue_detail_cache
                                .iter()
                                .min_by_key(|(_, v)| v.fetched_at_ms)
                                .map(|(k, _)| k.clone())
                        {
                            view.issue_detail_cache.remove(&oldest);
                        }
                        let shared_detail = PtrEqArc::new(detail);
                        view.issue_detail_cache.insert(
                            (rk, issue_number),
                            CachedIssueDetail {
                                detail: shared_detail.clone(),
                                fetched_at_ms: finished_at_ms,
                            },
                        );
                        if view.selected_issue_number == Some(issue_number) {
                            view.selected_issue_detail = Some(shared_detail);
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
        for f in self.selected_pr_diff.make_mut() {
            if f.path == file_path {
                f.viewed = next_viewed;
            }
        }
        if let Some(cached_files) =
            self.pr_diff_cache
                .get_mut(&(repo_key.clone(), pr_number, head_sha.clone()))
        {
            for f in cached_files.make_mut() {
                if f.path == file_path {
                    f.viewed = next_viewed;
                }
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
        let repo_key_cache = repo_key.clone();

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
                    if let Some(cached) = view.pr_detail_cache.get_mut(&(repo_key_cache, pr_number))
                    {
                        cached.drafts.make_mut().push(draft.clone());
                    }
                    if view.selected_pr_number == Some(pr_number) {
                        view.selected_pr_drafts.make_mut().push(draft);
                    }
                    cx.notify();
                });
            }
        }));
    }

    fn delete_local_review_draft(&mut self, draft_id: String, cx: &mut Context<Self>) {
        self.selected_pr_drafts
            .make_mut()
            .retain(|d| d.id != draft_id);
        if let Some(detail) = self.selected_pr_detail.as_ref()
            && let Some(cached) = self
                .pr_detail_cache
                .get_mut(&(detail.summary.repo.repo_key(), detail.summary.number))
        {
            cached.drafts.make_mut().retain(|d| d.id != draft_id);
        }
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
        let repo_key = input.repo.repo_key();
        let key = format!(
            "review:{repo_key}:{}:{}",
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
                        view.pr_detail_cache.remove(&(repo_key, pr_number));
                        view.notice_message = Some(
                            locale::text("Review submitted", "评审已提交", "評審已提交")
                                .to_string(),
                        );
                        view.select_pr_inner(pr_number, true, cx);
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn reply_review_thread(
        &mut self,
        pr_number: u64,
        thread_id: String,
        body: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = body.trim().to_string();
        if trimmed.is_empty() {
            self.error_message = Some(
                locale::text(
                    "Enter a reply before submitting",
                    "请先输入回复内容再提交",
                    "請先輸入回覆內容再提交",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let Some(repo) = self
            .selected_pr_detail
            .as_ref()
            .filter(|d| d.summary.number == pr_number)
            .map(|d| d.summary.repo.clone())
            .or_else(|| self.repo.clone())
        else {
            return;
        };

        let repo_key = repo.repo_key();
        let key = format!(
            "reply_thread:{repo_key}:{pr_number}:{thread_id}:{}",
            unix_timestamp_ms()
        );
        let input = ReplyReviewThreadInput {
            repo,
            pr_number,
            thread_id,
            body: trimmed,
        };
        self.busy_action = true;
        self.error_message = None;
        cx.notify();

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().reply_review_thread(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.pr_detail_cache.remove(&(repo_key, pr_number));
                        view.notice_message = Some(
                            locale::text("Reply posted", "回复已发送", "回覆已送出").to_string(),
                        );
                        view.select_pr_inner(pr_number, true, cx);
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn set_review_thread_resolved(
        &mut self,
        pr_number: u64,
        thread_id: String,
        resolved: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self
            .selected_pr_detail
            .as_ref()
            .filter(|d| d.summary.number == pr_number)
            .map(|d| d.summary.repo.clone())
            .or_else(|| self.repo.clone())
        else {
            return;
        };

        let repo_key = repo.repo_key();
        let key = format!(
            "resolve_thread:{repo_key}:{pr_number}:{thread_id}:{resolved}:{}",
            unix_timestamp_ms()
        );
        let input = SetReviewThreadResolvedInput {
            repo,
            pr_number,
            thread_id: thread_id.clone(),
            resolved,
        };

        // Optimistically reflect the toggle locally so the thread badge updates instantaneously.
        if let Some(detail_arc) = self
            .selected_pr_detail
            .as_mut()
            .filter(|d| d.summary.number == pr_number)
        {
            let detail = detail_arc.make_mut();
            if let Some(thread) = detail.review_threads.iter_mut().find(|t| t.id == thread_id) {
                thread.is_resolved = resolved;
                detail.summary.unresolved_thread_count = detail
                    .review_threads
                    .iter()
                    .filter(|t| !t.is_resolved)
                    .count() as u32;
            }
        }
        self.busy_action = true;
        self.error_message = None;
        cx.notify();

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().set_review_thread_resolved(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.pr_detail_cache.remove(&(repo_key, pr_number));
                        view.notice_message = Some(
                            if resolved {
                                locale::text("Thread resolved", "讨论已标记解决", "討論已標記解決")
                            } else {
                                locale::text("Thread reopened", "讨论已重新打开", "討論已重新開啟")
                            }
                            .to_string(),
                        );
                        view.select_pr_inner(pr_number, true, cx);
                    }
                    Ok(Err(err)) => {
                        view.error_message = Some(err.message);
                        view.select_pr_inner(pr_number, true, cx);
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                        view.select_pr_inner(pr_number, true, cx);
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
        let repo_key = confirm.repo.repo_key();
        let pr_number = confirm.pr_number;
        let input = MergeChangeRequestInput {
            repo: confirm.repo,
            pr_number,
            method: confirm.method,
            expected_head_sha: confirm.head_sha,
            delete_branch: confirm.delete_branch,
            commit_title: None,
            commit_message: None,
        };
        let key = format!("merge:{repo_key}:{pr_number}:{}", input.expected_head_sha);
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
                        view.pr_detail_cache.remove(&(repo_key, pr_number));
                        view.invalidate_list_cache_for_tab(RepoHubTab::ChangeRequests);
                        view.notice_message = Some(
                            locale::text("Pull request merged", "PR 已合并", "PR 已合併")
                                .to_string(),
                        );
                        view.load_active_tab(None, true, cx);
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
        let repo_key = detail.summary.repo.repo_key();
        let pr_number = detail.summary.number;
        let input = CloseChangeRequestInput {
            repo: detail.summary.repo.clone(),
            pr_number,
            comment: None,
        };
        let key = format!("close:{repo_key}:{pr_number}:{}", unix_timestamp_ms());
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
                        view.pr_detail_cache.remove(&(repo_key, pr_number));
                        view.invalidate_list_cache_for_tab(RepoHubTab::ChangeRequests);
                        view.notice_message = Some(
                            locale::text("Pull request closed", "PR 已关闭", "PR 已關閉")
                                .to_string(),
                        );
                        view.load_active_tab(None, true, cx);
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
                        let msg = crate::locale::text_filled(
                            "Preview worktree ready for PR #{number} at {path}",
                            "PR #{number} 的预览 Worktree 已就绪：{path}",
                            "PR #{number} 的預覽 Worktree 已就緒：{path}",
                            &[
                                ("number", outcome.pr_number.to_string()),
                                ("path", outcome.worktree_path.clone()),
                            ],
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
        let repo_key = detail.summary.repo.repo_key();
        let input = PostCommentInput {
            repo: detail.summary.repo.clone(),
            entity_kind: ForgeEntityKind::Issue,
            entity_number: issue_num,
            body,
        };
        let key = format!("comment:{repo_key}:{issue_num}:{}", unix_timestamp_ms());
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
                        view.issue_detail_cache.remove(&(repo_key, issue_num));
                        view.notice_message = Some(
                            locale::text("Comment posted", "评论已发布", "評論已發佈").to_string(),
                        );
                        view.select_issue_inner(issue_num, true, cx);
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn update_pr_metadata(
        &mut self,
        pr_number: u64,
        title: Option<String>,
        body: Option<String>,
        add_labels: Vec<String>,
        remove_labels: Vec<String>,
        add_assignees: Vec<String>,
        remove_assignees: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self
            .selected_pr_detail
            .as_ref()
            .filter(|d| d.summary.number == pr_number)
            .map(|d| d.summary.repo.clone())
            .or_else(|| {
                self.prs
                    .iter()
                    .find(|p| p.number == pr_number)
                    .map(|p| p.repo.clone())
            })
            .or_else(|| self.repo.clone())
        else {
            return;
        };
        let repo_key = repo.repo_key();
        let active_login = self.readiness.as_ref().and_then(|r| r.active_login.clone());
        let resolved_add_assignees: Vec<String> = add_assignees
            .iter()
            .map(|a| {
                if a.eq_ignore_ascii_case("@me") {
                    active_login.clone().unwrap_or_else(|| a.clone())
                } else {
                    a.trim().trim_start_matches('@').to_string()
                }
            })
            .filter(|a| !a.is_empty())
            .collect();

        // Optimistically reflect edits locally so UI feels instant.
        if let Some(detail_arc) = self
            .selected_pr_detail
            .as_mut()
            .filter(|d| d.summary.number == pr_number)
        {
            let detail = detail_arc.make_mut();
            if let Some(t) = title.as_ref() {
                detail.summary.title = t.clone();
            }
            if let Some(b) = body.as_ref() {
                detail.body = b.clone();
            }
            apply_string_list_delta(&mut detail.labels, &add_labels, &remove_labels);
            apply_string_list_delta(
                &mut detail.assignees,
                &resolved_add_assignees,
                &remove_assignees,
            );
        }
        if let Some(cached) = self.pr_detail_cache.get_mut(&(repo_key.clone(), pr_number)) {
            let detail = cached.detail.make_mut();
            if let Some(t) = title.as_ref() {
                detail.summary.title = t.clone();
            }
            if let Some(b) = body.as_ref() {
                detail.body = b.clone();
            }
            apply_string_list_delta(&mut detail.labels, &add_labels, &remove_labels);
            apply_string_list_delta(
                &mut detail.assignees,
                &resolved_add_assignees,
                &remove_assignees,
            );
        }
        if let Some(t) = title.as_ref()
            && self.prs.iter().any(|p| p.number == pr_number)
            && let Some(summary) = self
                .prs
                .make_mut()
                .iter_mut()
                .find(|p| p.number == pr_number)
        {
            summary.title = t.clone();
        }

        let title_changed = title.is_some();
        let input = UpdateForgeEntityInput {
            repo,
            entity_kind: ForgeEntityKind::Pr,
            number: pr_number,
            title,
            body,
            add_labels,
            remove_labels,
            add_assignees,
            remove_assignees,
        };
        let key = format!("edit_pr:{repo_key}:{pr_number}:{}", unix_timestamp_ms());
        self.busy_action = true;
        self.error_message = None;
        cx.notify();

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().update_forge_entity(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.pr_detail_cache.remove(&(repo_key, pr_number));
                        if title_changed {
                            view.invalidate_list_cache_for_tab(RepoHubTab::ChangeRequests);
                        }
                        view.notice_message = Some(
                            locale::text("Pull request updated", "PR 已更新", "PR 已更新")
                                .to_string(),
                        );
                        view.select_pr_inner(pr_number, true, cx);
                    }
                    Ok(Err(err)) => {
                        view.error_message = Some(err.message);
                        view.select_pr_inner(pr_number, true, cx);
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                        view.select_pr_inner(pr_number, true, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn update_issue_metadata(
        &mut self,
        issue_number: u64,
        title: Option<String>,
        body: Option<String>,
        add_labels: Vec<String>,
        remove_labels: Vec<String>,
        add_assignees: Vec<String>,
        remove_assignees: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self
            .selected_issue_detail
            .as_ref()
            .filter(|d| d.summary.number == issue_number)
            .map(|d| d.summary.repo.clone())
            .or_else(|| {
                self.issues
                    .iter()
                    .find(|i| i.number == issue_number)
                    .map(|i| i.repo.clone())
            })
            .or_else(|| self.repo.clone())
        else {
            return;
        };
        let repo_key = repo.repo_key();
        let active_login = self.readiness.as_ref().and_then(|r| r.active_login.clone());
        let resolved_add_assignees: Vec<String> = add_assignees
            .iter()
            .map(|a| {
                if a.eq_ignore_ascii_case("@me") {
                    active_login.clone().unwrap_or_else(|| a.clone())
                } else {
                    a.trim().trim_start_matches('@').to_string()
                }
            })
            .filter(|a| !a.is_empty())
            .collect();

        // Optimistically update issue detail, cache, and master list summary.
        if let Some(detail_arc) = self
            .selected_issue_detail
            .as_mut()
            .filter(|d| d.summary.number == issue_number)
        {
            let detail = detail_arc.make_mut();
            if let Some(t) = title.as_ref() {
                detail.summary.title = t.clone();
            }
            if let Some(b) = body.as_ref() {
                detail.body = b.clone();
            }
            apply_string_list_delta(&mut detail.summary.labels, &add_labels, &remove_labels);
            apply_string_list_delta(
                &mut detail.summary.assignees,
                &resolved_add_assignees,
                &remove_assignees,
            );
        }
        if let Some(cached) = self
            .issue_detail_cache
            .get_mut(&(repo_key.clone(), issue_number))
        {
            let detail = cached.detail.make_mut();
            if let Some(t) = title.as_ref() {
                detail.summary.title = t.clone();
            }
            if let Some(b) = body.as_ref() {
                detail.body = b.clone();
            }
            apply_string_list_delta(&mut detail.summary.labels, &add_labels, &remove_labels);
            apply_string_list_delta(
                &mut detail.summary.assignees,
                &resolved_add_assignees,
                &remove_assignees,
            );
        }
        if self.issues.iter().any(|i| i.number == issue_number)
            && let Some(summary) = self
                .issues
                .make_mut()
                .iter_mut()
                .find(|i| i.number == issue_number)
        {
            if let Some(t) = title.as_ref() {
                summary.title = t.clone();
            }
            apply_string_list_delta(&mut summary.labels, &add_labels, &remove_labels);
            apply_string_list_delta(
                &mut summary.assignees,
                &resolved_add_assignees,
                &remove_assignees,
            );
        }

        let input = UpdateForgeEntityInput {
            repo,
            entity_kind: ForgeEntityKind::Issue,
            number: issue_number,
            title,
            body,
            add_labels,
            remove_labels,
            add_assignees,
            remove_assignees,
        };
        let key = format!(
            "edit_issue:{repo_key}:{issue_number}:{}",
            unix_timestamp_ms()
        );
        self.busy_action = true;
        self.error_message = None;
        cx.notify();

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().update_forge_entity(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.issue_detail_cache.remove(&(repo_key, issue_number));
                        view.invalidate_list_cache_for_tab(RepoHubTab::Issues);
                        view.notice_message = Some(
                            locale::text("Issue updated", "议题已更新", "議題已更新").to_string(),
                        );
                        view.select_issue_inner(issue_number, true, cx);
                    }
                    Ok(Err(err)) => {
                        view.error_message = Some(err.message);
                        view.select_issue_inner(issue_number, true, cx);
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                        view.select_issue_inner(issue_number, true, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn set_issue_state(&mut self, issue_number: u64, closed: bool, cx: &mut Context<Self>) {
        let Some(repo) = self
            .selected_issue_detail
            .as_ref()
            .filter(|d| d.summary.number == issue_number)
            .map(|d| d.summary.repo.clone())
            .or_else(|| {
                self.issues
                    .iter()
                    .find(|i| i.number == issue_number)
                    .map(|i| i.repo.clone())
            })
            .or_else(|| self.repo.clone())
        else {
            return;
        };
        let repo_key = repo.repo_key();
        let next_state = if closed { "closed" } else { "open" };
        if let Some(detail) = self
            .selected_issue_detail
            .as_mut()
            .filter(|d| d.summary.number == issue_number)
        {
            detail.make_mut().summary.state = next_state.to_string();
        }
        if self.issues.iter().any(|i| i.number == issue_number)
            && let Some(summary) = self
                .issues
                .make_mut()
                .iter_mut()
                .find(|i| i.number == issue_number)
        {
            summary.state = next_state.to_string();
        }

        let input = SetIssueStateInput {
            repo,
            number: issue_number,
            closed,
        };
        let key = format!(
            "issue_state:{repo_key}:{issue_number}:{next_state}:{}",
            unix_timestamp_ms()
        );
        self.busy_action = true;
        self.error_message = None;
        cx.notify();

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().set_issue_state(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.issue_detail_cache.remove(&(repo_key, issue_number));
                        view.invalidate_list_cache_for_tab(RepoHubTab::Issues);
                        view.notice_message = Some(
                            if closed {
                                locale::text("Issue closed", "议题已关闭", "議題已關閉")
                            } else {
                                locale::text("Issue reopened", "议题已重新打开", "議題已重新開啟")
                            }
                            .to_string(),
                        );
                        view.load_active_tab(None, true, cx);
                    }
                    Ok(Err(err)) => {
                        view.error_message = Some(err.message);
                        view.select_issue_inner(issue_number, true, cx);
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                        view.select_issue_inner(issue_number, true, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn move_project_item_status(
        &mut self,
        board_id: String,
        item_id: String,
        field_id: String,
        option_id: Option<String>,
        target_column_name: String,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        // Optimistically move card between columns in the displayed board.
        if self.project_boards.iter().any(|b| b.id == board_id)
            && let Some(board) = self
                .project_boards
                .make_mut()
                .iter_mut()
                .find(|b| b.id == board_id)
        {
            let mut moved_item = None;
            for col in &mut board.columns {
                if let Some(pos) = col.items.iter().position(|it| it.id == item_id) {
                    moved_item = Some(col.items.remove(pos));
                    break;
                }
            }
            if let Some(mut item) = moved_item {
                item.status = target_column_name.clone();
                if let Some(dest) = board.columns.iter_mut().find(|c| {
                    (option_id.is_some() && c.option_id == option_id)
                        || c.name == target_column_name
                }) {
                    dest.items.insert(0, item);
                } else {
                    board.columns.push(vibex_core::ForgeProjectColumn {
                        name: target_column_name.clone(),
                        option_id: option_id.clone(),
                        items: vec![item],
                    });
                }
            }
        }

        let repo_key = repo.repo_key();
        let input = UpdateProjectItemStatusInput {
            repo,
            project_id: board_id,
            item_id: item_id.clone(),
            field_id,
            option_id,
        };
        let key = format!(
            "project_status:{repo_key}:{item_id}:{}",
            unix_timestamp_ms()
        );
        self.busy_action = true;
        self.error_message = None;
        cx.notify();

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().update_project_item_status(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.invalidate_list_cache_for_tab(RepoHubTab::Projects);
                        view.notice_message = Some(
                            locale::text(
                                "Moved to status column",
                                "已移动到目标状态列",
                                "已移動到目標狀態欄",
                            )
                            .to_string(),
                        );
                        view.load_active_tab(None, true, cx);
                    }
                    Ok(Err(err)) => {
                        view.error_message = Some(err.message);
                        view.invalidate_list_cache_for_tab(RepoHubTab::Projects);
                        view.load_active_tab(None, true, cx);
                    }
                    Err(err) => {
                        view.error_message = Some(err.to_string());
                        view.invalidate_list_cache_for_tab(RepoHubTab::Projects);
                        view.load_active_tab(None, true, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn create_project_draft_issue(
        &mut self,
        board_id: String,
        title: String,
        body: String,
        status_field_id: Option<String>,
        status_option_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let trimmed_title = title.trim().to_string();
        if trimmed_title.is_empty() {
            return;
        }
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let repo_key = repo.repo_key();
        let trimmed_body = body.trim().to_string();
        let input = AddProjectDraftIssueInput {
            repo,
            project_id: board_id,
            title: trimmed_title,
            body: if trimmed_body.is_empty() {
                None
            } else {
                Some(trimmed_body)
            },
            status_field_id,
            status_option_id,
        };
        let key = format!("project_draft:{repo_key}:{}", unix_timestamp_ms());
        self.busy_action = true;
        self.error_message = None;
        cx.notify();

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().add_project_draft_issue(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.invalidate_list_cache_for_tab(RepoHubTab::Projects);
                        view.notice_message = Some(
                            locale::text(
                                "Draft issue added to board",
                                "草稿事项已添加到看板",
                                "草稿事項已新增到看板",
                            )
                            .to_string(),
                        );
                        view.load_active_tab(None, true, cx);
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

    fn handoff_address_review(&mut self, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        let Some(detail) = self.selected_pr_detail.as_ref() else {
            return;
        };
        let prompt = build_address_review_prompt(&detail.summary, &detail.review_threads);
        cx.emit(ForgeHubEvent::StartSessionWithPrompt {
            workspace_id: ws_id,
            prompt,
        });
    }

    fn handoff_resolve_conflicts(&mut self, cx: &mut Context<Self>) {
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        let Some(detail) = self.selected_pr_detail.as_ref() else {
            return;
        };
        let prompt = build_resolve_conflicts_prompt(&detail.summary);
        cx.emit(ForgeHubEvent::StartSessionWithPrompt {
            workspace_id: ws_id,
            prompt,
        });
    }

    fn run_deep_ai_pr_review(&mut self, deep_multi_expert: bool, cx: &mut Context<Self>) {
        if self.ai_review_running {
            return;
        }
        let Some(detail) = self.selected_pr_detail.as_ref() else {
            return;
        };
        let repo = detail.summary.repo.clone();
        let pr_number = detail.summary.number;
        let repo_key = repo.repo_key();
        let ws_id = self.workspace_id.clone();

        self.ai_review_running = true;
        self.error_message = None;
        self.notice_message = None;
        cx.notify();

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let outcome = backend
                .forge()
                .run_ai_pr_review(RunAiPrReviewInput {
                    workspace_id: ws_id,
                    repo: Some(repo),
                    pr_number,
                    strictness: Some(if deep_multi_expert {
                        ReviewStrictness::DeepMultiExpert
                    } else {
                        ReviewStrictness::Standard
                    }),
                    force_re_review: true,
                    publish_mode: Some(AutomationRuleMode::DraftOrAsk),
                    changed_files_filter: Vec::new(),
                })
                .await?;
            let drafts = backend
                .forge()
                .list_review_drafts(repo_key, pr_number)
                .await
                .unwrap_or_default();
            Ok::<_, vibex_backend::BackendError>((outcome, drafts))
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.ai_review_running = false;
                match result {
                    Ok(Ok((outcome, drafts))) => {
                        let count = outcome.findings.len();
                        let staged = outcome.staged_draft_ids.len();
                        let shared_drafts = PtrEqArc::new(drafts);
                        if view.selected_pr_number == Some(pr_number) {
                            view.selected_pr_drafts = shared_drafts.clone();
                            if staged > 0 {
                                view.pr_sub_tab = PrSubTab::Files;
                            }
                        }
                        if let Some(cached) =
                            view.pr_detail_cache.get_mut(&(outcome.repo_key.clone(), pr_number))
                        {
                            cached.drafts = shared_drafts;
                        }
                        let msg = if count == 0 {
                            locale::text(
                                "AI deep review complete: no blocking issues found",
                                "AI 深度评审完成：未发现阻塞问题",
                                "AI 深度評審完成：未發現阻塞問題",
                            )
                            .to_string()
                        } else {
                            let en = format!(
                                "AI deep review staged {staged} draft note(s) from {count} finding(s)"
                            );
                            let zh = format!(
                                "AI 深度评审发现 {count} 个问题，已暂存 {staged} 条本地评审批注"
                            );
                            let tw = format!(
                                "AI 深度評審發現 {count} 個問題，已暫存 {staged} 條本地評審批註"
                            );
                            match locale::shared_locale() {
                                vibex_ui::locale::Locale::ZhCn => zh,
                                vibex_ui::locale::Locale::ZhTw => tw,
                                _ => en,
                            }
                        };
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

    fn draft_pr_with_ai(&mut self, cx: &mut Context<Self>) {
        if self.ai_draft_running {
            return;
        }
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };

        self.ai_draft_running = true;
        self.error_message = None;
        cx.notify();

        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .forge()
                .draft_change_request_description(DraftChangeRequestInput {
                    workspace_id: ws_id,
                    base_ref: None,
                    head_ref: None,
                    linked_issue_number: None,
                    verified_tests: Vec::new(),
                    skipped_checks: Vec::new(),
                })
                .await
        });

        self._action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.ai_draft_running = false;
                match result {
                    Ok(Ok(drafted)) => {
                        view.draft_proposal_seq = view.draft_proposal_seq.saturating_add(1);
                        view.drafted_pr_proposal =
                            Some((view.draft_proposal_seq, drafted.title, drafted.body));
                        view.notice_message = Some(
                            locale::text(
                                "AI drafted PR title and Change Readiness description",
                                "AI 已起草 PR 标题与变更就绪说明",
                                "AI 已起草 PR 標題與變更就緒說明",
                            )
                            .to_string(),
                        );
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
                            crate::locale::text_filled(
                                "Linked to existing Bot item #{number}: {title}",
                                "已关联到现有 Bot 条目 #{number}：{title}",
                                "已關聯到現有 Bot 項目 #{number}：{title}",
                                &[
                                    ("number", item.number.to_string()),
                                    ("title", item.title.clone()),
                                ],
                            )
                        } else {
                            crate::locale::text_filled(
                                "Handed off to Bot as item #{number}: {title}",
                                "已转交给 Bot，条目 #{number}：{title}",
                                "已轉交給 Bot，項目 #{number}：{title}",
                                &[
                                    ("number", item.number.to_string()),
                                    ("title", item.title.clone()),
                                ],
                            )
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

    fn select_ci_run_inner(&mut self, run_id: u64, force_refresh: bool, cx: &mut Context<Self>) {
        self.selected_ci_run_id = Some(run_id);
        self.log_loading = false;
        if self
            .selected_ci_triage
            .as_ref()
            .is_some_and(|t| t.run_id != run_id)
        {
            self.selected_ci_triage = None;
            self.ci_triage_running = false;
        }
        if self.ci_workflows.is_empty() && self.repo.is_some() {
            self.load_ci_workflows(false, cx);
        }
        let run_entry = self.ci_runs.iter().find(|r| r.run_id == run_id).cloned();
        let repo = run_entry
            .as_ref()
            .map(|r| r.repo.clone())
            .or_else(|| self.repo.clone());
        let repo_key = repo.as_ref().map(ForgeRepoRef::repo_key);
        let is_pending = run_entry
            .as_ref()
            .is_some_and(|r| r.status == CheckRollupState::Pending);

        self.selected_log_tail = repo_key
            .as_ref()
            .and_then(|rk| self.ci_log_cache.get(&(rk.clone(), run_id)).cloned());

        let now_ms = unix_timestamp_ms();
        let cached_jobs = repo_key
            .as_ref()
            .and_then(|rk| self.ci_jobs_cache.get(&(rk.clone(), run_id)).cloned());

        if let Some(entry) = cached_jobs.as_ref() {
            self.selected_ci_jobs = entry.jobs.clone();
            let ttl = if is_pending {
                10_000
            } else {
                DETAIL_FRESH_TTL_MS * 4
            };
            if !force_refresh && now_ms.saturating_sub(entry.fetched_at_ms) < ttl {
                self.jobs_loading = false;
                self._jobs_task = None;
                cx.notify();
                return;
            }
            self.jobs_loading = false;
        } else {
            self.selected_ci_jobs.clear_cow();
            self.jobs_loading = true;
        }

        let Some(ws_id) = self.workspace_id.clone() else {
            self.jobs_loading = false;
            cx.notify();
            return;
        };

        self.jobs_seq = self.jobs_seq.saturating_add(1);
        let seq = self.jobs_seq;
        let backend = self.backend.clone();
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .forge()
                .list_ci_run_jobs(Some(ws_id), repo, run_id)
                .await
        });

        self._jobs_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                if view.jobs_seq != seq {
                    return;
                }
                view.jobs_loading = false;
                if let Ok(Ok(jobs)) = outcome {
                    let shared_jobs = PtrEqArc::new(jobs);
                    if let Some(rk) = repo_key {
                        if view.ci_jobs_cache.len() >= MAX_CACHED_DETAILS
                            && !view.ci_jobs_cache.contains_key(&(rk.clone(), run_id))
                            && let Some(oldest) = view
                                .ci_jobs_cache
                                .iter()
                                .min_by_key(|(_, v)| v.fetched_at_ms)
                                .map(|(k, _)| k.clone())
                        {
                            view.ci_jobs_cache.remove(&oldest);
                        }
                        view.ci_jobs_cache.insert(
                            (rk, run_id),
                            CachedCiJobs {
                                jobs: shared_jobs.clone(),
                                fetched_at_ms: unix_timestamp_ms(),
                            },
                        );
                    }
                    if view.selected_ci_run_id == Some(run_id) {
                        view.selected_ci_jobs = shared_jobs;
                    }
                }
                cx.notify();
            });
        }));
    }

    fn select_release_inner(
        &mut self,
        tag_name: String,
        force_refresh: bool,
        cx: &mut Context<Self>,
    ) {
        self.selected_release_tag = Some(tag_name.clone());
        let list_entry = self
            .releases
            .iter()
            .find(|r| r.tag_name == tag_name)
            .cloned();
        let repo = list_entry
            .as_ref()
            .map(|r| r.repo.clone())
            .or_else(|| self.repo.clone());
        let repo_key = repo.as_ref().map(ForgeRepoRef::repo_key);
        let list_is_latest = list_entry.as_ref().is_some_and(|r| r.is_latest);

        let now_ms = unix_timestamp_ms();
        let cached = repo_key.as_ref().and_then(|rk| {
            self.release_detail_cache
                .get(&(rk.clone(), tag_name.clone()))
                .cloned()
        });

        if let Some(entry) = cached {
            let mut detail = entry.detail;
            if list_is_latest && !detail.summary.is_latest {
                detail.make_mut().summary.is_latest = true;
            }
            self.selected_release_detail = Some(detail);
            if !force_refresh
                && now_ms.saturating_sub(entry.fetched_at_ms) < DETAIL_FRESH_TTL_MS * 6
            {
                self.release_detail_loading = false;
                self._release_detail_task = None;
                cx.notify();
                return;
            }
            self.release_detail_loading = false;
        } else {
            self.selected_release_detail = None;
            self.release_detail_loading = true;
        }

        let Some(ws_id) = self.workspace_id.clone() else {
            self.release_detail_loading = false;
            cx.notify();
            return;
        };

        self.release_detail_seq = self.release_detail_seq.saturating_add(1);
        let seq = self.release_detail_seq;
        let backend = self.backend.clone();
        let tag_for_fetch = tag_name.clone();
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .forge()
                .get_release(Some(ws_id), repo, tag_for_fetch)
                .await
        });

        self._release_detail_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                if view.release_detail_seq != seq {
                    return;
                }
                view.release_detail_loading = false;
                if let Ok(Ok(mut detail)) = outcome {
                    if list_is_latest
                        || view
                            .releases
                            .iter()
                            .any(|r| r.tag_name == tag_name && r.is_latest)
                    {
                        detail.summary.is_latest = true;
                    }
                    let shared_detail = PtrEqArc::new(detail);
                    if let Some(rk) = repo_key {
                        if view.release_detail_cache.len() >= MAX_CACHED_DETAILS
                            && !view
                                .release_detail_cache
                                .contains_key(&(rk.clone(), tag_name.clone()))
                            && let Some(oldest) = view
                                .release_detail_cache
                                .iter()
                                .min_by_key(|(_, v)| v.fetched_at_ms)
                                .map(|(k, _)| k.clone())
                        {
                            view.release_detail_cache.remove(&oldest);
                        }
                        view.release_detail_cache.insert(
                            (rk, tag_name.clone()),
                            CachedReleaseDetail {
                                detail: shared_detail.clone(),
                                fetched_at_ms: unix_timestamp_ms(),
                            },
                        );
                    }
                    if view.selected_release_tag.as_deref() == Some(tag_name.as_str()) {
                        view.selected_release_detail = Some(shared_detail);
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
            .or_else(|| {
                self.ci_runs
                    .iter()
                    .find(|r| r.run_id == run_id)
                    .map(|r| r.repo.clone())
            })
            .or_else(|| pr_summary.as_ref().map(|pr| pr.repo.clone()))
            .or_else(|| self.repo.clone());
        let repo_key = repo.as_ref().map(ForgeRepoRef::repo_key);

        if let Some(rk) = repo_key.as_ref()
            && let Some(cached) = self.ci_log_cache.get(&(rk.clone(), run_id)).cloned()
        {
            self.log_loading = false;
            self.selected_log_tail = Some(cached.clone());
            if send_to_agent && let Some(ws) = ws_id {
                let prompt = if let Some(pr) = pr_summary {
                    build_fix_ci_prompt(&pr, &cached)
                } else {
                    format!(
                        "Fix failed CI run #{} based on the redacted log tail below:\n\n```\n{}\n```",
                        cached.run_id, cached.content
                    )
                };
                cx.emit(ForgeHubEvent::StartSessionWithPrompt {
                    workspace_id: ws,
                    prompt,
                });
            }
            cx.notify();
            return;
        }

        let backend = self.backend.clone();
        self.log_loading = true;
        self.selected_log_tail = None;
        if send_to_agent {
            self.busy_action = true;
        }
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
                view.log_loading = false;
                if send_to_agent {
                    view.busy_action = false;
                }
                match outcome {
                    Ok(Ok(tail)) => {
                        let shared_tail = PtrEqArc::new(tail);
                        if let Some(rk) = repo_key {
                            if view.ci_log_cache.len() >= MAX_CACHED_DETAILS
                                && !view.ci_log_cache.contains_key(&(rk.clone(), run_id))
                                && let Some(drop_key) = view.ci_log_cache.keys().next().cloned()
                            {
                                view.ci_log_cache.remove(&drop_key);
                            }
                            view.ci_log_cache.insert((rk, run_id), shared_tail.clone());
                        }
                        if send_to_agent && let Some(ws) = ws_id {
                            let prompt = if let Some(pr) = pr_summary {
                                build_fix_ci_prompt(&pr, &shared_tail)
                            } else {
                                format!(
                                    "Fix failed CI run #{} based on the redacted log tail below:\n\n```\n{}\n```",
                                    shared_tail.run_id, shared_tail.content
                                )
                            };
                            cx.emit(ForgeHubEvent::StartSessionWithPrompt {
                                workspace_id: ws,
                                prompt,
                            });
                        }
                        if view.selected_ci_run_id == Some(run_id) || view.active_tab != RepoHubTab::CiRuns {
                            view.selected_log_tail = Some(shared_tail);
                        }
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
                self.ci_runs
                    .iter()
                    .find(|r| r.run_id == run_id)
                    .map(|r| r.repo.clone())
            })
            .or_else(|| {
                self.selected_pr_detail
                    .as_ref()
                    .map(|d| d.summary.repo.clone())
            })
            .or_else(|| self.repo.clone())
        else {
            return;
        };
        let repo_key = repo.repo_key();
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
                        view.ci_jobs_cache.remove(&(repo_key.clone(), run_id));
                        view.ci_log_cache.remove(&(repo_key, run_id));
                        view.invalidate_list_cache_for_tab(RepoHubTab::CiRuns);
                        view.notice_message = Some(
                            locale::text(
                                "CI rerun requested",
                                "已触发失败任务重跑",
                                "已觸發失敗任務重跑",
                            )
                            .to_string(),
                        );
                        if view.active_tab == RepoHubTab::CiRuns {
                            view.load_active_tab(None, true, cx);
                        }
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn load_ci_workflows(&mut self, force_refresh: bool, cx: &mut Context<Self>) {
        if !force_refresh && !self.ci_workflows.is_empty() {
            return;
        }
        let Some(ws_id) = self.workspace_id.clone() else {
            return;
        };
        let repo = self.repo.clone();
        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().list_workflows(Some(ws_id), repo).await
        });
        self._workflows_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                if let Ok(Ok(workflows)) = outcome {
                    view.ci_workflows = PtrEqArc::new(
                        workflows
                            .into_iter()
                            .filter(|w| !w.state.eq_ignore_ascii_case("disabled_manually"))
                            .collect(),
                    );
                    cx.notify();
                }
            });
        }));
    }

    fn cancel_ci_run(
        &mut self,
        run_id: u64,
        repo_override: Option<ForgeRepoRef>,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = repo_override
            .or_else(|| {
                self.ci_runs
                    .iter()
                    .find(|r| r.run_id == run_id)
                    .map(|r| r.repo.clone())
            })
            .or_else(|| self.repo.clone())
        else {
            return;
        };
        let repo_key = repo.repo_key();
        let input = CancelCiRunInput { repo, run_id };
        let key = format!("cancel_ci:{run_id}:{}", unix_timestamp_ms());
        self.busy_action = true;
        cx.notify();
        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().cancel_ci_run(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.ci_jobs_cache.remove(&(repo_key, run_id));
                        view.invalidate_list_cache_for_tab(RepoHubTab::CiRuns);
                        view.notice_message = Some(
                            locale::text(
                                "CI run cancellation requested",
                                "已请求取消 CI 运行",
                                "已請求取消 CI 執行",
                            )
                            .to_string(),
                        );
                        if view.active_tab == RepoHubTab::CiRuns {
                            view.load_active_tab(None, true, cx);
                        }
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn triage_ci_run(
        &mut self,
        run_id: u64,
        repo_override: Option<ForgeRepoRef>,
        cx: &mut Context<Self>,
    ) {
        let run_entry = self.ci_runs.iter().find(|r| r.run_id == run_id).cloned();
        let Some(repo) = repo_override
            .or_else(|| run_entry.as_ref().map(|r| r.repo.clone()))
            .or_else(|| self.repo.clone())
        else {
            return;
        };
        let input = TriageCiRunInput {
            workspace_id: self.workspace_id.clone(),
            repo: Some(repo),
            run_id,
            branch: run_entry.as_ref().map(|r| r.head_branch.clone()),
            head_sha: run_entry.as_ref().map(|r| r.head_sha.clone()),
            workflow_name: run_entry.as_ref().map(|r| r.workflow_name.clone()),
            pr_number: None,
            event_name: run_entry.as_ref().map(|r| r.event.clone()),
            auto_execute: false,
        };
        self.ci_triage_running = true;
        self.error_message = None;
        cx.notify();
        let backend = self.backend.clone();
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.forge().triage_ci_run(input).await },
            );
        self._triage_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.ci_triage_running = false;
                match outcome {
                    Ok(Ok(triage)) => {
                        view.selected_ci_triage = Some(PtrEqArc::new(triage));
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn dispatch_workflow(
        &mut self,
        workflow_id: String,
        git_ref: String,
        inputs: std::collections::BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let workflow_id = workflow_id.trim().to_string();
        let git_ref = git_ref.trim().to_string();
        if workflow_id.is_empty() || git_ref.is_empty() {
            return;
        }
        let input = DispatchWorkflowInput {
            repo,
            workflow_id: workflow_id.clone(),
            git_ref: git_ref.clone(),
            inputs,
            human_confirmed: true,
        };
        let key = format!(
            "dispatch_workflow:{workflow_id}:{git_ref}:{}",
            unix_timestamp_ms()
        );
        self.busy_action = true;
        self.dispatch_workflow_open = false;
        cx.notify();
        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().dispatch_workflow(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.invalidate_list_cache_for_tab(RepoHubTab::CiRuns);
                        view.notice_message = Some(
                            locale::text(
                                "Workflow dispatched",
                                "已手动触发工作流",
                                "已手動觸發工作流",
                            )
                            .to_string(),
                        );
                        if view.active_tab == RepoHubTab::CiRuns {
                            view.load_active_tab(None, true, cx);
                        }
                    }
                    Ok(Err(err)) => view.error_message = Some(err.message),
                    Err(err) => view.error_message = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn create_release_draft(
        &mut self,
        tag_name: String,
        target_commitish: Option<String>,
        title: String,
        notes: String,
        prerelease: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.repo.clone() else {
            return;
        };
        let tag_name = tag_name.trim().to_string();
        if tag_name.is_empty() {
            self.error_message = Some(
                locale::text("Tag name is required", "请输入版本标签", "請輸入版本標籤")
                    .to_string(),
            );
            cx.notify();
            return;
        }
        let target_commitish = target_commitish
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let title_trimmed = title.trim();
        let resolved_title = if title_trimmed.is_empty() {
            tag_name.clone()
        } else {
            title_trimmed.to_string()
        };
        let input = CreateReleaseDraftInput {
            repo,
            tag_name: tag_name.clone(),
            target_commitish,
            title: resolved_title,
            notes: notes.trim().to_string(),
            prerelease,
            draft: true,
        };
        let key = format!("create_release_draft:{tag_name}:{}", unix_timestamp_ms());
        self.busy_action = true;
        self.create_release_draft_open = false;
        cx.notify();
        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.forge().create_release_draft(key, input).await
        });
        self._action_task = Some(cx.spawn(async move |this, cx| {
            let outcome = runner.await;
            let _ = this.update(cx, |view, cx| {
                view.busy_action = false;
                match outcome {
                    Ok(Ok(_)) => {
                        view.invalidate_list_cache_for_tab(RepoHubTab::Releases);
                        view.release_detail_cache.clear();
                        view.selected_release_tag = Some(tag_name.clone());
                        view.notice_message = Some(
                            locale::text(
                                "Release draft created",
                                "已创建发布草稿",
                                "已建立發佈草稿",
                            )
                            .to_string(),
                        );
                        if view.active_tab == RepoHubTab::Releases {
                            view.load_active_tab(None, true, cx);
                        }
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
                                view.invalidate_list_cache_for_tab(RepoHubTab::ChangeRequests);
                                view.notice_message = Some(
                                    locale::text(
                                        "Pull request created",
                                        "PR 创建成功",
                                        "PR 建立成功",
                                    )
                                    .to_string(),
                                );
                                view.load_active_tab(receipt.entity_number, true, cx);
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
                                view.invalidate_list_cache_for_tab(RepoHubTab::Issues);
                                view.notice_message = Some(
                                    locale::text(
                                        "Issue created",
                                        "Issue 创建成功",
                                        "Issue 建立成功",
                                    )
                                    .to_string(),
                                );
                                view.selected_issue_number = receipt.entity_number;
                                view.load_active_tab(None, true, cx);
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
            .on_key_down(
                cx.listener(|this, event: &gpui::KeyDownEvent, _window, cx| {
                    if event.keystroke.key != "escape" {
                        return;
                    }
                    let dismissed = if this.github_app_modal_open {
                        if !this.github_app_saving {
                            this.github_app_modal_open = false;
                            this.github_app_error = None;
                            true
                        } else {
                            false
                        }
                    } else if this.create_release_draft_open {
                        this.create_release_draft_open = false;
                        true
                    } else if this.dispatch_workflow_open {
                        this.dispatch_workflow_open = false;
                        true
                    } else if this.pending_fork_preview.is_some() {
                        this.pending_fork_preview = None;
                        true
                    } else if this.pending_merge.is_some() {
                        this.pending_merge = None;
                        true
                    } else if this.create_mode != CreateComposerMode::None {
                        this.create_mode = CreateComposerMode::None;
                        true
                    } else {
                        false
                    };
                    if dismissed {
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().background)
            .child(nsh_view.cached(gpui::StyleRefinement::default().size_full()))
    }
}

// ---------------------------------------------------------------------------
// Theme, Locale & NSH Bridge Helpers
// ---------------------------------------------------------------------------

fn apply_string_list_delta(target: &mut Vec<String>, add: &[String], remove: &[String]) {
    if !remove.is_empty() {
        target.retain(|existing| {
            let norm = existing.trim().trim_start_matches('@');
            !remove
                .iter()
                .any(|r| r.trim().trim_start_matches('@').eq_ignore_ascii_case(norm))
        });
    }
    for item in add {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let norm = trimmed.trim_start_matches('@');
        if !target.iter().any(|existing| {
            existing
                .trim()
                .trim_start_matches('@')
                .eq_ignore_ascii_case(norm)
        }) {
            target.push(trimmed.to_string());
        }
    }
}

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
    ThemeRgba(crate::nsh_host::hsla_to_theme_rgba(color).0)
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

fn resolve_forge_nsh_theme_override_parts<'a, T>(
    appearance: &'a ForgeHubAppearance,
    theme_font_family: &'a SharedString,
    cx: &Context<T>,
) -> (
    [vibex_nsh_ui::ThemeRgba; 20],
    Option<&'a str>,
    Option<&'a str>,
) {
    let t = cx.theme();
    let is_dark = t.is_dark();
    let colors = [
        crate::nsh_host::hsla_to_theme_rgba(t.background),
        crate::nsh_host::hsla_to_theme_rgba(t.foreground),
        crate::nsh_host::hsla_to_theme_rgba(crate::theme::semantic_color("card", is_dark)),
        crate::nsh_host::hsla_to_theme_rgba(t.popover),
        crate::nsh_host::hsla_to_theme_rgba(t.popover_foreground),
        crate::nsh_host::hsla_to_theme_rgba(t.primary),
        crate::nsh_host::hsla_to_theme_rgba(t.primary_foreground),
        crate::nsh_host::hsla_to_theme_rgba(t.secondary),
        crate::nsh_host::hsla_to_theme_rgba(t.secondary_foreground),
        crate::nsh_host::hsla_to_theme_rgba(t.muted),
        crate::nsh_host::hsla_to_theme_rgba(t.muted_foreground),
        crate::nsh_host::hsla_to_theme_rgba(t.accent),
        crate::nsh_host::hsla_to_theme_rgba(t.accent_foreground),
        crate::nsh_host::hsla_to_theme_rgba(t.danger),
        crate::nsh_host::hsla_to_theme_rgba(t.danger_foreground),
        crate::nsh_host::hsla_to_theme_rgba(t.border),
        crate::nsh_host::hsla_to_theme_rgba(t.input),
        crate::nsh_host::hsla_to_theme_rgba(t.ring),
        vibex_nsh_ui::ThemeRgba(0),
        vibex_nsh_ui::ThemeRgba(0),
    ];
    let sans = theme_font_family.as_ref().trim();
    let font_sans =
        (!sans.is_empty() && !sans.eq_ignore_ascii_case(".SystemUIFont")).then_some(sans);
    let font_mono = appearance
        .code_font_family
        .as_deref()
        .map(str::trim)
        .filter(|mono| !mono.is_empty());
    (colors, font_sans, font_mono)
}

fn build_forge_nsh_theme_overrides_json_from_parts(
    colors: &[vibex_nsh_ui::ThemeRgba; 20],
    font_sans: Option<&str>,
    font_mono: Option<&str>,
) -> String {
    let mut theme = serde_json::Map::new();
    theme.insert(
        "background".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[0])),
    );
    theme.insert(
        "foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[1])),
    );
    theme.insert(
        "card".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[2])),
    );
    theme.insert(
        "card-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[1])),
    );
    theme.insert(
        "popover".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[3])),
    );
    theme.insert(
        "popover-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[4])),
    );
    theme.insert(
        "primary".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[5])),
    );
    theme.insert(
        "primary-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[6])),
    );
    theme.insert(
        "secondary".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[7])),
    );
    theme.insert(
        "secondary-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[8])),
    );
    theme.insert(
        "muted".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[9])),
    );
    theme.insert(
        "muted-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[10])),
    );
    theme.insert(
        "accent".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[11])),
    );
    theme.insert(
        "accent-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[12])),
    );
    theme.insert(
        "destructive".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[13])),
    );
    theme.insert(
        "destructive-foreground".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[14])),
    );
    theme.insert(
        "border".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[15])),
    );
    theme.insert(
        "input".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[16])),
    );
    theme.insert(
        "ring".to_string(),
        serde_json::Value::String(crate::nsh_host::theme_rgba_to_css_hex(colors[17])),
    );

    if let Some(sans) = font_sans {
        theme.insert(
            "font-sans".to_string(),
            serde_json::Value::String(sans.to_string()),
        );
    }
    if let Some(mono) = font_mono {
        theme.insert(
            "font-mono".to_string(),
            serde_json::Value::String(mono.to_string()),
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

/// Renders the compact PR/CI strip for `RightRailMode::Git` using the
/// shared `vibex_ui::project_branch_forge_card` view-model.
pub(crate) fn render_compact_branch_forge_card<V: 'static>(
    status: &BranchForgeStatus,
    on_action: impl Fn(BranchForgeCardAction, &mut V, &mut Window, &mut Context<V>) + Clone + 'static,
    on_dismiss: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let shared_locale = locale::shared_locale();
    let model: BranchForgeCardModel = project_branch_forge_card(status, shared_locale);
    let badge_color = tone_hsla(model.tone, cx);
    let primary_action = model.primary_action.clone();
    let on_primary = on_action.clone();
    let is_dark = cx.theme().is_dark();

    let has_pending_cleanup = status
        .cleanup_offer
        .as_ref()
        .is_some_and(|offer| offer.status == MergeCleanupStatus::Pending);
    let is_inline_minimal = matches!(status.lifecycle, BranchForgeLifecycle::DefaultBranch)
        || (matches!(status.lifecycle, BranchForgeLifecycle::Merged) && !has_pending_cleanup);
    let show_subtitle = !is_inline_minimal
        && !model.subtitle.is_empty()
        && matches!(
            status.lifecycle,
            BranchForgeLifecycle::NotReady
                | BranchForgeLifecycle::OpenPending
                | BranchForgeLifecycle::Merged
        );

    let badge = div()
        .px_1p5()
        .py(px(1.0))
        .rounded(px(999.0))
        .flex_none()
        .bg(badge_color.opacity(if is_dark { 0.16 } else { 0.12 }))
        .text_color(badge_color)
        .text_xs()
        .font_medium()
        .child(model.badge);

    let dismiss_button = Button::new("git-rail-forge-dismiss")
        .xsmall()
        .ghost()
        .compact()
        .w(px(20.0))
        .h(px(20.0))
        .p_0()
        .icon(Icon::new(IconName::Close).xsmall())
        .text_color(cx.theme().muted_foreground)
        .tooltip(locale::text("Dismiss", "关闭", "關閉"))
        .on_click(cx.listener(move |this, _, window, cx| {
            on_dismiss(this, window, cx);
        }));

    let mut card = v_flex()
        .id("git-rail-branch-forge-card")
        .mx_2p5()
        .mt_1p5()
        .mb_1()
        .px_2()
        .py_1p5()
        .gap_1()
        .rounded(px(7.0))
        .bg(crate::theme::module_surface(is_dark));

    if is_inline_minimal {
        let mut action_button = Button::new("git-rail-forge-primary")
            .xsmall()
            .ghost()
            .compact()
            .px_1p5()
            .label(repo_hub_title(shared_locale))
            .on_click(cx.listener(move |this, _, window, cx| {
                on_primary(primary_action.clone(), this, window, cx);
            }));
        if !model.subtitle.is_empty() {
            action_button = action_button.tooltip(model.subtitle);
        }

        card = card.child(
            h_flex()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_1p5()
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_1()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(model.title),
                        )
                        .child(badge),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_0p5()
                        .child(action_button)
                        .child(dismiss_button),
                ),
        );
    } else {
        let mut primary_button = Button::new("git-rail-forge-primary")
            .xsmall()
            .secondary()
            .compact()
            .label(model.primary_label)
            .on_click(cx.listener(move |this, _, window, cx| {
                on_primary(primary_action.clone(), this, window, cx);
            }));
        if !show_subtitle && !model.subtitle.is_empty() {
            primary_button = primary_button.tooltip(model.subtitle.clone());
        }

        card = card
            .child(
                h_flex()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(model.title),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .child(badge)
                            .child(dismiss_button),
                    ),
            )
            .when(show_subtitle, |this| {
                this.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(model.subtitle),
                )
            })
            .child(
                h_flex()
                    .pt_0p5()
                    .items_center()
                    .gap_1p5()
                    .child(primary_button)
                    .when_some(
                        model.secondary_label.zip(model.secondary_action),
                        |this, (sec_label, sec_action)| {
                            let on_secondary = on_action.clone();
                            this.child(
                                Button::new("git-rail-forge-secondary")
                                    .xsmall()
                                    .ghost()
                                    .compact()
                                    .label(sec_label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        on_secondary(sec_action.clone(), this, window, cx);
                                    })),
                            )
                        },
                    ),
            );
    }

    card.when_some(model.stale_notice, |this, notice| {
        this.child(
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(cx.theme().warning)
                .child(SharedString::from(notice)),
        )
    })
    .into_any_element()
}

/// Installs a process-wide [`nsh_core::image::loader::Transport`] backed by `reqwest`.
///
/// The workspace builds `nsh-core` with `default-features = false` (without `ureq`),
/// so remote `https://` images such as GitHub user avatars require the desktop host
/// to register an HTTP transport.
fn install_nsh_image_transport() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        if let Ok(transport) = ReqwestNshImageTransport::new() {
            nsh_core::image::loader::set_transport(Arc::new(transport));
        }
    });
}

struct ReqwestNshImageTransport {
    proxied: reqwest::Client,
    direct: reqwest::Client,
    runtime: Option<tokio::runtime::Runtime>,
}

impl ReqwestNshImageTransport {
    fn new() -> Result<Self, String> {
        let user_agent = concat!("Vibex/", env!("CARGO_PKG_VERSION"));
        let build_client = |direct: bool| {
            let mut builder = reqwest::Client::builder()
                .user_agent(user_agent)
                .connect_timeout(std::time::Duration::from_secs(15))
                .timeout(nsh_core::image::loader::TIMEOUT)
                .redirect(reqwest::redirect::Policy::none());
            if direct {
                builder = builder.no_proxy();
            }
            builder.build().map_err(|e| e.to_string())
        };
        let proxied = build_client(false)?;
        let direct = build_client(true)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("vibex-nsh-img")
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            proxied,
            direct,
            runtime: Some(runtime),
        })
    }

    fn client_for(&self, url: &str) -> &reqwest::Client {
        if is_loopback_http_url(url) {
            &self.direct
        } else {
            &self.proxied
        }
    }
}

impl Drop for ReqwestNshImageTransport {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

fn is_loopback_http_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let normalized = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    normalized
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

fn same_redirect_origin(initial_url: &str, current_url: &str) -> bool {
    let (Ok(initial), Ok(current)) = (url::Url::parse(initial_url), url::Url::parse(current_url))
    else {
        return false;
    };
    let (Some(initial_host), Some(current_host)) = (initial.host_str(), current.host_str()) else {
        return false;
    };
    initial.scheme().eq_ignore_ascii_case(current.scheme())
        && initial_host.eq_ignore_ascii_case(current_host)
        && initial.port_or_known_default() == current.port_or_known_default()
}

fn is_sensitive_cross_origin_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("proxy-authorization")
        || name.eq_ignore_ascii_case("cookie")
}

impl nsh_core::image::loader::Transport for ReqwestNshImageTransport {
    fn get(
        &self,
        get: nsh_core::image::loader::Get<'_>,
    ) -> Result<nsh_core::image::Fetched, String> {
        let Some(runtime) = self.runtime.as_ref() else {
            return Err("image transport runtime stopped".to_string());
        };
        let mut current_url = get.url.to_string();
        let initial_url = current_url.clone();
        let mut redirects = Vec::new();
        let headers: Vec<(&'static str, String)> = get.headers.to_vec();
        let access = get.access;
        let cancelled = get.cancelled;
        let progress = get.progress;

        runtime.block_on(async move {
            for _ in 0..=nsh_core::image::loader::MAX_REDIRECTS {
                if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                    return Err("cancelled".to_string());
                }
                let same_origin = same_redirect_origin(&initial_url, &current_url);
                let mut req = self.client_for(&current_url).get(&current_url);
                for (name, value) in &headers {
                    if !same_origin && is_sensitive_cross_origin_header(name) {
                        continue;
                    }
                    req = req.header(*name, value);
                }
                let mut resp = req.send().await.map_err(|e| e.to_string())?;
                let status = resp.status().as_u16();
                if matches!(status, 301 | 302 | 303 | 307 | 308) {
                    let location = resp
                        .headers()
                        .get(reqwest::header::LOCATION)
                        .and_then(|v| v.to_str().ok())
                        .ok_or_else(|| format!("{current_url}: redirect without a Location"))?;
                    match nsh_core::image::loader::redirect(access, &current_url, location) {
                        Ok(next) => {
                            redirects.push(next.clone());
                            current_url = next;
                            continue;
                        }
                        Err(refusal) => {
                            return Ok(nsh_core::image::Fetched::refused(status, refusal));
                        }
                    }
                }

                let cache_headers = nsh_core::image::CacheHeaders::from_lookup(|name| {
                    let values: Vec<&str> = resp
                        .headers()
                        .get_all(name)
                        .iter()
                        .filter_map(|v| v.to_str().ok())
                        .collect();
                    (!values.is_empty()).then(|| values.join(", "))
                });

                if status == 304 {
                    return Ok(
                        nsh_core::image::Fetched::new(status, cache_headers, Vec::new())
                            .redirected(redirects),
                    );
                }

                let content_len = resp.content_length().unwrap_or(0);
                if content_len > nsh_core::image::loader::MAX_BYTES {
                    return Err(format!(
                        "larger than {} bytes",
                        nsh_core::image::loader::MAX_BYTES
                    ));
                }

                let mut body = Vec::with_capacity((content_len as usize).min(256 * 1024));
                while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
                    if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                        return Err("cancelled".to_string());
                    }
                    if body.len() as u64 + chunk.len() as u64 > nsh_core::image::loader::MAX_BYTES {
                        return Err(format!(
                            "larger than {} bytes",
                            nsh_core::image::loader::MAX_BYTES
                        ));
                    }
                    body.extend_from_slice(&chunk);
                    progress(body.len() as u64, content_len);
                }

                return Ok(nsh_core::image::Fetched::new(status, cache_headers, body)
                    .redirected(redirects));
            }
            Err("too many redirects".to_string())
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FallbackWorkspaceDecision {
    KeepCurrent(WorkspaceId),
    SelectFallback(WorkspaceId),
    Clear,
}

fn build_available_workspace_options(
    summaries: &[WorkspaceSummary],
    active_workspace_id: Option<&WorkspaceId>,
    active_repo: Option<&ForgeRepoRef>,
    workspace_meta_cache: &HashMap<WorkspaceId, CachedWorkspaceMeta>,
) -> (
    Vec<ForgeHubWorkspaceOption>,
    HashMap<WorkspaceId, WorkspaceId>,
) {
    let vibex_ui::CanonicalProjectWorkspaces {
        workspaces,
        canonical_by_workspace_id,
    } = select_canonical_project_workspaces(summaries);
    let options: Vec<ForgeHubWorkspaceOption> = workspaces
        .into_iter()
        .map(|summary| {
            let matches_active = active_workspace_id.is_some_and(|active_ws| {
                active_ws == &summary.workspace.id
                    || canonical_by_workspace_id.get(active_ws) == Some(&summary.workspace.id)
            });
            let repo_full_name = if matches_active {
                active_repo.map(ForgeRepoRef::full_name)
            } else {
                None
            }
            .or_else(|| {
                workspace_meta_cache
                    .get(&summary.workspace.id)
                    .and_then(|meta| meta.repo.as_ref())
                    .map(ForgeRepoRef::full_name)
            })
            .or_else(|| {
                if matches_active {
                    active_workspace_id
                        .and_then(|active_ws| workspace_meta_cache.get(active_ws))
                        .and_then(|meta| meta.repo.as_ref())
                        .map(ForgeRepoRef::full_name)
                } else {
                    None
                }
            })
            .or_else(|| {
                workspace_meta_cache
                    .iter()
                    .filter(|(cached_ws_id, meta)| {
                        meta.repo.is_some()
                            && canonical_by_workspace_id.get(*cached_ws_id)
                                == Some(&summary.workspace.id)
                    })
                    .max_by(|(a_id, a_meta), (b_id, b_meta)| {
                        a_meta
                            .fetched_at_ms
                            .cmp(&b_meta.fetched_at_ms)
                            .then_with(|| b_id.as_str().cmp(a_id.as_str()))
                    })
                    .and_then(|(_, meta)| meta.repo.as_ref())
                    .map(ForgeRepoRef::full_name)
            });
            ForgeHubWorkspaceOption {
                workspace_id: summary.workspace.id,
                project_name: summary.project.name,
                display_path: compact_workspace_display_path(&summary.workspace.root_path),
                repo_full_name,
                git_branch: summary.git_branch,
                is_worktree: summary.workspace.mode != WorkspaceMode::CurrentCheckout,
            }
        })
        .collect();
    (options, canonical_by_workspace_id)
}

fn resolve_fallback_workspace_selection(
    current_workspace_id: Option<&WorkspaceId>,
    available_workspaces: &[ForgeHubWorkspaceOption],
    canonical_map: &HashMap<WorkspaceId, WorkspaceId>,
) -> FallbackWorkspaceDecision {
    let current_valid = current_workspace_id.is_some_and(|ws_id| {
        canonical_map.contains_key(ws_id)
            || available_workspaces
                .iter()
                .any(|opt| &opt.workspace_id == ws_id)
    });
    if current_valid && let Some(ws) = current_workspace_id {
        return FallbackWorkspaceDecision::KeepCurrent(ws.clone());
    }
    if let Some(fallback) = available_workspaces
        .iter()
        .find(|opt| !opt.is_worktree && opt.git_branch.is_some())
        .or_else(|| available_workspaces.iter().find(|opt| !opt.is_worktree))
        .or_else(|| available_workspaces.first())
        .map(|opt| opt.workspace_id.clone())
    {
        FallbackWorkspaceDecision::SelectFallback(fallback)
    } else {
        FallbackWorkspaceDecision::Clear
    }
}

async fn probe_all_project_repos_with<F, Fut>(
    workspaces: &[WorkspaceSummary],
    probe: F,
) -> Vec<(WorkspaceId, ForgeRepoRef)>
where
    F: Fn(WorkspaceId) -> Fut,
    Fut: std::future::Future<
            Output = Result<
                (ForgeReadiness, ForgeCapabilities, Option<ForgeRepoRef>),
                vibex_backend::BackendError,
            >,
        >,
{
    let canonical = select_canonical_project_workspaces(workspaces);
    let probed = future::join_all(canonical.workspaces.into_iter().map(|ws| {
        let id = ws.workspace.id;
        let fut = probe(id.clone());
        async move { (id, fut.await) }
    }))
    .await;
    let mut seen_repos = std::collections::HashSet::new();
    let mut targets = Vec::new();
    for (target_ws, res) in probed {
        if let Ok((r, _, Some(ws_repo))) = res
            && r.is_ready()
            && seen_repos.insert(ws_repo.repo_key())
        {
            targets.push((target_ws, ws_repo));
        }
    }
    targets
}

async fn probe_all_project_repos(backend: &BackendFacade) -> Vec<(WorkspaceId, ForgeRepoRef)> {
    let workspaces = backend
        .workspace()
        .list_workspaces()
        .await
        .unwrap_or_default();
    probe_all_project_repos_with(&workspaces, |id| async move {
        backend.forge().probe_readiness(id).await
    })
    .await
}

fn compact_workspace_display_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        && let Some(home_str) = home.to_str()
        && !home_str.is_empty()
        && let Some(rest) = trimmed.strip_prefix(home_str)
    {
        if rest.is_empty() {
            return "~".to_string();
        }
        if rest.starts_with('/') || rest.starts_with('\\') {
            return format!("~{rest}");
        }
    }
    trimmed.to_string()
}

fn apply_steward_binding_refresh(
    current_binding: &mut Option<RepoStewardBinding>,
    pending_auth_identity: &mut Option<StewardAuthIdentity>,
    error_message: &mut Option<String>,
    binding_res: Result<Option<RepoStewardBinding>, String>,
) {
    match binding_res {
        Ok(binding) => {
            if binding.is_some() {
                *pending_auth_identity = None;
            }
            *current_binding = binding;
        }
        Err(err) => {
            if error_message.is_none() {
                *error_message = Some(err);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    use nsh_core::image::loader::Transport as _;

    use super::*;

    #[test]
    fn same_redirect_origin_and_sensitive_header_classification() {
        assert!(same_redirect_origin(
            "https://example.com/a.png",
            "https://example.com:443/b.png"
        ));
        assert!(same_redirect_origin(
            "HTTPS://Example.COM/a.png",
            "https://example.com/nested/b.png"
        ));
        assert!(same_redirect_origin(
            "http://127.0.0.1:80/a.png",
            "http://127.0.0.1/b.png"
        ));
        assert!(!same_redirect_origin(
            "https://github.com/avatar.png",
            "https://objects.githubusercontent.com/avatar.png"
        ));
        assert!(!same_redirect_origin(
            "https://example.com/a.png",
            "https://cdn.example.com/a.png"
        ));
        assert!(!same_redirect_origin(
            "http://127.0.0.1:8080/a.png",
            "http://127.0.0.1:8081/a.png"
        ));
        assert!(!same_redirect_origin(
            "http://example.com/a.png",
            "https://example.com/a.png"
        ));
        assert!(!same_redirect_origin(
            "not-a-valid-url",
            "https://example.com/a.png"
        ));
        assert!(!same_redirect_origin(
            "data:image/png;base64,AA==",
            "data:image/png;base64,AA=="
        ));

        assert!(is_sensitive_cross_origin_header("authorization"));
        assert!(is_sensitive_cross_origin_header("Authorization"));
        assert!(is_sensitive_cross_origin_header("AUTHORIZATION"));
        assert!(is_sensitive_cross_origin_header("proxy-authorization"));
        assert!(is_sensitive_cross_origin_header("Proxy-Authorization"));
        assert!(is_sensitive_cross_origin_header("cookie"));
        assert!(is_sensitive_cross_origin_header("Cookie"));
        assert!(!is_sensitive_cross_origin_header("Accept"));
        assert!(!is_sensitive_cross_origin_header("User-Agent"));
        assert!(!is_sensitive_cross_origin_header("If-None-Match"));
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> (String, HashMap<String, String>) {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set read timeout");
        let mut reader = BufReader::new(stream);
        let mut request_line = String::new();
        reader
            .read_line(&mut request_line)
            .expect("read request line");
        let path = request_line
            .split_whitespace()
            .nth(1)
            .unwrap_or_default()
            .to_string();
        let mut headers = HashMap::new();
        loop {
            let mut line = String::new();
            let read = reader.read_line(&mut line).expect("read header line");
            if read == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
            }
        }
        (path, headers)
    }

    #[test]
    fn reqwest_nsh_image_transport_strips_sensitive_headers_on_cross_origin_redirect() {
        let listener_a = TcpListener::bind("127.0.0.1:0").expect("bind origin A");
        let addr_a = listener_a.local_addr().expect("addr A");
        let listener_b = TcpListener::bind("127.0.0.1:0").expect("bind origin B");
        let addr_b = listener_b.local_addr().expect("addr B");

        let cross_target = format!("http://{addr_b}/cross-final");
        let cross_target_for_a = cross_target.clone();
        let server_a = std::thread::spawn(move || {
            let mut recorded = HashMap::new();
            for _ in 0..3 {
                let (mut stream, _) = listener_a.accept().expect("accept on origin A");
                let (path, headers) = read_http_request(&mut stream);
                let response = match path.as_str() {
                    "/same-start" => {
                        "HTTP/1.1 302 Found\r\nLocation: /same-final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    }
                    "/same-final" => {
                        "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nsame"
                            .to_string()
                    }
                    "/cross-start" => format!(
                        "HTTP/1.1 302 Found\r\nLocation: {cross_target_for_a}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    ),
                    other => panic!("unexpected request on origin A: {other}"),
                };
                recorded.insert(path, headers);
                stream
                    .write_all(response.as_bytes())
                    .expect("write origin A response");
                let _ = stream.flush();
            }
            recorded
        });

        let server_b = std::thread::spawn(move || {
            let (mut stream, _) = listener_b.accept().expect("accept on origin B");
            let (path, headers) = read_http_request(&mut stream);
            assert_eq!(path, "/cross-final");
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\ncross",
                )
                .expect("write origin B response");
            let _ = stream.flush();
            headers
        });

        let transport = ReqwestNshImageTransport::new().expect("create transport");
        let access = nsh_core::access::Access::all();
        let cancelled = AtomicBool::new(false);
        let headers = [
            ("Authorization", "Bearer top-secret-token".to_string()),
            ("Proxy-Authorization", "Basic cHJveHk6c2VjcmV0".to_string()),
            ("Cookie", "session=super-secret".to_string()),
            ("Accept", "image/png".to_string()),
            ("User-Agent", "VibexRedirectTest/1.0".to_string()),
        ];

        let mut progress = |_loaded: u64, _total: u64| {};
        let same_url = format!("http://{addr_a}/same-start");
        let same_fetched = transport
            .get(nsh_core::image::loader::Get {
                url: &same_url,
                headers: &headers,
                cached: false,
                access: &access,
                cancelled: &cancelled,
                progress: &mut progress,
            })
            .expect("same-origin redirect fetch");
        assert_eq!(same_fetched.status, 200);
        assert_eq!(same_fetched.body, b"same");
        assert_eq!(
            same_fetched.redirects,
            vec![format!("http://{addr_a}/same-final")]
        );

        let cross_url = format!("http://{addr_a}/cross-start");
        let cross_fetched = transport
            .get(nsh_core::image::loader::Get {
                url: &cross_url,
                headers: &headers,
                cached: false,
                access: &access,
                cancelled: &cancelled,
                progress: &mut progress,
            })
            .expect("cross-origin redirect fetch");
        assert_eq!(cross_fetched.status, 200);
        assert_eq!(cross_fetched.body, b"cross");
        assert_eq!(cross_fetched.redirects, vec![cross_target]);

        let recorded_a = server_a.join().expect("join origin A");
        let cross_final_headers = server_b.join().expect("join origin B");

        let same_final_headers = recorded_a
            .get("/same-final")
            .expect("same-final headers recorded");
        assert_eq!(
            same_final_headers.get("authorization").map(String::as_str),
            Some("Bearer top-secret-token")
        );
        assert_eq!(
            same_final_headers
                .get("proxy-authorization")
                .map(String::as_str),
            Some("Basic cHJveHk6c2VjcmV0")
        );
        assert_eq!(
            same_final_headers.get("cookie").map(String::as_str),
            Some("session=super-secret")
        );
        assert_eq!(
            same_final_headers.get("accept").map(String::as_str),
            Some("image/png")
        );
        assert_eq!(
            same_final_headers.get("user-agent").map(String::as_str),
            Some("VibexRedirectTest/1.0")
        );

        let cross_start_headers = recorded_a
            .get("/cross-start")
            .expect("cross-start headers recorded");
        assert_eq!(
            cross_start_headers.get("authorization").map(String::as_str),
            Some("Bearer top-secret-token")
        );
        assert_eq!(
            cross_start_headers.get("cookie").map(String::as_str),
            Some("session=super-secret")
        );

        assert!(
            !cross_final_headers.contains_key("authorization"),
            "Authorization must be stripped on cross-origin redirect: {cross_final_headers:?}"
        );
        assert!(
            !cross_final_headers.contains_key("proxy-authorization"),
            "Proxy-Authorization must be stripped on cross-origin redirect: {cross_final_headers:?}"
        );
        assert!(
            !cross_final_headers.contains_key("cookie"),
            "Cookie must be stripped on cross-origin redirect: {cross_final_headers:?}"
        );
        assert_eq!(
            cross_final_headers.get("accept").map(String::as_str),
            Some("image/png")
        );
        assert_eq!(
            cross_final_headers.get("user-agent").map(String::as_str),
            Some("VibexRedirectTest/1.0")
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn make_test_workspace_summary(
        project_id: &str,
        project_name: &str,
        project_root: &str,
        workspace_id: &str,
        workspace_root: &str,
        mode: WorkspaceMode,
        updated_at_ms: i64,
        git_branch: Option<&str>,
    ) -> WorkspaceSummary {
        let pid = vibex_core::ProjectId::parse(project_id).expect("project id");
        let wid = WorkspaceId::parse(workspace_id).expect("workspace id");
        WorkspaceSummary {
            project: vibex_core::ProjectRecord {
                id: pid.clone(),
                name: project_name.to_string(),
                root_path: project_root.to_string(),
                created_at_ms: 100,
                updated_at_ms,
            },
            workspace: vibex_core::WorkspaceRecord {
                id: wid,
                project_id: pid,
                root_path: workspace_root.to_string(),
                mode,
                created_at_ms: 100,
                updated_at_ms,
            },
            git_branch: git_branch.map(str::to_string),
        }
    }

    #[test]
    fn available_workspace_options_deduplicate_projects_and_map_active_worktree() {
        let ws_main = WorkspaceId::parse("workspace_vibex_main").unwrap();
        let ws_wt = WorkspaceId::parse("workspace_vibex_wt").unwrap();
        let summaries = vec![
            make_test_workspace_summary(
                "project_vibex",
                "vibex",
                "/code/vibex",
                "workspace_vibex_wt",
                "/home/u/.vibex/worktrees/project_vibex/bot-1",
                WorkspaceMode::VibexWorktree,
                9_000,
                Some("fix/forge-hub"),
            ),
            make_test_workspace_summary(
                "project_vibex",
                "vibex",
                "/code/vibex",
                "workspace_vibex_main",
                "/code/vibex",
                WorkspaceMode::CurrentCheckout,
                1_000,
                Some("main"),
            ),
            make_test_workspace_summary(
                "project_temp",
                "sessions",
                "/tmp/vibex/sessions",
                "workspace_temp",
                "/tmp/vibex/sessions",
                WorkspaceMode::CurrentCheckout,
                5_000,
                None,
            ),
            make_test_workspace_summary(
                "project_bot",
                "steward",
                "/home/u/.vibex/bots/steward/home",
                "workspace_bot",
                "/home/u/.vibex/bots/steward/home",
                WorkspaceMode::CurrentCheckout,
                5_000,
                Some("main"),
            ),
        ];

        let active_repo = ForgeRepoRef {
            kind: vibex_core::ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        };
        let meta_cache = HashMap::new();

        let (options, canonical_map) = build_available_workspace_options(
            &summaries,
            Some(&ws_wt),
            Some(&active_repo),
            &meta_cache,
        );
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].workspace_id, ws_main);
        assert!(!options[0].is_worktree);
        assert_eq!(options[0].repo_full_name.as_deref(), Some("vibex-ai/vibex"));
        assert_eq!(canonical_map.get(&ws_wt), Some(&ws_main));

        // Active worktree session is preserved by auto_select_fallback instead of overwritten.
        assert_eq!(
            resolve_fallback_workspace_selection(Some(&ws_wt), &options, &canonical_map),
            FallbackWorkspaceDecision::KeepCurrent(ws_wt.clone())
        );

        // Unknown / deleted workspace falls back cleanly to the canonical checkout.
        let unknown_ws = WorkspaceId::parse("workspace_deleted").unwrap();
        assert_eq!(
            resolve_fallback_workspace_selection(Some(&unknown_ws), &options, &canonical_map),
            FallbackWorkspaceDecision::SelectFallback(ws_main.clone())
        );
        assert_eq!(
            resolve_fallback_workspace_selection(None, &[], &HashMap::new()),
            FallbackWorkspaceDecision::Clear
        );

        // Also backfills repo_full_name from cached metadata keyed by the active worktree id.
        let mut wt_meta_cache = HashMap::new();
        wt_meta_cache.insert(
            ws_wt.clone(),
            CachedWorkspaceMeta {
                readiness: None,
                capabilities: ForgeCapabilities::github(),
                repo: Some(active_repo),
                conventions: None,
                fetched_at_ms: 1_000,
            },
        );
        let (options_from_cache, _) =
            build_available_workspace_options(&summaries, Some(&ws_wt), None, &wt_meta_cache);
        assert_eq!(
            options_from_cache[0].repo_full_name.as_deref(),
            Some("vibex-ai/vibex")
        );
    }

    #[test]
    fn non_active_project_preserves_cached_repo_full_name_probed_under_worktree() {
        let ws_a_main = WorkspaceId::parse("workspace_alpha_main").unwrap();
        let ws_a_wt_old = WorkspaceId::parse("workspace_alpha_wt_old").unwrap();
        let ws_a_wt_new = WorkspaceId::parse("workspace_alpha_wt_new").unwrap();
        let ws_b_main = WorkspaceId::parse("workspace_beta_main").unwrap();

        let summaries = vec![
            make_test_workspace_summary(
                "project_alpha",
                "alpha",
                "/code/alpha",
                "workspace_alpha_main",
                "/code/alpha",
                WorkspaceMode::CurrentCheckout,
                1_000,
                Some("main"),
            ),
            make_test_workspace_summary(
                "project_alpha",
                "alpha",
                "/code/alpha",
                "workspace_alpha_wt_old",
                "/home/u/.vibex/worktrees/project_alpha/wt-old",
                WorkspaceMode::VibexWorktree,
                2_000,
                Some("feat/old"),
            ),
            make_test_workspace_summary(
                "project_alpha",
                "alpha",
                "/code/alpha",
                "workspace_alpha_wt_new",
                "/home/u/.vibex/worktrees/project_alpha/wt-new",
                WorkspaceMode::VibexWorktree,
                3_000,
                Some("feat/new"),
            ),
            make_test_workspace_summary(
                "project_beta",
                "beta",
                "/code/beta",
                "workspace_beta_main",
                "/code/beta",
                WorkspaceMode::CurrentCheckout,
                4_000,
                Some("main"),
            ),
        ];

        let mut meta_cache = HashMap::new();
        meta_cache.insert(
            ws_a_wt_old,
            CachedWorkspaceMeta {
                readiness: None,
                capabilities: ForgeCapabilities::github(),
                repo: Some(ForgeRepoRef {
                    kind: vibex_core::ForgeKind::GitHub,
                    host: "github.com".to_string(),
                    owner: "old-org".to_string(),
                    name: "alpha".to_string(),
                    remote_name: "origin".to_string(),
                }),
                conventions: None,
                fetched_at_ms: 1_000,
            },
        );
        meta_cache.insert(
            ws_a_wt_new,
            CachedWorkspaceMeta {
                readiness: None,
                capabilities: ForgeCapabilities::github(),
                repo: Some(ForgeRepoRef {
                    kind: vibex_core::ForgeKind::GitHub,
                    host: "github.com".to_string(),
                    owner: "new-org".to_string(),
                    name: "alpha".to_string(),
                    remote_name: "origin".to_string(),
                }),
                conventions: None,
                fetched_at_ms: 5_000,
            },
        );

        let beta_repo = ForgeRepoRef {
            kind: vibex_core::ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "beta".to_string(),
            remote_name: "origin".to_string(),
        };

        // Switched active workspace to project B; project A is now non-active but must
        // retain its most recently cached worktree repo_full_name on the canonical entry.
        let (options, _) = build_available_workspace_options(
            &summaries,
            Some(&ws_b_main),
            Some(&beta_repo),
            &meta_cache,
        );
        assert_eq!(options.len(), 2);
        assert_eq!(options[0].workspace_id, ws_a_main);
        assert_eq!(options[0].repo_full_name.as_deref(), Some("new-org/alpha"));
        assert_eq!(options[1].workspace_id, ws_b_main);
        assert_eq!(options[1].repo_full_name.as_deref(), Some("vibex-ai/beta"));
    }

    #[test]
    fn all_projects_probe_only_probes_canonical_workspace_per_project() {
        let summaries = vec![
            make_test_workspace_summary(
                "project_a",
                "alpha",
                "/code/alpha",
                "workspace_a_main",
                "/code/alpha",
                WorkspaceMode::CurrentCheckout,
                1_000,
                Some("main"),
            ),
            make_test_workspace_summary(
                "project_a",
                "alpha",
                "/code/alpha",
                "workspace_a_wt1",
                "/home/u/.vibex/worktrees/project_a/wt1",
                WorkspaceMode::VibexWorktree,
                9_000,
                Some("feat/one"),
            ),
            make_test_workspace_summary(
                "project_a",
                "alpha",
                "/code/alpha",
                "workspace_a_wt2",
                "/home/u/.vibex/worktrees/project_a/wt2",
                WorkspaceMode::VibexWorktree,
                8_000,
                Some("feat/two"),
            ),
            make_test_workspace_summary(
                "project_b",
                "beta",
                "/code/beta",
                "workspace_b_wt",
                "/home/u/.vibex/worktrees/project_b/wt1",
                WorkspaceMode::VibexWorktree,
                4_000,
                Some("main"),
            ),
            make_test_workspace_summary(
                "project_temp",
                "sessions",
                "/tmp/vibex/sessions",
                "workspace_temp",
                "/tmp/vibex/sessions",
                WorkspaceMode::CurrentCheckout,
                5_000,
                None,
            ),
        ];

        let probed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let probed_clone = probed.clone();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let targets = rt.block_on(probe_all_project_repos_with(&summaries, move |ws_id| {
            let probed_clone = probed_clone.clone();
            async move {
                probed_clone
                    .lock()
                    .unwrap()
                    .push(ws_id.as_str().to_string());
                let repo_name = if ws_id.as_str() == "workspace_a_main" {
                    "alpha"
                } else {
                    "beta"
                };
                Ok((
                    ForgeReadiness {
                        kind: vibex_core::ForgeKind::GitHub,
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
                    ForgeCapabilities::github(),
                    Some(ForgeRepoRef {
                        kind: vibex_core::ForgeKind::GitHub,
                        host: "github.com".to_string(),
                        owner: "org".to_string(),
                        name: repo_name.to_string(),
                        remote_name: "origin".to_string(),
                    }),
                ))
            }
        }));

        let probed_ids = probed.lock().unwrap().clone();
        assert_eq!(probed_ids, vec!["workspace_a_main", "workspace_b_wt"]);
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].0.as_str(), "workspace_a_main");
        assert_eq!(targets[1].0.as_str(), "workspace_b_wt");
    }

    #[test]
    fn apply_steward_binding_refresh_preserves_identity_on_reload_and_transient_errors() {
        let remote_repo = ForgeRepoRef {
            kind: vibex_core::ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "PeatBoy".to_string(),
            name: "Vibex".to_string(),
            remote_name: "origin".to_string(),
        };
        let app_identity = StewardAuthIdentity::GitHubApp {
            app_profile_id: "ghapp_vibex".to_string(),
            installation_id: 6389293,
            bot_login: "vibex-ai[bot]".to_string(),
            bot_user_id: Some(12345),
        };
        let persisted_binding = RepoStewardBinding {
            repo_key: remote_repo.repo_key().to_ascii_lowercase(),
            repo: remote_repo.clone(),
            primary_project_id: None,
            primary_workspace_id: None,
            account_login: Some("PeatBoy".to_string()),
            auth_identity: app_identity.clone(),
            bot_id: BotId::new(),
            enabled: true,
            policy: RepoAutomationPolicy::default(),
            poll_interval_secs: 120,
            daily_budget_micro_usd: None,
            max_concurrent_workers: 2,
            webhook_secret_ref: None,
            created_at_ms: 1_000,
            updated_at_ms: 2_000,
        };

        // 1. Refreshing an unbound repo preserves the staged pending identity draft.
        let mut current_binding = None;
        let mut pending_identity = Some(app_identity.clone());
        let mut error_message = None;
        apply_steward_binding_refresh(
            &mut current_binding,
            &mut pending_identity,
            &mut error_message,
            Ok(None),
        );
        assert!(current_binding.is_none());
        assert_eq!(pending_identity, Some(app_identity.clone()));
        assert!(error_message.is_none());

        // 2. Refreshing a bound repo matches mixed-case repo_key and clears pending draft.
        let matched = find_repo_steward_binding(
            std::slice::from_ref(&persisted_binding),
            &remote_repo.repo_key(),
        )
        .cloned();
        apply_steward_binding_refresh(
            &mut current_binding,
            &mut pending_identity,
            &mut error_message,
            Ok(matched),
        );
        assert_eq!(
            current_binding.as_ref().map(|b| &b.auth_identity),
            Some(&app_identity)
        );
        assert!(pending_identity.is_none());
        assert!(error_message.is_none());

        // 3. Transient backend error on refresh keeps existing GitHub App binding instead of reverting.
        apply_steward_binding_refresh(
            &mut current_binding,
            &mut pending_identity,
            &mut error_message,
            Err("temporary rpc timeout".to_string()),
        );
        assert_eq!(
            current_binding.as_ref().map(|b| &b.auth_identity),
            Some(&app_identity)
        );
        assert_eq!(error_message.as_deref(), Some("temporary rpc timeout"));
    }

    #[gpui::test]
    fn persisted_repo_hub_state_restores_emits_and_respects_interaction_guards(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_tokio::init);
        cx.update(gpui_component::init);
        // `ForgeHubView::new` mounts `nsh_platform_gpui::AppView`, whose background
        // `"nsh-engine"` thread wakes GPUI's foreground queue from a foreign thread.
        cx.executor().allow_parking();

        let ws_a = WorkspaceId::parse("workspace_repo_alpha").expect("valid workspace id");
        let ws_b = WorkspaceId::parse("workspace_repo_beta").expect("valid workspace id");
        let saved = RepoHubUiState {
            all_projects_scope: false,
            active_tab: Some(RepoHubActiveTab::Branches),
            state_filter: "merged".to_string(),
            quick_filter: Some(RepoHubPrQuickFilter::ReviewRequested),
            pr_sub_tab: RepoHubPrSubTab::Files,
            selected_pr_number: Some(42),
            selected_issue_number: Some(17),
            selected_ci_run_id: Some(9001),
            ci_status_filter: RepoHubCiStatusFilter::Failing,
            ci_workflow_filter: Some("CI".to_string()),
            selected_release_tag: Some("v0.2.1".to_string()),
            selected_board_id: Some("board_1".to_string()),
            git_history_all_branches: false,
            git_history_branch_filter: Some("feat/memory".to_string()),
            selected_commit_hash: Some("abcdef123456".to_string()),
            steward_activity_filter: RepoHubStewardActivityFilter::WaitingApproval,
            list_pane_width: Some(372.0),
        };

        let (hub, cx) = cx.add_window_view(|window, cx| {
            let mut view = ForgeHubView::new(window, cx);
            view.restore_persisted_state(
                RepoHubTab::ChangeRequests,
                Some(ws_a.clone()),
                saved.clone(),
                true,
                cx,
            );
            view
        });

        type RepoHubStateEvents =
            std::rc::Rc<std::cell::RefCell<Vec<(Option<WorkspaceId>, RepoHubUiState)>>>;
        let events: RepoHubStateEvents = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let events_sink = events.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&hub, move |_, event, _| {
                if let ForgeHubEvent::StateChanged {
                    workspace_id,
                    state,
                } = event
                {
                    events_sink
                        .borrow_mut()
                        .push((workspace_id.clone(), state.clone()));
                }
            })
        });

        // 1. Restored state round-trips through `persisted_state()`.
        hub.read_with(cx, |view, _| {
            assert_eq!(view.current_workspace_id(), Some(ws_a.clone()));
            assert_eq!(view.persisted_state(), saved);
        });

        // 2. Clicking filters/tabs/width updates state and emits StateChanged.
        hub.update(cx, |view, cx| {
            view.handle_nsh_command(ForgeHubCommand::SelectPrSubTab(PrSubTab::Checks), cx);
            view.handle_nsh_command(
                ForgeHubCommand::SetCiStatusFilter(CiStatusFilter::Running),
                cx,
            );
            view.handle_nsh_command(
                ForgeHubCommand::SetCiWorkflowFilter(Some("Release".to_string())),
                cx,
            );
            view.handle_nsh_command(
                ForgeHubCommand::SetStewardActivityFilter(StewardActivityFilter::Failed),
                cx,
            );
            view.handle_nsh_command(ForgeHubCommand::SetListPaneWidth(404.0), cx);
            view.handle_nsh_command(
                ForgeHubCommand::SelectProjectBoard("board_2".to_string()),
                cx,
            );
        });

        let emitted = events.borrow();
        assert_eq!(emitted.len(), 6);
        let (last_ws, last_state) = emitted.last().expect("emitted state");
        assert_eq!(last_ws, &Some(ws_a.clone()));
        assert_eq!(last_state.pr_sub_tab, RepoHubPrSubTab::Checks);
        assert_eq!(last_state.ci_status_filter, RepoHubCiStatusFilter::Running);
        assert_eq!(last_state.ci_workflow_filter.as_deref(), Some("Release"));
        assert_eq!(
            last_state.steward_activity_filter,
            RepoHubStewardActivityFilter::Failed
        );
        assert_eq!(last_state.list_pane_width, Some(404.0));
        assert_eq!(last_state.selected_board_id.as_deref(), Some("board_2"));
        drop(emitted);

        // 3. Non-forced reload does not overwrite live user interactions; forced restore does.
        hub.update(cx, |view, cx| {
            view.restore_persisted_state(
                RepoHubTab::Issues,
                Some(ws_b.clone()),
                RepoHubUiState::default(),
                false,
                cx,
            );
        });
        hub.read_with(cx, |view, _| {
            assert_eq!(view.current_workspace_id(), Some(ws_a.clone()));
            assert_eq!(view.persisted_state().pr_sub_tab, RepoHubPrSubTab::Checks);
        });

        // 4. All Projects scope preserves cross-project PR/Issue selections if anchor changes.
        let mut all_projects_state = RepoHubUiState {
            all_projects_scope: true,
            active_tab: Some(RepoHubActiveTab::ChangeRequests),
            selected_pr_number: Some(88),
            selected_issue_number: Some(21),
            selected_ci_run_id: Some(777),
            ..RepoHubUiState::default()
        };
        all_projects_state.normalize();
        hub.update(cx, |view, cx| {
            view.restore_persisted_state(
                RepoHubTab::ChangeRequests,
                Some(ws_a.clone()),
                all_projects_state,
                true,
                cx,
            );
            view.activate(Some(ws_b.clone()), None, false, cx);
        });
        hub.read_with(cx, |view, _| {
            let snap = view.persisted_state();
            assert!(snap.all_projects_scope);
            assert_eq!(snap.selected_pr_number, Some(88));
            assert_eq!(snap.selected_issue_number, Some(21));
            assert_eq!(snap.selected_ci_run_id, None);
        });

        // 5. Switching to a single workspace clears previous workspace selections;
        // changing default tab to Issues normalizes away "merged".
        hub.update(cx, |view, cx| {
            view.handle_nsh_command(ForgeHubCommand::SelectWorkspace(ws_a.clone()), cx);
            view.state_filter = "merged".to_string();
            view.set_default_tab(RepoHubTab::Issues, cx);
        });
        hub.read_with(cx, |view, _| {
            let snap = view.persisted_state();
            assert!(!snap.all_projects_scope);
            assert_eq!(view.current_workspace_id(), Some(ws_a));
            assert_eq!(snap.selected_pr_number, None);
            assert_eq!(snap.selected_issue_number, None);
            assert_eq!(snap.active_tab, None);
            assert_eq!(snap.state_filter, "open");
        });
    }

    struct FakeForgeWorkspaceBackend {
        workspaces: Arc<std::sync::Mutex<Vec<WorkspaceSummary>>>,
    }

    impl vibex_backend::WorkspaceBackend for FakeForgeWorkspaceBackend {
        fn list_workspaces(&self) -> vibex_backend::BackendFuture<'_, Vec<WorkspaceSummary>> {
            let list = self.workspaces.lock().unwrap().clone();
            Box::pin(async move { Ok(list) })
        }

        fn open_workspace(
            &self,
            _request: vibex_backend::MutationRequest<vibex_core::OpenWorkspaceRequest>,
        ) -> vibex_backend::BackendFuture<'_, WorkspaceSummary> {
            Box::pin(async { Err(vibex_backend::BackendError::unsupported("unused", "unused")) })
        }

        fn get_workspace(
            &self,
            workspace_id: WorkspaceId,
        ) -> vibex_backend::BackendFuture<'_, WorkspaceSummary> {
            let found = self
                .workspaces
                .lock()
                .unwrap()
                .iter()
                .find(|summary| summary.workspace.id == workspace_id)
                .cloned();
            Box::pin(async move {
                found.ok_or_else(|| {
                    vibex_backend::BackendError::failed("not_found", "workspace not found")
                })
            })
        }

        fn delete_workspace(
            &self,
            _request: vibex_backend::MutationRequest<WorkspaceId>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn delete_project(
            &self,
            _request: vibex_backend::MutationRequest<vibex_core::ProjectId>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
    }

    fn forge_hub_test_facade(
        workspaces: Arc<std::sync::Mutex<Vec<WorkspaceSummary>>>,
    ) -> Arc<BackendFacade> {
        let disconnected = Arc::new(DisconnectedBackend);
        let workspace: Arc<dyn vibex_backend::WorkspaceBackend> =
            Arc::new(FakeForgeWorkspaceBackend { workspaces });
        Arc::new(BackendFacade::new(
            vibex_backend::BackendCapabilitySnapshot::disconnected_v1(),
            disconnected.clone(),
            workspace,
            disconnected.clone(),
            disconnected.clone(),
            disconnected.clone(),
            disconnected.clone(),
            disconnected.clone(),
            disconnected.clone(),
            disconnected,
        ))
    }

    #[gpui::test]
    fn activate_and_tab_refreshes_update_available_workspaces_when_new_projects_are_added(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_tokio::init);
        cx.update(gpui_component::init);
        cx.executor().allow_parking();

        let ws_alpha = WorkspaceId::parse("workspace_alpha_main").expect("valid workspace id");
        let ws_beta = WorkspaceId::parse("workspace_beta_main").expect("valid workspace id");
        let ws_gamma = WorkspaceId::parse("workspace_gamma_main").expect("valid workspace id");
        let ws_delta = WorkspaceId::parse("workspace_delta_main").expect("valid workspace id");

        let backend_workspaces =
            Arc::new(std::sync::Mutex::new(vec![make_test_workspace_summary(
                "project_alpha",
                "alpha",
                "/code/alpha",
                "workspace_alpha_main",
                "/code/alpha",
                WorkspaceMode::CurrentCheckout,
                1_000,
                Some("main"),
            )]));
        let facade = forge_hub_test_facade(backend_workspaces.clone());

        let (hub, cx) = cx.add_window_view(|window, cx| {
            let mut view = ForgeHubView::new(window, cx);
            view.restore_persisted_state(
                RepoHubTab::ChangeRequests,
                Some(ws_alpha.clone()),
                RepoHubUiState {
                    active_tab: Some(RepoHubActiveTab::Branches),
                    selected_pr_number: Some(42),
                    ..RepoHubUiState::default()
                },
                true,
                cx,
            );
            view.set_backend(facade, cx);
            view
        });

        let wait_for_workspaces = |hub: &Entity<ForgeHubView>,
                                   cx: &mut gpui::VisualTestContext,
                                   expected_len: usize| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                cx.run_until_parked();
                if hub.read_with(cx, |view, _| {
                    view.available_workspaces.len() == expected_len
                }) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let actual = hub.read_with(cx, |view, _| view.available_workspaces.len());
            panic!(
                "timed out waiting for available_workspaces.len() == {expected_len}, got {actual}"
            );
        };

        // Initial load populates alpha.
        wait_for_workspaces(&hub, cx, 1);

        // 1. Add beta outside Repo Hub and switch back via `activate` on the already-known
        //    workspace: must refresh `available_workspaces` without clobbering active workspace,
        //    tab, or selection.
        backend_workspaces
            .lock()
            .unwrap()
            .push(make_test_workspace_summary(
                "project_beta",
                "beta",
                "/code/beta",
                "workspace_beta_main",
                "/code/beta",
                WorkspaceMode::CurrentCheckout,
                2_000,
                Some("main"),
            ));
        hub.update(cx, |view, cx| {
            view.activate(Some(ws_alpha.clone()), None, false, cx);
        });
        wait_for_workspaces(&hub, cx, 2);
        hub.read_with(cx, |view, _| {
            assert_eq!(view.current_workspace_id(), Some(ws_alpha.clone()));
            assert_eq!(view.active_tab, RepoHubTab::Branches);
            assert_eq!(view.selected_pr_number, Some(42));
            assert!(
                view.available_workspaces
                    .iter()
                    .any(|opt| opt.workspace_id == ws_beta)
            );
        });

        // 2. Add gamma and click Branches tab refresh (`RefreshLocalGit`).
        backend_workspaces
            .lock()
            .unwrap()
            .push(make_test_workspace_summary(
                "project_gamma",
                "gamma",
                "/code/gamma",
                "workspace_gamma_main",
                "/code/gamma",
                WorkspaceMode::CurrentCheckout,
                3_000,
                Some("main"),
            ));
        hub.update(cx, |view, cx| {
            view.handle_nsh_command(ForgeHubCommand::RefreshLocalGit, cx);
        });
        wait_for_workspaces(&hub, cx, 3);
        hub.read_with(cx, |view, _| {
            assert!(
                view.available_workspaces
                    .iter()
                    .any(|opt| opt.workspace_id == ws_gamma)
            );
        });

        // 3. Add delta and click Steward tab refresh (`RefreshSteward`).
        backend_workspaces
            .lock()
            .unwrap()
            .push(make_test_workspace_summary(
                "project_delta",
                "delta",
                "/code/delta",
                "workspace_delta_main",
                "/code/delta",
                WorkspaceMode::CurrentCheckout,
                4_000,
                Some("main"),
            ));
        hub.update(cx, |view, cx| {
            view.handle_nsh_command(ForgeHubCommand::RefreshSteward, cx);
        });
        wait_for_workspaces(&hub, cx, 4);
        hub.read_with(cx, |view, _| {
            assert!(
                view.available_workspaces
                    .iter()
                    .any(|opt| opt.workspace_id == ws_delta)
            );
        });
    }

    #[gpui::test]
    fn overlapping_non_fallback_refresh_preserves_pending_workspace_fallback(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_tokio::init);
        cx.update(gpui_component::init);
        cx.executor().allow_parking();

        let ws_alpha = WorkspaceId::parse("workspace_alpha_main").expect("valid workspace id");
        let backend_workspaces =
            Arc::new(std::sync::Mutex::new(vec![make_test_workspace_summary(
                "project_alpha",
                "alpha",
                "/code/alpha",
                "workspace_alpha_main",
                "/code/alpha",
                WorkspaceMode::CurrentCheckout,
                1_000,
                Some("main"),
            )]));
        let facade = forge_hub_test_facade(backend_workspaces);

        let (hub, cx) = cx.add_window_view(|window, cx| {
            let mut view = ForgeHubView::new(window, cx);
            // `set_backend` starts `refresh_available_workspaces(true, cx)`; immediately
            // overlap it with a non-fallback refresh (as `notify_forge_hub_workspaces_changed`
            // does during startup overview/context refresh).
            view.set_backend(facade, cx);
            view.refresh_available_workspaces(false, cx);
            view
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            cx.run_until_parked();
            if hub.read_with(cx, |view, _| {
                view.current_workspace_id() == Some(ws_alpha.clone())
            }) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        hub.read_with(cx, |view, _| {
            assert_eq!(view.current_workspace_id(), Some(ws_alpha));
            assert!(!view.pending_workspace_fallback);
            assert_eq!(view.available_workspaces.len(), 1);
        });
    }

    #[gpui::test]
    fn deleting_active_workspace_falls_back_then_clears_on_non_fallback_refresh(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_tokio::init);
        cx.update(gpui_component::init);
        cx.executor().allow_parking();

        let ws_alpha = WorkspaceId::parse("workspace_alpha_main").expect("valid workspace id");
        let ws_beta = WorkspaceId::parse("workspace_beta_main").expect("valid workspace id");
        let backend_workspaces = Arc::new(std::sync::Mutex::new(vec![
            make_test_workspace_summary(
                "project_alpha",
                "alpha",
                "/code/alpha",
                "workspace_alpha_main",
                "/code/alpha",
                WorkspaceMode::CurrentCheckout,
                1_000,
                Some("main"),
            ),
            make_test_workspace_summary(
                "project_beta",
                "beta",
                "/code/beta",
                "workspace_beta_main",
                "/code/beta",
                WorkspaceMode::CurrentCheckout,
                2_000,
                Some("main"),
            ),
        ]));
        let facade = forge_hub_test_facade(backend_workspaces.clone());

        let (hub, cx) = cx.add_window_view(|window, cx| {
            let mut view = ForgeHubView::new(window, cx);
            view.restore_persisted_state(
                RepoHubTab::ChangeRequests,
                Some(ws_alpha.clone()),
                RepoHubUiState::default(),
                true,
                cx,
            );
            view.set_backend(facade, cx);
            view
        });

        let wait_until = |hub: &Entity<ForgeHubView>,
                          cx: &mut gpui::VisualTestContext,
                          predicate: &dyn Fn(&ForgeHubView) -> bool,
                          desc: &str| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                cx.run_until_parked();
                if hub.read_with(cx, |view, _| predicate(view)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("timed out waiting for {desc}");
        };

        wait_until(
            &hub,
            cx,
            &|view| {
                view.available_workspaces.len() == 2
                    && view.current_workspace_id() == Some(ws_alpha.clone())
            },
            "initial two workspaces with alpha active",
        );

        // Delete active workspace alpha outside Repo Hub and notify via non-fallback refresh.
        backend_workspaces
            .lock()
            .unwrap()
            .retain(|summary| summary.workspace.id != ws_alpha);
        hub.update(cx, |view, cx| {
            view.refresh_available_workspaces(false, cx);
        });
        wait_until(
            &hub,
            cx,
            &|view| {
                view.available_workspaces.len() == 1
                    && view.current_workspace_id() == Some(ws_beta.clone())
            },
            "fallback to beta after active alpha deleted",
        );

        // Delete remaining workspace beta; active workspace_id must clear to None.
        backend_workspaces.lock().unwrap().clear();
        hub.update(cx, |view, cx| {
            view.refresh_available_workspaces(false, cx);
        });
        wait_until(
            &hub,
            cx,
            &|view| view.available_workspaces.is_empty() && view.current_workspace_id().is_none(),
            "clear workspace_id when all workspaces deleted",
        );
    }

    #[gpui::test]
    fn deep_link_activations_preserve_target_across_fallback_workspace_resolution(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_tokio::init);
        cx.update(gpui_component::init);
        cx.executor().allow_parking();

        let ws_alpha = WorkspaceId::parse("workspace_alpha_main").expect("valid workspace id");
        let backend_workspaces =
            Arc::new(std::sync::Mutex::new(vec![make_test_workspace_summary(
                "project_alpha",
                "alpha",
                "/code/alpha",
                "workspace_alpha_main",
                "/code/alpha",
                WorkspaceMode::CurrentCheckout,
                1_000,
                Some("main"),
            )]));
        let facade = forge_hub_test_facade(backend_workspaces);

        let (hub, cx) = cx.add_window_view(|window, cx| {
            let mut view = ForgeHubView::new(window, cx);
            view.set_backend(facade, cx);
            view
        });

        let wait_resolved = |hub: &Entity<ForgeHubView>, cx: &mut gpui::VisualTestContext| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                cx.run_until_parked();
                if hub.read_with(cx, |view, _| {
                    view.current_workspace_id() == Some(ws_alpha.clone())
                        && !view.pending_workspace_fallback
                }) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("timed out waiting for fallback workspace resolution");
        };

        // Wait for initial `set_backend` fallback before testing each deep-link entry.
        wait_resolved(&hub, cx);

        // 1. `activate_issue(None, 17, cx)` must keep Issues tab and issue #17 after fallback.
        let seq_before = hub.read_with(cx, |view, _| view.workspaces_seq);
        hub.update(cx, |view, cx| {
            view.activate_issue(None, 17, cx);
        });
        wait_resolved(&hub, cx);
        hub.read_with(cx, |view, _| {
            assert_eq!(view.current_workspace_id(), Some(ws_alpha.clone()));
            assert_eq!(view.active_tab, RepoHubTab::Issues);
            assert_eq!(view.selected_issue_number, Some(17));
            assert!(view.pending_fallback_target.is_none());
            assert_eq!(view.workspaces_seq, seq_before + 1);
        });

        // 2. `activate_ci_run(None, 9001, cx)` must keep CiRuns tab and run #9001 after fallback.
        let seq_before = hub.read_with(cx, |view, _| view.workspaces_seq);
        hub.update(cx, |view, cx| {
            view.activate_ci_run(None, 9001, cx);
        });
        wait_resolved(&hub, cx);
        hub.read_with(cx, |view, _| {
            assert_eq!(view.current_workspace_id(), Some(ws_alpha.clone()));
            assert_eq!(view.active_tab, RepoHubTab::CiRuns);
            assert_eq!(view.selected_ci_run_id, Some(9001));
            assert!(view.pending_fallback_target.is_none());
            assert_eq!(view.workspaces_seq, seq_before + 1);
        });

        // 3. `activate(None, Some(42), false, cx)` must keep PR #42 after fallback.
        let seq_before = hub.read_with(cx, |view, _| view.workspaces_seq);
        hub.update(cx, |view, cx| {
            view.activate(None, Some(42), false, cx);
        });
        wait_resolved(&hub, cx);
        hub.read_with(cx, |view, _| {
            assert_eq!(view.current_workspace_id(), Some(ws_alpha.clone()));
            assert_eq!(view.active_tab, RepoHubTab::ChangeRequests);
            assert_eq!(view.selected_pr_number, Some(42));
            assert!(view.pending_fallback_target.is_none());
            assert_eq!(view.workspaces_seq, seq_before + 1);
        });

        // 4. `activate(None, None, true, cx)` must keep CreatePr modal open after fallback.
        let seq_before = hub.read_with(cx, |view, _| view.workspaces_seq);
        hub.update(cx, |view, cx| {
            view.activate(None, None, true, cx);
        });
        wait_resolved(&hub, cx);
        hub.read_with(cx, |view, _| {
            assert_eq!(view.current_workspace_id(), Some(ws_alpha.clone()));
            assert_eq!(view.active_tab, RepoHubTab::ChangeRequests);
            assert_eq!(view.create_mode, CreateComposerMode::CreatePr);
            assert!(view.pending_fallback_target.is_none());
            assert_eq!(view.workspaces_seq, seq_before + 1);
        });
    }
}
