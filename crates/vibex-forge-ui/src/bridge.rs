//! Typed bidirectional bridge between the GPUI desktop host and the embedded
//! Native Shell (`nsh`) Repo Hub root component.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use vibex_core::{
    BotAvatar, BotId, ChangeRequestDetail, ChangeRequestSummary, CiTriageOutcome,
    ForgeAutomationRun, ForgeCapabilities, ForgeCiJob, ForgeDiffFile, ForgeGitHubAppProfile,
    ForgeIssueDetail, ForgeIssueSummary, ForgeProjectBoard, ForgeReadiness, ForgeReleaseDetail,
    ForgeReleaseSummary, ForgeRepoConventions, ForgeRepoRef, ForgeReviewDraft,
    ForgeStewardWorkflow, ForgeWorkflowDefinition, ForgeWorkflowRun, GitBranchSummary,
    GitCommitDetail, GitCommitSummary, GitRemoteSummary, MergeMethod, PreviewPrOutcome,
    RedactedLogTail, RepoAutomationPolicy, RepoStewardBinding, ReviewEvent, StewardAuthIdentity,
    VibexSessionId, WorkspaceId,
};
use vibex_ui::{RepoHubTab, StewardActivityFilter, StewardPendingOffer};

pub const DEFAULT_LIST_PANE_WIDTH: f32 = 324.0;
pub const MIN_LIST_PANE_WIDTH: f32 = 260.0;
pub const MAX_LIST_PANE_WIDTH: f32 = 440.0;
pub const MIN_DETAIL_PANE_WIDTH: f32 = 420.0;

/// Clamps the master list pane width against both absolute bounds and the
/// current stage width so the detail pane always retains readable room.
pub fn clamp_list_pane_width(desired: f32, stage_width: f32) -> f32 {
    if !desired.is_finite() {
        return DEFAULT_LIST_PANE_WIDTH;
    }
    let max_by_stage = if stage_width > MIN_DETAIL_PANE_WIDTH + MIN_LIST_PANE_WIDTH {
        (stage_width - MIN_DETAIL_PANE_WIDTH).min(MAX_LIST_PANE_WIDTH)
    } else {
        MAX_LIST_PANE_WIDTH
    };
    desired.clamp(MIN_LIST_PANE_WIDTH, max_by_stage.max(MIN_LIST_PANE_WIDTH))
}

/// Packed `0xRRGGBBAA` color copied across the GPUI → NSH bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ThemeRgba(pub u32);

/// Locale mirrored from the host application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ForgeHubLocale {
    #[default]
    En,
    ZhCn,
    ZhTw,
    Ja,
    Ko,
    De,
    Fr,
    Es,
    PtBr,
    Ru,
}

impl ForgeHubLocale {
    pub const fn from_shared(locale: vibex_ui::locale::Locale) -> Self {
        match locale {
            vibex_ui::locale::Locale::En => Self::En,
            vibex_ui::locale::Locale::ZhCn => Self::ZhCn,
            vibex_ui::locale::Locale::ZhTw => Self::ZhTw,
            vibex_ui::locale::Locale::Ja => Self::Ja,
            vibex_ui::locale::Locale::Ko => Self::Ko,
            vibex_ui::locale::Locale::De => Self::De,
            vibex_ui::locale::Locale::Fr => Self::Fr,
            vibex_ui::locale::Locale::Es => Self::Es,
            vibex_ui::locale::Locale::PtBr => Self::PtBr,
            vibex_ui::locale::Locale::Ru => Self::Ru,
        }
    }

    pub const fn shared(self) -> vibex_ui::locale::Locale {
        match self {
            Self::En => vibex_ui::locale::Locale::En,
            Self::ZhCn => vibex_ui::locale::Locale::ZhCn,
            Self::ZhTw => vibex_ui::locale::Locale::ZhTw,
            Self::Ja => vibex_ui::locale::Locale::Ja,
            Self::Ko => vibex_ui::locale::Locale::Ko,
            Self::De => vibex_ui::locale::Locale::De,
            Self::Fr => vibex_ui::locale::Locale::Fr,
            Self::Es => vibex_ui::locale::Locale::Es,
            Self::PtBr => vibex_ui::locale::Locale::PtBr,
            Self::Ru => vibex_ui::locale::Locale::Ru,
        }
    }

    pub fn tr(self, en: &'static str, zh_cn: &'static str, zh_tw: &'static str) -> &'static str {
        match self {
            Self::En => en,
            Self::ZhCn => zh_cn,
            Self::ZhTw => zh_tw,
            other => {
                let shared = vibex_ui::locale_copy::localized(other.shared(), en);
                if shared.is_empty() { en } else { shared }
            }
        }
    }

    pub fn tr_fmt(
        self,
        en: &'static str,
        zh_cn: &'static str,
        zh_tw: &'static str,
        args: &[(&str, String)],
    ) -> String {
        let mut out = self.tr(en, zh_cn, zh_tw).to_string();
        for (name, val) in args {
            out = out.replace(&format!("{{{name}}}"), val);
        }
        out
    }
}

/// Active theme palette pushed from `cx.theme()` so the embedded NSH surface
/// blends seamlessly into the desktop window in both light and dark modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForgeHubThemePalette {
    pub dark: bool,
    pub sidebar_bg: ThemeRgba,
    pub canvas_bg: ThemeRgba,
    pub surface_card: ThemeRgba,
    pub surface_elevated: ThemeRgba,
    pub surface_subtle: ThemeRgba,
    pub surface_hover: ThemeRgba,
    pub surface_active: ThemeRgba,
    pub pill_track: ThemeRgba,
    pub input_bg: ThemeRgba,
    pub border: ThemeRgba,
    pub border_subtle: ThemeRgba,
    pub border_strong: ThemeRgba,
    pub fg: ThemeRgba,
    pub fg_secondary: ThemeRgba,
    pub fg_muted: ThemeRgba,
    pub primary: ThemeRgba,
    pub primary_hover: ThemeRgba,
    pub primary_fg: ThemeRgba,
    pub info: ThemeRgba,
    pub success: ThemeRgba,
    pub warning: ThemeRgba,
    pub danger: ThemeRgba,
    pub danger_fg: ThemeRgba,
    pub merged: ThemeRgba,
    pub scrim: ThemeRgba,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ForgeHubAppearance {
    pub interface_font_size_px: u16,
    pub code_font_size_px: u16,
    pub window_scale_percent: u16,
    pub code_font_family: Option<String>,
    pub reduced_motion: bool,
}

impl Default for ForgeHubAppearance {
    fn default() -> Self {
        Self {
            interface_font_size_px: 14,
            code_font_size_px: 13,
            window_scale_percent: 100,
            code_font_family: None,
            reduced_motion: false,
        }
    }
}

impl ForgeHubAppearance {
    pub fn ui_font_scale(&self) -> f32 {
        self.font_scale() * self.ui_scale()
    }

    /// Proportional interface zoom factor for `nsh_platform_gpui::AppView::set_ui_scale`.
    pub fn ui_scale(&self) -> f32 {
        (self.window_scale_percent.clamp(75, 200) as f32) / 100.0
    }

    /// Relative typography scale for `nsh_platform_gpui::AppView::set_font_scale`
    /// when paired with [`Self::ui_scale`].
    pub fn font_scale(&self) -> f32 {
        (self.interface_font_size_px.clamp(11, 22) as f32) / 14.0
    }

    pub fn code_font_base_px(&self) -> f32 {
        let code_px = self.code_font_size_px.clamp(10, 22) as f32;
        let iface_ratio = (self.interface_font_size_px.clamp(11, 22) as f32) / 14.0;
        (code_px / iface_ratio).clamp(9.0, 22.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrSubTab {
    #[default]
    Overview,
    Checks,
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrQuickFilter {
    Mine,
    ReviewRequested,
    Draft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CiStatusFilter {
    #[default]
    All,
    Failing,
    Passing,
    Running,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CreateComposerMode {
    #[default]
    None,
    CreatePr,
    CreateIssue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingMergeConfirmation {
    pub repo: ForgeRepoRef,
    pub pr_number: u64,
    pub head_sha: String,
    pub title: String,
    pub method: MergeMethod,
    pub delete_branch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingForkPreviewConfirmation {
    pub pr_number: u64,
    pub head_ref: String,
    pub author_login: String,
}

/// Lightweight Bot descriptor projected into the Repo Hub Steward picker.
#[derive(Debug, Clone, PartialEq)]
pub struct ForgeStewardBotOption {
    pub id: BotId,
    pub name: String,
    pub slug: String,
    pub avatar: BotAvatar,
    pub paused: bool,
    pub is_repo_steward_template: bool,
}

/// Registered project/workspace option displayed in the Repo Hub scope switcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeHubWorkspaceOption {
    pub workspace_id: WorkspaceId,
    pub project_name: String,
    pub display_path: String,
    pub repo_full_name: Option<String>,
    pub git_branch: Option<String>,
    pub is_worktree: bool,
}

/// Shared immutable payload wrapper with O(1) pointer-identity fast-path equality.
///
/// Cloning bumps the underlying [`Arc`] refcount instead of deep-copying heavy
/// collections or detail structs, and [`PartialEq`] short-circuits via
/// [`Arc::ptr_eq`] before falling back to structural comparison.
#[repr(transparent)]
#[derive(Debug)]
pub struct PtrEqArc<T>(pub Arc<T>);

impl<T> PtrEqArc<T> {
    #[inline]
    pub fn new(value: T) -> Self {
        Self(Arc::new(value))
    }

    #[inline]
    pub fn as_arc(&self) -> &Arc<T> {
        &self.0
    }

    #[inline]
    pub fn into_arc(self) -> Arc<T> {
        self.0
    }

    #[inline]
    pub fn ptr_eq(this: &Self, other: &Self) -> bool {
        Arc::ptr_eq(&this.0, &other.0)
    }

    /// Copy-on-write mutable access: mutates in place if uniquely owned, or
    /// clones into a fresh allocation when shared with a previous snapshot so
    /// subsequent `PartialEq` checks observe the new pointer.
    #[inline]
    pub fn make_mut(&mut self) -> &mut T
    where
        T: Clone,
    {
        Arc::make_mut(&mut self.0)
    }
}

impl<T> PtrEqArc<Vec<T>> {
    /// Clears the underlying vector without cloning when shared and without
    /// churning the `Arc` pointer when already empty.
    #[inline]
    pub fn clear_cow(&mut self) {
        if self.0.is_empty() {
            return;
        }
        if let Some(vec) = Arc::get_mut(&mut self.0) {
            vec.clear();
        } else {
            *self = Self(Arc::new(Vec::new()));
        }
    }
}

impl<T> Clone for PtrEqArc<T> {
    #[inline]
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: Default> Default for PtrEqArc<T> {
    #[inline]
    fn default() -> Self {
        Self(Arc::new(T::default()))
    }
}

impl<T> std::ops::Deref for PtrEqArc<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> AsRef<T> for PtrEqArc<T> {
    #[inline]
    fn as_ref(&self) -> &T {
        &self.0
    }
}

impl<T> From<T> for PtrEqArc<T> {
    #[inline]
    fn from(value: T) -> Self {
        Self(Arc::new(value))
    }
}

impl<T> From<Arc<T>> for PtrEqArc<T> {
    #[inline]
    fn from(arc: Arc<T>) -> Self {
        Self(arc)
    }
}

impl<'a, T> IntoIterator for &'a PtrEqArc<T>
where
    &'a T: IntoIterator,
{
    type Item = <&'a T as IntoIterator>::Item;
    type IntoIter = <&'a T as IntoIterator>::IntoIter;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        (&*self.0).into_iter()
    }
}

impl<T: PartialEq> PartialEq for PtrEqArc<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
    }
}

impl<T: Eq> Eq for PtrEqArc<T> {}

/// Complete immutable snapshot projected from the GPUI desktop host into NSH.
#[derive(Debug, Clone, PartialEq)]
pub struct ForgeHubSnapshot {
    pub revision: u64,
    /// Monotonic sequence incremented each time the user opens Repo Hub from
    /// the sidebar so the page replays its entrance reveal.
    pub enter_seq: u64,
    /// Whether Repo Hub is currently presented on screen. While `false`, the
    /// retained surface parks its entrance channels at their initial hidden
    /// keyframes so returning from the sidebar never flashes stale content.
    pub page_visible: bool,
    pub locale: ForgeHubLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<ForgeHubThemePalette>,
    pub appearance: ForgeHubAppearance,
    pub now_ms: i64,

    pub workspace_id: Option<WorkspaceId>,
    /// Canonical dropdown option ID corresponding to [`Self::workspace_id`].
    /// When Repo Hub is opened from a worktree session, `workspace_id` keeps
    /// the worktree ID for branch-aware actions while `active_workspace_option_id`
    /// points to that project's canonical entry in `available_workspaces`.
    pub active_workspace_option_id: Option<WorkspaceId>,
    pub available_workspaces: PtrEqArc<Vec<ForgeHubWorkspaceOption>>,
    pub all_projects_scope: bool,
    pub readiness: Option<ForgeReadiness>,
    pub capabilities: ForgeCapabilities,
    pub repo: Option<ForgeRepoRef>,
    pub conventions: ForgeRepoConventions,

    pub active_tab: RepoHubTab,
    pub state_filter: String,
    pub quick_filter: Option<PrQuickFilter>,
    pub search_query: String,
    pub loading: bool,
    pub refreshing: bool,
    pub loading_more: bool,
    pub detail_loading: bool,
    pub detail_refreshing: bool,
    pub diff_loading: bool,
    pub jobs_loading: bool,
    pub release_detail_loading: bool,
    pub log_loading: bool,
    pub busy_action: bool,
    pub error_message: Option<String>,
    pub notice_message: Option<String>,

    pub prs: PtrEqArc<Vec<ChangeRequestSummary>>,
    pub open_pr_count: Option<usize>,
    pub pr_next_cursor: Option<String>,
    pub selected_pr_number: Option<u64>,
    pub selected_pr_detail: Option<PtrEqArc<ChangeRequestDetail>>,
    pub selected_pr_diff: PtrEqArc<Vec<ForgeDiffFile>>,
    pub selected_pr_drafts: PtrEqArc<Vec<ForgeReviewDraft>>,
    pub pr_sub_tab: PrSubTab,
    pub active_preview: Option<PreviewPrOutcome>,

    pub issues: PtrEqArc<Vec<ForgeIssueSummary>>,
    pub open_issue_count: Option<usize>,
    pub issue_next_cursor: Option<String>,
    pub selected_issue_number: Option<u64>,
    pub selected_issue_detail: Option<PtrEqArc<ForgeIssueDetail>>,

    pub ci_runs: PtrEqArc<Vec<ForgeWorkflowRun>>,
    pub ci_workflows: PtrEqArc<Vec<ForgeWorkflowDefinition>>,
    pub selected_ci_run_id: Option<u64>,
    pub ci_status_filter: CiStatusFilter,
    pub ci_workflow_filter: Option<String>,
    pub selected_ci_jobs: PtrEqArc<Vec<ForgeCiJob>>,
    pub selected_log_tail: Option<PtrEqArc<RedactedLogTail>>,
    pub ci_triage_running: bool,
    pub selected_ci_triage: Option<PtrEqArc<CiTriageOutcome>>,
    pub dispatch_workflow_open: bool,

    pub releases: PtrEqArc<Vec<ForgeReleaseSummary>>,
    pub selected_release_tag: Option<String>,
    pub selected_release_detail: Option<PtrEqArc<ForgeReleaseDetail>>,
    pub create_release_draft_open: bool,

    pub project_boards: PtrEqArc<Vec<ForgeProjectBoard>>,
    pub selected_board_id: Option<String>,

    pub is_git_repo: bool,
    pub git_branches: PtrEqArc<Vec<GitBranchSummary>>,
    pub git_remotes: PtrEqArc<Vec<GitRemoteSummary>>,
    pub git_history: PtrEqArc<Vec<GitCommitSummary>>,
    pub git_history_has_more: bool,
    pub git_history_all_branches: bool,
    pub git_history_branch_filter: Option<String>,
    pub git_history_search: String,
    pub git_loading: bool,
    pub git_mutating: bool,
    pub selected_commit_hash: Option<String>,
    pub selected_commit_detail: Option<PtrEqArc<GitCommitDetail>>,
    pub commit_detail_loading: bool,

    pub steward_binding: Option<RepoStewardBinding>,
    pub steward_runs: PtrEqArc<Vec<ForgeAutomationRun>>,
    pub steward_workflows: PtrEqArc<Vec<ForgeStewardWorkflow>>,
    pub steward_pending_offers: PtrEqArc<Vec<StewardPendingOffer>>,
    pub steward_active_worker_count: usize,
    pub steward_quota_resume_at_ms: Option<i64>,
    pub steward_bots: PtrEqArc<Vec<ForgeStewardBotOption>>,
    pub github_app_profiles: PtrEqArc<Vec<ForgeGitHubAppProfile>>,
    pub pending_steward_auth_identity: Option<StewardAuthIdentity>,
    pub github_app_modal_open: bool,
    pub github_app_saving: bool,
    pub github_app_error: Option<String>,
    pub steward_loading: bool,
    pub steward_saving: bool,
    pub steward_activity_filter: StewardActivityFilter,
    pub list_pane_width: f32,

    pub create_mode: CreateComposerMode,
    pub ai_review_running: bool,
    pub ai_draft_running: bool,
    pub drafted_pr_proposal: Option<(u64, String, String)>,
    pub pending_merge: Option<PendingMergeConfirmation>,
    pub pending_fork_preview: Option<PendingForkPreviewConfirmation>,
}

impl Default for ForgeHubSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            enter_seq: 0,
            page_visible: true,
            locale: ForgeHubLocale::En,
            dark_mode: false,
            theme_palette: None,
            appearance: ForgeHubAppearance::default(),
            now_ms: 0,
            workspace_id: None,
            active_workspace_option_id: None,
            available_workspaces: PtrEqArc::default(),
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
            prs: PtrEqArc::default(),
            open_pr_count: None,
            pr_next_cursor: None,
            selected_pr_number: None,
            selected_pr_detail: None,
            selected_pr_diff: PtrEqArc::default(),
            selected_pr_drafts: PtrEqArc::default(),
            pr_sub_tab: PrSubTab::Overview,
            active_preview: None,
            issues: PtrEqArc::default(),
            open_issue_count: None,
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
            steward_activity_filter: StewardActivityFilter::All,
            list_pane_width: DEFAULT_LIST_PANE_WIDTH,
            create_mode: CreateComposerMode::None,
            ai_review_running: false,
            ai_draft_running: false,
            drafted_pr_proposal: None,
            pending_merge: None,
            pending_fork_preview: None,
        }
    }
}

impl ForgeHubSnapshot {
    /// Returns the workspace ID that should match against
    /// [`Self::available_workspaces`] for header labels and dropdown selection
    /// highlights.
    pub fn selected_workspace_option_id(&self) -> Option<&WorkspaceId> {
        self.active_workspace_option_id
            .as_ref()
            .or(self.workspace_id.as_ref())
    }
}

/// Typed commands dispatched from NSH UI actions back to the GPUI host.
#[derive(Debug, Clone)]
pub enum ForgeHubCommand {
    Refresh,
    SetAllProjectsScope(bool),
    SelectWorkspace(WorkspaceId),
    OpenProjectFolder,
    SelectTab(RepoHubTab),
    SelectStateFilter(String),
    ToggleQuickFilter(PrQuickFilter),
    ApplySearch(String),
    ClearSearch,
    LoadMore,

    SelectPr(u64),
    OpenLinkedPr(u64),
    SelectPrSubTab(PrSubTab),
    ToggleFileViewed {
        file_path: String,
        currently_viewed: bool,
    },
    AddReviewDraft {
        file_path: String,
        line_number: Option<u32>,
        side: Option<String>,
        body: String,
    },
    DeleteReviewDraft(String),
    SubmitPrReview {
        event: ReviewEvent,
        body: String,
    },
    ReplyReviewThread {
        pr_number: u64,
        thread_id: String,
        body: String,
    },
    SetReviewThreadResolved {
        pr_number: u64,
        thread_id: String,
        resolved: bool,
    },
    HandoffAddressReview,
    HandoffResolveConflicts,
    RunDeepAiPrReview {
        deep_multi_expert: bool,
    },
    OpenMergeModal,
    CancelMergeModal,
    SetMergeMethod(MergeMethod),
    SetMergeDeleteBranch(bool),
    ConfirmMergePr,
    CloseSelectedPr,
    UpdatePrMetadata {
        pr_number: u64,
        title: Option<String>,
        body: Option<String>,
        add_labels: Vec<String>,
        remove_labels: Vec<String>,
        add_assignees: Vec<String>,
        remove_assignees: Vec<String>,
    },
    StartPrPreview {
        confirmed_external_fork: bool,
    },
    CancelForkPreviewModal,
    TeardownPrPreview,

    SelectIssue(u64),
    OpenLinkedIssue(u64),
    SubmitIssueComment {
        body: String,
    },
    UpdateIssueMetadata {
        issue_number: u64,
        title: Option<String>,
        body: Option<String>,
        add_labels: Vec<String>,
        remove_labels: Vec<String>,
        add_assignees: Vec<String>,
        remove_assignees: Vec<String>,
    },
    SetIssueState {
        issue_number: u64,
        closed: bool,
    },
    WorkOnSelectedIssue,
    DispatchSelectedIssueToBot,

    SelectCiRun(u64),
    SetCiStatusFilter(CiStatusFilter),
    SetCiWorkflowFilter(Option<String>),
    ResetCiFilters,
    LoadFailedCiLog {
        run_id: u64,
        repo: Option<ForgeRepoRef>,
        send_to_agent: bool,
    },
    RerunCiRun {
        run_id: u64,
        repo: Option<ForgeRepoRef>,
    },
    CancelCiRun {
        run_id: u64,
        repo: Option<ForgeRepoRef>,
    },
    TriageCiRun {
        run_id: u64,
        repo: Option<ForgeRepoRef>,
    },
    OpenDispatchWorkflowModal,
    CloseDispatchWorkflowModal,
    DispatchWorkflow {
        workflow_id: String,
        git_ref: String,
        inputs: std::collections::BTreeMap<String, String>,
    },

    SelectRelease(String),
    OpenCreateReleaseDraftModal,
    CloseCreateReleaseDraftModal,
    CreateReleaseDraft {
        tag_name: String,
        target_commitish: Option<String>,
        title: String,
        notes: String,
        prerelease: bool,
    },
    SelectProjectBoard(String),
    MoveProjectItemStatus {
        board_id: String,
        item_id: String,
        field_id: String,
        option_id: Option<String>,
        target_column_name: String,
    },
    CreateProjectDraftIssue {
        board_id: String,
        title: String,
        body: String,
        status_field_id: Option<String>,
        status_option_id: Option<String>,
    },
    WorkOnBoardIssue {
        issue_number: u64,
        title: String,
    },
    DispatchBoardIssueToBot {
        issue_number: u64,
    },

    RefreshLocalGit,
    SelectGitHistoryScope {
        all_branches: bool,
        ref_name: Option<String>,
    },
    SearchGitHistory(String),
    LoadMoreGitHistory,
    SelectGitCommit(String),
    CheckoutGitBranch(String),
    CreateGitBranch {
        name: String,
        base_ref: Option<String>,
        checkout: bool,
    },
    RenameGitBranch {
        old_name: String,
        new_name: String,
    },
    DeleteGitBranch {
        name: String,
        force: bool,
    },
    FetchGitRemotes,

    BindRepoSteward {
        bot_id: BotId,
        also_grant_project: bool,
        policy: RepoAutomationPolicy,
        poll_interval_secs: u32,
        daily_budget_micro_usd: Option<u64>,
        max_concurrent_workers: u32,
    },
    CreateAndBindRepoSteward {
        also_grant_project: bool,
        policy: RepoAutomationPolicy,
        poll_interval_secs: u32,
        daily_budget_micro_usd: Option<u64>,
        max_concurrent_workers: u32,
    },
    UnbindRepoSteward,
    SetRepoStewardEnabled(bool),
    RefreshSteward,
    OpenGitHubAppModal,
    CloseGitHubAppModal,
    SaveGitHubAppProfile {
        host: String,
        app_id: u64,
        private_key_path: Option<String>,
        private_key_pem: Option<String>,
    },
    DeleteGitHubAppProfile {
        profile_id: String,
    },
    SelectStewardGitHubApp {
        profile_id: String,
    },
    SelectStewardInheritedCli,
    AcceptStewardOffer {
        bot_id: BotId,
        offer_id: String,
    },
    OpenLinkedSession(VibexSessionId),
    SetStewardActivityFilter(StewardActivityFilter),
    SetListPaneWidth(f32),

    OpenCreateModal(CreateComposerMode),
    CloseCreateModal,
    DraftPrWithAi,
    SubmitCreate {
        title: String,
        body: String,
        draft: bool,
    },

    CopyText {
        text: String,
        toast: String,
    },
    OpenExternalUrl(String),
    InsertComposerSnippet(String),
    DismissBanner,
}

/// Thread-safe bridge connecting the GPUI `ForgeHubView` host and NSH `ForgeHubRoot`.
pub struct ForgeHubBridge {
    latest: Mutex<Arc<ForgeHubSnapshot>>,
    snapshot_subs: Mutex<Vec<UnboundedSender<Arc<ForgeHubSnapshot>>>>,
    command_tx: UnboundedSender<ForgeHubCommand>,
    reduced_motion: AtomicBool,
}

impl ForgeHubBridge {
    pub fn new(
        initial: impl Into<Arc<ForgeHubSnapshot>>,
    ) -> (Arc<Self>, UnboundedReceiver<ForgeHubCommand>) {
        let initial = initial.into();
        let initial_reduced = initial.appearance.reduced_motion;
        let (command_tx, command_rx) = mpsc::unbounded();
        let bridge = Arc::new(Self {
            latest: Mutex::new(initial),
            snapshot_subs: Mutex::new(Vec::new()),
            command_tx,
            reduced_motion: AtomicBool::new(initial_reduced),
        });
        (bridge, command_rx)
    }

    pub fn set_reduced_motion(&self, reduced: bool) {
        self.reduced_motion.store(reduced, Ordering::Relaxed);
    }

    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion.load(Ordering::Relaxed)
    }

    pub fn push_snapshot(&self, snapshot: impl Into<Arc<ForgeHubSnapshot>>) {
        let shared = snapshot.into();
        self.reduced_motion
            .store(shared.appearance.reduced_motion, Ordering::Relaxed);
        *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = Arc::clone(&shared);
        let mut subs = self.snapshot_subs.lock().unwrap_or_else(|e| e.into_inner());
        subs.retain(|tx| tx.unbounded_send(Arc::clone(&shared)).is_ok());
    }

    pub fn latest_snapshot(&self) -> Arc<ForgeHubSnapshot> {
        Arc::clone(&self.latest.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn subscribe_snapshots(&self) -> UnboundedReceiver<Arc<ForgeHubSnapshot>> {
        let (tx, rx) = mpsc::unbounded();
        let mut subs = self.snapshot_subs.lock().unwrap_or_else(|e| e.into_inner());
        subs.retain(|s| !s.is_closed());
        subs.push(tx);
        rx
    }

    pub fn send(&self, cmd: ForgeHubCommand) {
        let _ = self.command_tx.unbounded_send(cmd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forge_hub_bridge_recovers_from_poisoned_mutexes() {
        let mut initial = ForgeHubSnapshot::default();
        initial.appearance.reduced_motion = true;
        let (bridge, _cmd_rx) = ForgeHubBridge::new(initial);

        let poison_latest = Arc::clone(&bridge);
        let _ = std::thread::spawn(move || {
            let _guard = poison_latest.latest.lock().unwrap();
            panic!("poison latest mutex");
        })
        .join();
        assert!(bridge.latest.is_poisoned());

        let poison_subs = Arc::clone(&bridge);
        let _ = std::thread::spawn(move || {
            let _guard = poison_subs.snapshot_subs.lock().unwrap();
            panic!("poison snapshot_subs mutex");
        })
        .join();
        assert!(bridge.snapshot_subs.is_poisoned());

        // Reading latest_snapshot recovers the stored snapshot instead of falling back to default.
        assert!(bridge.latest_snapshot().appearance.reduced_motion);

        // Subscribing and pushing continue to work across poisoned mutexes.
        let mut rx = bridge.subscribe_snapshots();
        let mut updated = ForgeHubSnapshot {
            revision: 42,
            notice_message: Some("recovered".to_string()),
            ..Default::default()
        };
        updated.appearance.reduced_motion = false;
        bridge.push_snapshot(updated);

        let latest = bridge.latest_snapshot();
        assert_eq!(latest.revision, 42);
        assert!(!latest.appearance.reduced_motion);
        assert_eq!(latest.notice_message.as_deref(), Some("recovered"));

        let delivered = rx
            .try_recv()
            .expect("subscriber should receive snapshot after poison recovery");
        assert_eq!(delivered.revision, 42);
        assert_eq!(delivered.notice_message.as_deref(), Some("recovered"));
    }

    #[test]
    fn subscribe_snapshots_prunes_closed_subscribers() {
        let (bridge, _cmd_rx) = ForgeHubBridge::new(ForgeHubSnapshot::default());

        for _ in 0..5 {
            let rx = bridge.subscribe_snapshots();
            drop(rx);
        }

        let live_rx = bridge.subscribe_snapshots();
        let subs_len = bridge
            .snapshot_subs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        assert_eq!(
            subs_len, 1,
            "subscribe_snapshots must prune closed subscribers before adding a new one"
        );
        drop(live_rx);
    }

    #[test]
    fn bridge_delivers_shared_arc_snapshots_without_deep_cloning() {
        let (bridge, _cmd_rx) = ForgeHubBridge::new(ForgeHubSnapshot::default());
        let mut sub_a = bridge.subscribe_snapshots();
        let mut sub_b = bridge.subscribe_snapshots();

        let pushed = Arc::new(ForgeHubSnapshot {
            revision: 7,
            notice_message: Some("zero-copy".to_string()),
            ..Default::default()
        });
        bridge.push_snapshot(Arc::clone(&pushed));

        let latest = bridge.latest_snapshot();
        let got_a = sub_a.try_recv().expect("sub_a should receive snapshot");
        let got_b = sub_b.try_recv().expect("sub_b should receive snapshot");

        assert!(Arc::ptr_eq(&pushed, &latest));
        assert!(Arc::ptr_eq(&pushed, &got_a));
        assert!(Arc::ptr_eq(&pushed, &got_b));
    }

    #[test]
    fn ptr_eq_arc_shares_pointer_until_make_mut_copy_on_write_invalidates() {
        let mut payload = PtrEqArc::new(vec!["file_a.rs".to_string(), "file_b.rs".to_string()]);
        let snapshot_copy = payload.clone();

        // Identical pointer: O(1) ptr_eq fast-path and structural equality.
        assert!(PtrEqArc::ptr_eq(&payload, &snapshot_copy));
        assert_eq!(payload, snapshot_copy);

        // Copy-on-write mutation allocates a new backing Vec, leaving snapshot_copy untouched.
        payload.make_mut().push("file_c.rs".to_string());
        assert!(!PtrEqArc::ptr_eq(&payload, &snapshot_copy));
        assert_ne!(payload, snapshot_copy);
        assert_eq!(snapshot_copy.len(), 2);
        assert_eq!(payload.len(), 3);

        // Clearing a shared non-empty PtrEqArc<Vec<_>> drops the shared link cleanly.
        let before_clear = payload.clone();
        payload.clear_cow();
        assert!(!PtrEqArc::ptr_eq(&payload, &before_clear));
        assert!(payload.is_empty());
        assert_eq!(before_clear.len(), 3);

        // Clearing an already-empty PtrEqArc<Vec<_>> preserves its Arc pointer.
        let empty_copy = payload.clone();
        payload.clear_cow();
        assert!(PtrEqArc::ptr_eq(&payload, &empty_copy));
    }
}
