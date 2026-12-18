//! Native mobile Repo Hub (Forge) screen and compact Changes branch PR/CI card.
//!
//! Renders Pull Requests / Merge Requests, Issues, CI Runs, and Releases in a
//! compact native mobile hierarchy (L1 list → L2 PR/Issue detail → L3 create PR)
//! backed by the host runtime's `ForgeBackend`, plus the 5-state PR/CI summary
//! card embedded inside `WorkbenchTab::Changes`.

use std::rc::Rc;

use nsh_base::button;
use nsh_core::prelude::*;

use crate::{
    copy, theme,
    ui::{action, field, surface},
};

/// Semantic tone used by Forge status badges and branch cards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ForgeTone {
    #[default]
    Neutral,
    Success,
    Warning,
    Danger,
    Accent,
}

impl ForgeTone {
    pub(crate) fn color(self) -> Hsla {
        match self {
            Self::Neutral => theme::text_muted(),
            Self::Success => theme::accent_success(),
            Self::Warning => theme::accent_yellow(),
            Self::Danger => theme::accent_red(),
            Self::Accent => theme::primary(),
        }
    }
}

/// Capability-driven L1 tabs inside Repo Hub.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ForgeTabView {
    #[default]
    PullRequests,
    Issues,
    CiRuns,
    Releases,
    Automation,
}

impl ForgeTabView {
    pub fn label(self) -> &'static str {
        match self {
            Self::PullRequests => copy::text("PR", "PR", "PR"),
            Self::Issues => copy::text("Issues", "议题", "議題"),
            Self::CiRuns => copy::text("Actions", "Actions", "Actions"),
            Self::Releases => copy::text("Releases", "发布", "發布"),
            Self::Automation => copy::text("Steward", "管家", "管家"),
        }
    }

    pub fn is_primary_segment(self) -> bool {
        matches!(self, Self::PullRequests | Self::Issues | Self::CiRuns)
    }
}

/// Merge strategy selected inside the mobile L3 ConfirmMergeSheet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ForgeMergeMethodView {
    Merge,
    #[default]
    Squash,
    Rebase,
}

impl ForgeMergeMethodView {
    pub fn label(self) -> &'static str {
        match self {
            Self::Merge => copy::text("Merge", "合并", "合併"),
            Self::Squash => copy::text("Squash", "压缩", "壓縮"),
            Self::Rebase => copy::text("Rebase", "变基", "變基"),
        }
    }
}

/// Review decision selected inside the mobile L3 SubmitReviewSheet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ForgeReviewEventView {
    #[default]
    Comment,
    Approve,
    RequestChanges,
}

impl ForgeReviewEventView {
    pub fn label(self) -> &'static str {
        match self {
            Self::Comment => copy::text("Comment", "评论", "評論"),
            Self::Approve => copy::text("Approve", "批准", "批准"),
            Self::RequestChanges => copy::text("Request Changes", "要求修改", "要求修改"),
        }
    }
}

/// Filter chip values for PR / Issue lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ForgeStateFilter {
    #[default]
    Open,
    Closed,
    Merged,
    All,
}

impl ForgeStateFilter {
    pub fn as_query_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Merged => "merged",
            Self::All => "all",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Open => copy::text("Open", "开放", "開放"),
            Self::Closed => copy::text("Closed", "已关闭", "已關閉"),
            Self::Merged => copy::text("Merged", "已合并", "已合併"),
            Self::All => copy::text("All", "全部", "全部"),
        }
    }
}

/// Compact 5-state PR/CI card projected from `vibex_ui::project_branch_forge_card`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeBranchCardView {
    pub title: String,
    pub subtitle: String,
    pub tone: ForgeTone,
    pub primary_action_id: String,
    pub primary_label: String,
    pub secondary_action_id: Option<String>,
    pub secondary_label: Option<String>,
}

/// One PR/MR row in the L1 list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgePrRowView {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub head_branch: String,
    pub base_branch: String,
    pub state_label: String,
    pub state_tone: ForgeTone,
    pub check_label: String,
    pub check_tone: ForgeTone,
    pub review_label: Option<String>,
    pub additions: u32,
    pub deletions: u32,
    pub is_draft: bool,
    pub head_sha: String,
}

/// One Issue row in the L1 list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeIssueRowView {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub state_label: String,
    pub state_tone: ForgeTone,
    pub labels: Vec<String>,
    pub comments_count: u32,
    pub linked_session_count: usize,
}

/// One CI workflow/pipeline run row in the L1 list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeCiRowView {
    pub run_id: u64,
    pub workflow_name: String,
    pub head_branch: String,
    pub status_label: String,
    pub tone: ForgeTone,
    pub is_failing: bool,
    pub is_pending: bool,
}

/// One Release row in the L1 list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeReleaseRowView {
    pub tag_name: String,
    pub name: String,
    pub is_prerelease: bool,
    pub published_at: String,
}

/// One CI check row inside L2 PR detail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeCheckRowView {
    pub name: String,
    pub status_label: String,
    pub tone: ForgeTone,
    pub run_id: Option<u64>,
}

/// One workspace scope option presented in the L1 workspace switcher sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeWorkspaceOptionView {
    pub id: String,
    pub label: String,
    pub detail: String,
}

/// One selectable Bot option in the mobile Repo Steward assignment section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeStewardBotOptionView {
    pub id: String,
    pub name: String,
    pub paused: bool,
    pub is_steward_template: bool,
}

/// One policy rule row rendered in the mobile Repo Steward automation card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeStewardRuleRowView {
    pub key_index: u8,
    pub group_label: String,
    pub label: String,
    pub mode_label: String,
    pub mode_tone: ForgeTone,
}

/// One recent automation run audit row rendered in the mobile Repo Steward console.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeStewardRunRowView {
    pub id: String,
    pub event_label: String,
    pub entity_ref: String,
    pub status_label: String,
    pub status_tone: ForgeTone,
    pub decision_label: String,
    pub cost_label: Option<String>,
    pub time_label: String,
    pub summary: Option<String>,
    pub linked_pr: Option<u64>,
    pub linked_issue: Option<u64>,
}

/// One live end-to-end Steward workflow row rendered in the mobile Repo Steward console.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeStewardWorkflowRowView {
    pub id: String,
    pub stage_label: String,
    pub stage_tone: ForgeTone,
    pub step: u8,
    pub target_label: String,
    pub branch_name: Option<String>,
    pub retry_badge: Option<String>,
    pub summary: Option<String>,
    pub linked_pr: Option<u64>,
    pub linked_issue: Option<u64>,
}

/// One pending Steward approval card rendered in the mobile Repo Steward console.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeStewardOfferRowView {
    pub bot_id: String,
    pub offer_id: String,
    pub kind_label: String,
    pub kind_tone: ForgeTone,
    pub title: String,
    pub description: String,
    pub action_label: String,
    pub linked_pr: Option<u64>,
    pub linked_issue: Option<u64>,
}

/// Projected Repo Steward state for the active repository on mobile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForgeStewardStateView {
    pub revision: u64,
    pub bound: bool,
    pub enabled: bool,
    pub remote_only: bool,
    pub bot_id: Option<String>,
    pub bot_name: Option<String>,
    pub status_label: String,
    pub status_tone: ForgeTone,
    pub capsule_metric: String,
    pub worker_occupancy_label: String,
    pub pending_approval_count: usize,
    pub health_alert: Option<String>,
    pub budget_label: String,
    pub budget_ratio_pct: Option<u8>,
    pub preset_index: Option<u8>,
    pub rules: Vec<ForgeStewardRuleRowView>,
    pub bots: Vec<ForgeStewardBotOptionView>,
    pub workflows: Vec<ForgeStewardWorkflowRowView>,
    pub pending_offers: Vec<ForgeStewardOfferRowView>,
    pub runs: Vec<ForgeStewardRunRowView>,
    pub saving: bool,
}

/// One timeline or review comment row inside L2 PR / Issue detail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeCommentRowView {
    pub id: String,
    pub author: String,
    pub body: String,
    pub created_at: String,
}

/// One file/line-anchored code review thread inside L2 PR detail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeReviewThreadView {
    pub id: String,
    pub path: String,
    pub line: Option<u32>,
    pub is_resolved: bool,
    pub comments: Vec<ForgeCommentRowView>,
}

/// One changed file row inside L2 PR detail with server-persisted `Viewed` state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeDiffFileRowView {
    pub path: String,
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    pub viewed: bool,
    pub patch_preview: Option<String>,
}

/// Full L2 PR detail view model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgePrDetailView {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub body: String,
    pub state_label: String,
    pub state_tone: ForgeTone,
    pub head_branch: String,
    pub base_branch: String,
    pub head_sha: String,
    pub is_draft: bool,
    pub is_failing_ci: bool,
    pub can_merge: bool,
    pub can_approve: bool,
    pub checks: Vec<ForgeCheckRowView>,
    pub comments: Vec<ForgeCommentRowView>,
    pub review_threads: Vec<ForgeReviewThreadView>,
    pub files: Vec<ForgeDiffFileRowView>,
    pub linked_session_ids: Vec<String>,
}

/// Full L2 Issue detail view model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeIssueDetailView {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub body: String,
    pub state_label: String,
    pub state_tone: ForgeTone,
    pub labels: Vec<String>,
    pub comments: Vec<ForgeCommentRowView>,
    pub linked_session_count: usize,
    pub linked_session_ids: Vec<String>,
    pub linked_pr_numbers: Vec<u64>,
    pub linked_bot_item_ids: Vec<String>,
}

/// Which detail or action-sheet layer is currently pushed above the L1 Repo Hub list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ForgeDetailKind {
    #[default]
    None,
    Pr(Box<ForgePrDetailView>),
    Issue(Box<ForgeIssueDetailView>),
    CreatePr,
    CreateIssue,
    ConfirmMerge {
        pr_number: u64,
        title: String,
        head_sha: String,
    },
    SubmitReview {
        pr_number: u64,
        title: String,
        can_approve: bool,
    },
}

pub type ToggleFileViewedCallback = Rc<dyn Fn(u64, String, bool)>;
pub type PostCommentCallback = Rc<dyn Fn(bool, u64)>;
pub type MergePrCallback = Rc<dyn Fn(u64, String, ForgeMergeMethodView, bool)>;
pub type SubmitReviewCallback = Rc<dyn Fn(u64, ForgeReviewEventView, String)>;
pub type OpenConfirmMergeCallback = Rc<dyn Fn(u64, String, String)>;
pub type OpenSubmitReviewCallback = Rc<dyn Fn(u64, String, bool)>;
pub type QuoteCommentCallback = Rc<dyn Fn(String, String)>;

/// Reactive state and actions driving the mobile Repo Hub surface and Changes branch card.
#[derive(Clone)]
pub struct ForgeHost {
    pub feature_enabled: Signal<bool>,
    pub open: Signal<bool>,
    pub corner_status_tone: Signal<Option<ForgeTone>>,
    pub repo_label: Signal<Option<SharedString>>,
    pub workspaces: Signal<Vec<ForgeWorkspaceOptionView>>,
    pub active_workspace_id: Signal<Option<String>>,
    pub readiness_notice: Signal<Option<SharedString>>,
    pub stale: Signal<bool>,
    pub busy: Signal<bool>,
    pub has_more: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub notice: Signal<Option<SharedString>>,
    pub available_tabs: Signal<Vec<ForgeTabView>>,
    pub active_tab: Signal<ForgeTabView>,
    pub state_filter: Signal<ForgeStateFilter>,
    pub search_query: Signal<String>,
    pub review_requested_only: Signal<bool>,
    pub prs: Signal<Vec<ForgePrRowView>>,
    pub issues: Signal<Vec<ForgeIssueRowView>>,
    pub ci_runs: Signal<Vec<ForgeCiRowView>>,
    pub releases: Signal<Vec<ForgeReleaseRowView>>,
    pub steward: Signal<ForgeStewardStateView>,
    pub detail: Signal<ForgeDetailKind>,
    pub failed_log_tail: Signal<Option<SharedString>>,
    pub branch_card: Signal<Option<ForgeBranchCardView>>,
    pub comment_draft: Signal<String>,
    pub create_pr_title: Signal<String>,
    pub create_pr_body: Signal<String>,
    pub create_pr_base: Signal<String>,
    pub create_pr_head: Signal<String>,
    pub create_pr_draft: Signal<bool>,
    pub create_issue_title: Signal<String>,
    pub create_issue_body: Signal<String>,
    pub on_open: Rc<dyn Fn()>,
    pub on_close: Rc<dyn Fn()>,
    pub on_refresh: Rc<dyn Fn()>,
    pub on_load_more: Rc<dyn Fn()>,
    pub on_select_workspace: Rc<dyn Fn(String)>,
    pub on_select_tab: Rc<dyn Fn(ForgeTabView)>,
    pub on_select_filter: Rc<dyn Fn(ForgeStateFilter)>,
    pub on_submit_search: Rc<dyn Fn()>,
    pub on_toggle_review_requested: Rc<dyn Fn()>,
    pub on_open_pr: Rc<dyn Fn(u64)>,
    pub on_open_issue: Rc<dyn Fn(u64)>,
    pub on_open_session: Rc<dyn Fn(String)>,
    pub on_back_detail: Rc<dyn Fn()>,
    pub on_open_create_pr: Rc<dyn Fn()>,
    pub on_submit_create_pr: Rc<dyn Fn()>,
    pub on_open_create_issue: Rc<dyn Fn()>,
    pub on_submit_create_issue: Rc<dyn Fn()>,
    pub on_post_comment: PostCommentCallback,
    pub on_open_submit_review: OpenSubmitReviewCallback,
    pub on_submit_review: SubmitReviewCallback,
    pub on_open_confirm_merge: OpenConfirmMergeCallback,
    pub on_merge_pr: MergePrCallback,
    pub on_quote_comment: QuoteCommentCallback,
    pub on_toggle_file_viewed: ToggleFileViewedCallback,
    pub on_load_failed_log: Rc<dyn Fn(u64)>,
    pub on_rerun_ci: Rc<dyn Fn(u64)>,
    pub on_triage_ci: Rc<dyn Fn(u64)>,
    pub on_cancel_ci: Rc<dyn Fn(u64)>,
    pub on_fix_ci: Rc<dyn Fn(u64)>,
    pub on_work_on_issue: Rc<dyn Fn(u64)>,
    pub on_handoff_issue_to_bot: Rc<dyn Fn(u64)>,
    pub on_branch_card_action: Rc<dyn Fn(&str)>,
    pub on_bind_steward: Rc<dyn Fn(String)>,
    pub on_create_and_bind_steward: Rc<dyn Fn()>,
    pub on_unbind_steward: Rc<dyn Fn()>,
    pub on_toggle_steward_enabled: Rc<dyn Fn(bool)>,
    pub on_apply_steward_preset: Rc<dyn Fn(u8)>,
    pub on_cycle_steward_rule: Rc<dyn Fn(u8)>,
    pub on_accept_steward_offer: Rc<dyn Fn(String, String)>,
}

impl ForgeHost {
    pub fn empty() -> Self {
        Self {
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
            create_pr_base: signal(String::new()),
            create_pr_head: signal(String::new()),
            create_pr_draft: signal(false),
            create_issue_title: signal(String::new()),
            create_issue_body: signal(String::new()),
            on_open: Rc::new(|| {}),
            on_close: Rc::new(|| {}),
            on_refresh: Rc::new(|| {}),
            on_load_more: Rc::new(|| {}),
            on_select_workspace: Rc::new(|_| {}),
            on_select_tab: Rc::new(|_| {}),
            on_select_filter: Rc::new(|_| {}),
            on_submit_search: Rc::new(|| {}),
            on_toggle_review_requested: Rc::new(|| {}),
            on_open_pr: Rc::new(|_| {}),
            on_open_issue: Rc::new(|_| {}),
            on_open_session: Rc::new(|_| {}),
            on_back_detail: Rc::new(|| {}),
            on_open_create_pr: Rc::new(|| {}),
            on_submit_create_pr: Rc::new(|| {}),
            on_open_create_issue: Rc::new(|| {}),
            on_submit_create_issue: Rc::new(|| {}),
            on_post_comment: Rc::new(|_, _| {}),
            on_open_submit_review: Rc::new(|_, _, _| {}),
            on_submit_review: Rc::new(|_, _, _| {}),
            on_open_confirm_merge: Rc::new(|_, _, _| {}),
            on_merge_pr: Rc::new(|_, _, _, _| {}),
            on_quote_comment: Rc::new(|_, _| {}),
            on_toggle_file_viewed: Rc::new(|_, _, _| {}),
            on_load_failed_log: Rc::new(|_| {}),
            on_rerun_ci: Rc::new(|_| {}),
            on_triage_ci: Rc::new(|_| {}),
            on_cancel_ci: Rc::new(|_| {}),
            on_fix_ci: Rc::new(|_| {}),
            on_work_on_issue: Rc::new(|_| {}),
            on_handoff_issue_to_bot: Rc::new(|_| {}),
            on_branch_card_action: Rc::new(|_| {}),
            on_bind_steward: Rc::new(|_| {}),
            on_create_and_bind_steward: Rc::new(|| {}),
            on_unbind_steward: Rc::new(|| {}),
            on_toggle_steward_enabled: Rc::new(|_| {}),
            on_apply_steward_preset: Rc::new(|_| {}),
            on_cycle_steward_rule: Rc::new(|_| {}),
            on_accept_steward_offer: Rc::new(|_, _| {}),
        }
    }
}

/// Compact 5-state PR/CI summary card embedded inside `WorkbenchTab::Changes`.
pub fn branch_forge_card(
    card: Signal<Option<ForgeBranchCardView>>,
    on_action: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    when(
        move || card.with(Option::is_some),
        move || {
            let on_action = on_action.clone();
            let snapshot = card.get().unwrap_or(ForgeBranchCardView {
                title: String::new(),
                subtitle: String::new(),
                tone: ForgeTone::Neutral,
                primary_action_id: String::new(),
                primary_label: String::new(),
                secondary_action_id: None,
                secondary_label: None,
            });
            let primary_id = snapshot.primary_action_id.clone();
            let primary_cb = on_action.clone();
            let secondary = snapshot
                .secondary_action_id
                .clone()
                .zip(snapshot.secondary_label.clone());
            let has_secondary = secondary.is_some();
            let tone = snapshot.tone;

            view()
                .flex_shrink_0()
                .mx(px(theme::SPACING_MD))
                .mb(px(theme::SPACING_SM))
                .p(px(theme::SPACING_MD))
                .rounded(px(theme::RADIUS_CARD))
                .bg(theme::block_surface)
                .border_1()
                .border_color(theme::hairline)
                .flex_col()
                .gap(px(theme::SPACING_SM))
                .test_id("mobile-branch-forge-card")
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            view()
                                .size(px(8.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(move || tone.color()),
                        )
                        .child(
                            text(snapshot.title)
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_detail()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        ),
                )
                .child(
                    text(snapshot.subtitle)
                        .text_size(px(theme::font_caption()))
                        .text_color(theme::text_secondary),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            action::tonal(snapshot.primary_label, move || {
                                primary_cb(&primary_id);
                            })
                            .h(px(theme::SEGMENT_HEIGHT))
                            .flex_1(),
                        )
                        .child(when(move || has_secondary, {
                            let on_action = on_action.clone();
                            move || {
                                let (sec_id, sec_label) = secondary.clone().unwrap_or_default();
                                let on_action = on_action.clone();
                                action::link(sec_label, move || on_action(&sec_id))
                            }
                        })),
                )
        },
    )
}

/// Full-height native mobile Repo Hub page mounted in `ShellPage::Home`.
pub fn repo_hub_page(host: ForgeHost) -> impl IntoElement {
    let detail = host.detail;
    let busy = host.busy;
    let repo_label = host.repo_label;
    let workspaces = host.workspaces;
    let active_workspace_id = host.active_workspace_id;
    let stale = host.stale;
    let error = host.error;
    let notice = host.notice;
    let readiness_notice = host.readiness_notice;
    let available_tabs = host.available_tabs;
    let active_tab = host.active_tab;

    let on_close = host.on_close.clone();
    let on_back_detail = host.on_back_detail.clone();
    let on_refresh = host.on_refresh.clone();
    let on_select_workspace = host.on_select_workspace.clone();
    let on_open_create_pr = host.on_open_create_pr.clone();
    let on_open_create_issue = host.on_open_create_issue.clone();
    let on_select_tab = host.on_select_tab.clone();

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .bg(theme::background)
        .pt_safe_area()
        .pb_keyboard_plus(px(theme::SPACING_SM))
        .test_id("repo-hub-page")
        // Top navigation bar
        .child(
            view()
                .flex_shrink_0()
                .min_h(px(theme::TOUCH_TARGET))
                .px(px(theme::SPACING_MD))
                .py(px(theme::SPACING_SM))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(surface::round_button(
                    icon!("chevron-left"),
                    copy::text("Back", "返回", "返回"),
                    move || {
                        dismiss_keyboard();
                        if detail.with(|d| !matches!(d, ForgeDetailKind::None)) {
                            on_back_detail();
                        } else {
                            on_close();
                        }
                    },
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .child(
                            text(move || match detail.get() {
                                ForgeDetailKind::None => {
                                    copy::text("Repo Hub", "仓库中心", "倉庫中心").to_string()
                                }
                                ForgeDetailKind::Pr(pr) => format!("PR #{}", pr.number),
                                ForgeDetailKind::Issue(issue) => copy::fill(
                                    "Issue #{number}",
                                    "议题 #{number}",
                                    "議題 #{number}",
                                    &[("number", issue.number.to_string())],
                                ),
                                ForgeDetailKind::CreatePr => copy::text(
                                    "Create Pull Request",
                                    "创建合并请求",
                                    "建立合併請求",
                                )
                                .to_string(),
                                ForgeDetailKind::CreateIssue => {
                                    copy::text("Create Issue", "创建议题", "建立議題").to_string()
                                }
                                ForgeDetailKind::ConfirmMerge { pr_number, .. } => {
                                    format!(
                                        "{} #{pr_number}",
                                        copy::text("Confirm Merge", "确认合并", "確認合併")
                                    )
                                }
                                ForgeDetailKind::SubmitReview { pr_number, .. } => {
                                    format!(
                                        "{} #{pr_number}",
                                        copy::text("Submit Review", "提交评审", "提交評審")
                                    )
                                }
                            })
                            .truncate()
                            .text_size(px(theme::font_heading()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::foreground),
                        )
                        .child(when(
                            move || {
                                repo_label.with(Option::is_some)
                                    || stale.get()
                                    || workspaces.with(|w| w.len() > 1)
                            },
                            {
                                let on_select_workspace = on_select_workspace.clone();
                                move || {
                                    let on_select_workspace = on_select_workspace.clone();
                                    button()
                                        .on_press(move || {
                                            if !matches!(
                                                detail.get_untracked(),
                                                ForgeDetailKind::None
                                            ) {
                                                return;
                                            }
                                            let options = workspaces.get_untracked();
                                            if options.len() <= 1 {
                                                return;
                                            }
                                            let current_id = active_workspace_id.get_untracked();
                                            let on_select_workspace = on_select_workspace.clone();
                                            spawn(async move {
                                                let mut dlg = nsh_base::alert_dialog()
                                                    .title(copy::text(
                                                        "Select Workspace",
                                                        "选择工作区",
                                                        "選擇工作區",
                                                    ))
                                                    .cancel(
                                                        "cancel",
                                                        copy::text("Cancel", "取消", "取消"),
                                                    );
                                                for ws in &options {
                                                    let marker = if current_id.as_deref()
                                                        == Some(ws.id.as_str())
                                                    {
                                                        "✓ "
                                                    } else {
                                                        ""
                                                    };
                                                    let label = if ws.detail.is_empty() {
                                                        format!("{marker}{}", ws.label)
                                                    } else {
                                                        format!(
                                                            "{marker}{} · {}",
                                                            ws.label, ws.detail
                                                        )
                                                    };
                                                    dlg = dlg.action(ws.id.clone(), label);
                                                }
                                                if let Ok(ans) = dlg.show().await
                                                    && let Some(selected) = ans.action
                                                    && selected != "cancel"
                                                {
                                                    on_select_workspace(selected.to_string());
                                                }
                                            });
                                        })
                                        .child(
                                            text(move || {
                                                let base = repo_label.get().unwrap_or_else(|| {
                                                    copy::text(
                                                        "Switch workspace",
                                                        "切换工作区",
                                                        "切換工作區",
                                                    )
                                                    .into()
                                                });
                                                let suffix = if workspaces.with(|w| w.len() > 1)
                                                    && detail
                                                        .with(|d| matches!(d, ForgeDetailKind::None))
                                                {
                                                    " ▾"
                                                } else {
                                                    ""
                                                };
                                                if stale.get() {
                                                    format!(
                                                        "{base}{suffix} · {}",
                                                        copy::text("Cached", "缓存", "快取")
                                                    )
                                                } else {
                                                    format!("{base}{suffix}")
                                                }
                                            })
                                            .truncate()
                                            .text_size(px(theme::font_hint()))
                                            .text_color(theme::text_muted),
                                        )
                                }
                            },
                        )),
                )
                .child(when(
                    move || detail.with(|d| matches!(d, ForgeDetailKind::None)),
                    {
                        let on_open_create_pr = on_open_create_pr.clone();
                        let on_open_create_issue = on_open_create_issue.clone();
                        move || {
                            let on_open_create_pr = on_open_create_pr.clone();
                            let on_open_create_issue = on_open_create_issue.clone();
                            surface::ghost_button(
                                icon!("plus"),
                                copy::text("Create", "新建", "新增"),
                                move || {
                                    if active_tab.get_untracked() == ForgeTabView::Issues {
                                        on_open_create_issue();
                                    } else {
                                        on_open_create_pr();
                                    }
                                },
                            )
                            .disabled(move || stale.get())
                        }
                    },
                ))
                .child(when(
                    move || detail.with(|d| matches!(d, ForgeDetailKind::None)),
                    {
                        let on_select_tab = on_select_tab.clone();
                        let on_open_create_pr = on_open_create_pr.clone();
                        let on_open_create_issue = on_open_create_issue.clone();
                        move || {
                            let on_select_tab = on_select_tab.clone();
                            let on_open_create_pr = on_open_create_pr.clone();
                            let on_open_create_issue = on_open_create_issue.clone();
                            surface::ghost_button(
                                icon!("ellipsis"),
                                copy::text("More", "更多", "更多"),
                                move || {
                                    let on_select_tab = on_select_tab.clone();
                                    let on_open_create_pr = on_open_create_pr.clone();
                                    let on_open_create_issue = on_open_create_issue.clone();
                                    let current_tab = active_tab.get_untracked();
                                    let viewing_releases = current_tab == ForgeTabView::Releases;
                                    let viewing_steward = current_tab == ForgeTabView::Automation;
                                    let has_releases = available_tabs
                                        .with_untracked(|tabs| tabs.contains(&ForgeTabView::Releases));
                                    let has_steward = available_tabs.with_untracked(|tabs| {
                                        tabs.contains(&ForgeTabView::Automation)
                                    });
                                    let has_issues = available_tabs
                                        .with_untracked(|tabs| tabs.contains(&ForgeTabView::Issues));
                                    let is_stale = stale.get_untracked();
                                    spawn(async move {
                                        let mut dlg = nsh_base::alert_dialog()
                                            .title(copy::text(
                                                "Repo Hub",
                                                "仓库中心",
                                                "倉庫中心",
                                            ))
                                            .cancel("cancel", copy::text("Cancel", "取消", "取消"));
                                        if has_steward {
                                            if viewing_steward {
                                                dlg = dlg.action(
                                                    "prs",
                                                    copy::text(
                                                        "Pull Requests",
                                                        "合并请求",
                                                        "合併請求",
                                                    ),
                                                );
                                            } else {
                                                dlg = dlg.action(
                                                    "steward",
                                                    copy::text(
                                                        "Repo Steward",
                                                        "仓库管家",
                                                        "倉庫管家",
                                                    ),
                                                );
                                            }
                                        }
                                        if has_releases {
                                            if viewing_releases {
                                                dlg = dlg.action(
                                                    "prs",
                                                    copy::text(
                                                        "Pull Requests",
                                                        "合并请求",
                                                        "合併請求",
                                                    ),
                                                );
                                            } else {
                                                dlg = dlg.action(
                                                    "releases",
                                                    copy::text("Releases", "发布", "發布"),
                                                );
                                            }
                                        }
                                        if !is_stale {
                                            dlg = dlg.action(
                                                "create_pr",
                                                copy::text(
                                                    "New Pull Request",
                                                    "新建合并请求",
                                                    "新增合併請求",
                                                ),
                                            );
                                            if has_issues {
                                                dlg = dlg.action(
                                                    "create_issue",
                                                    copy::text("New Issue", "新建议题", "新增議題"),
                                                );
                                            }
                                        }
                                        if let Ok(ans) = dlg.show().await {
                                            match ans.action.as_deref() {
                                                Some("steward") => {
                                                    on_select_tab(ForgeTabView::Automation);
                                                }
                                                Some("releases") => {
                                                    on_select_tab(ForgeTabView::Releases);
                                                }
                                                Some("prs") => {
                                                    on_select_tab(ForgeTabView::PullRequests);
                                                }
                                                Some("create_pr") => on_open_create_pr(),
                                                Some("create_issue") => on_open_create_issue(),
                                                _ => {}
                                            }
                                        }
                                    });
                                },
                            )
                        }
                    },
                ))
                .child(
                    surface::ghost_button(
                        icon!("refresh"),
                        copy::text("Refresh", "刷新", "重新整理"),
                        move || on_refresh(),
                    )
                    .disabled(move || busy.get()),
                ),
        )
        // Offline / rate-limit cached read-only banner
        .child(when(
            move || stale.get(),
            move || {
                view()
                    .flex_shrink_0()
                    .mx(px(theme::SPACING_MD))
                    .mb(px(theme::SPACING_SM))
                    .p(px(theme::SPACING_SM))
                    .rounded(px(theme::RADIUS_CHIP))
                    .bg(move || theme::tint(theme::accent_yellow()))
                    .child(
                        text(copy::text(
                            "Showing cached data (offline or rate-limited). Write actions are disabled until refreshed.",
                            "当前展示缓存数据（离线或触发限流），刷新恢复前写操作已禁用。",
                            "目前顯示快取資料（離線或觸發限流），重新整理恢復前寫入操作已停用。",
                        ))
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::accent_yellow),
                    )
            },
        ))
        // Readiness / error / status banners
        .child(when(
            move || readiness_notice.with(Option::is_some),
            move || {
                view()
                    .flex_shrink_0()
                    .mx(px(theme::SPACING_MD))
                    .mb(px(theme::SPACING_SM))
                    .p(px(theme::SPACING_MD))
                    .rounded(px(theme::RADIUS_CHIP))
                    .bg(move || theme::tint(theme::accent_yellow()))
                    .child(
                        text(move || readiness_notice.get().unwrap_or_default())
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::accent_yellow),
                    )
            },
        ))
        .child(when(
            move || error.with(Option::is_some),
            move || {
                view()
                    .flex_shrink_0()
                    .mx(px(theme::SPACING_MD))
                    .mb(px(theme::SPACING_SM))
                    .p(px(theme::SPACING_MD))
                    .rounded(px(theme::RADIUS_CHIP))
                    .bg(move || theme::tint(theme::accent_red()))
                    .child(
                        text(move || error.get().unwrap_or_default())
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::accent_red),
                    )
            },
        ))
        .child(when(
            move || notice.with(Option::is_some),
            move || {
                view()
                    .flex_shrink_0()
                    .mx(px(theme::SPACING_MD))
                    .mb(px(theme::SPACING_SM))
                    .p(px(theme::SPACING_SM))
                    .rounded(px(theme::RADIUS_CHIP))
                    .bg(move || theme::tint(theme::accent_success()))
                    .child(
                        text(move || notice.get().unwrap_or_default())
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::accent_success),
                    )
            },
        ))
        // Body: L1 list vs L2 PR/Issue detail vs L3 Create PR / Issue / Merge / Review sheets
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .flex_col()
                .child(when(
                    move || detail.with(|d| matches!(d, ForgeDetailKind::None)),
                    {
                        let host = host.clone();
                        move || l1_list_view(host.clone())
                    },
                ))
                .child(when(
                    move || detail.with(|d| matches!(d, ForgeDetailKind::Pr(_))),
                    {
                        let host = host.clone();
                        move || l2_pr_detail_view(host.clone())
                    },
                ))
                .child(when(
                    move || detail.with(|d| matches!(d, ForgeDetailKind::Issue(_))),
                    {
                        let host = host.clone();
                        move || l2_issue_detail_view(host.clone())
                    },
                ))
                .child(when(
                    move || detail.with(|d| matches!(d, ForgeDetailKind::CreatePr)),
                    {
                        let host = host.clone();
                        move || l3_create_pr_view(host.clone())
                    },
                ))
                .child(when(
                    move || detail.with(|d| matches!(d, ForgeDetailKind::CreateIssue)),
                    {
                        let host = host.clone();
                        move || l3_create_issue_view(host.clone())
                    },
                ))
                .child(when(
                    move || detail.with(|d| matches!(d, ForgeDetailKind::ConfirmMerge { .. })),
                    {
                        let host = host.clone();
                        move || l3_confirm_merge_sheet(host.clone())
                    },
                ))
                .child(when(
                    move || detail.with(|d| matches!(d, ForgeDetailKind::SubmitReview { .. })),
                    {
                        let host = host.clone();
                        move || l3_submit_review_sheet(host.clone())
                    },
                )),
        )
        .child(when(
            move || keyboard_height().0 == 0.0,
            || view().pb_safe_area().flex_shrink_0(),
        ))
}

fn l1_list_view(host: ForgeHost) -> impl IntoElement {
    let available_tabs = host.available_tabs;
    let active_tab = host.active_tab;
    let state_filter = host.state_filter;
    let search_query = host.search_query;
    let review_requested_only = host.review_requested_only;
    let repo_label = host.repo_label;
    let prs = host.prs;
    let issues = host.issues;
    let ci_runs = host.ci_runs;
    let releases = host.releases;
    let steward = host.steward;
    let stale = host.stale;
    let busy = host.busy;
    let has_more = host.has_more;
    let failed_log_tail = host.failed_log_tail;

    let on_select_tab = host.on_select_tab.clone();
    let on_select_filter = host.on_select_filter.clone();
    let on_submit_search = host.on_submit_search.clone();
    let on_toggle_review_requested = host.on_toggle_review_requested.clone();
    let on_open_pr = host.on_open_pr.clone();
    let on_open_issue = host.on_open_issue.clone();
    let on_load_failed_log = host.on_load_failed_log.clone();
    let on_rerun_ci = host.on_rerun_ci.clone();
    let on_triage_ci = host.on_triage_ci.clone();
    let on_cancel_ci = host.on_cancel_ci.clone();
    let on_load_more = host.on_load_more.clone();
    let on_bind_steward = host.on_bind_steward.clone();
    let on_create_and_bind_steward = host.on_create_and_bind_steward.clone();
    let on_unbind_steward = host.on_unbind_steward.clone();
    let on_toggle_steward_enabled = host.on_toggle_steward_enabled.clone();
    let on_apply_steward_preset = host.on_apply_steward_preset.clone();
    let on_cycle_steward_rule = host.on_cycle_steward_rule.clone();
    let on_accept_steward_offer = host.on_accept_steward_offer.clone();

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        // Compact persistent Repo Steward status strip (tap to configure; inline Pause/Resume)
        .child(when(
            move || {
                repo_label.with(Option::is_some)
                    && active_tab.get() != ForgeTabView::Automation
                    && available_tabs.with(|tabs| tabs.contains(&ForgeTabView::Automation))
            },
            {
                let on_select_tab = on_select_tab.clone();
                let on_toggle_steward_enabled = on_toggle_steward_enabled.clone();
                move || {
                    steward_status_strip(
                        steward,
                        stale,
                        on_select_tab.clone(),
                        on_toggle_steward_enabled.clone(),
                    )
                }
            },
        ))
        // 3-segment top track (PR / Issues / Actions); Releases & Steward accessed via strip / overflow
        .child(
            view()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pb(px(theme::SPACING_SM))
                .child(surface::segment_track().w_full().child(each(
                    move || {
                        available_tabs
                            .get()
                            .into_iter()
                            .filter(|t| t.is_primary_segment())
                            .collect::<Vec<ForgeTabView>>()
                    },
                    |tab: &ForgeTabView| *tab as u8,
                    {
                        let on_select_tab = on_select_tab.clone();
                        move |tab, _| {
                            let on_select_tab = on_select_tab.clone();
                            let tab_val: ForgeTabView = tab.get();
                            surface::segment(
                                tab_val.label(),
                                move || active_tab.get() == tab_val,
                                move || on_select_tab(tab_val),
                            )
                            .flex_1()
                        }
                    },
                ))),
        )
        // Active Releases overflow banner
        .child(when(move || active_tab.get() == ForgeTabView::Releases, {
            let on_select_tab = on_select_tab.clone();
            move || {
                let on_select_tab = on_select_tab.clone();
                view()
                    .flex_shrink_0()
                    .px(px(theme::SPACING_MD))
                    .pb(px(theme::SPACING_SM))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(copy::text("Releases", "发布版本", "發布版本"))
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::foreground),
                    )
                    .child(action::link(
                        copy::text("Back to PR", "返回 PR", "返回 PR"),
                        move || on_select_tab(ForgeTabView::PullRequests),
                    ))
            }
        }))
        // Active Repo Steward banner
        .child(when(
            move || active_tab.get() == ForgeTabView::Automation,
            {
                let on_select_tab = on_select_tab.clone();
                move || {
                    let on_select_tab = on_select_tab.clone();
                    view()
                        .flex_shrink_0()
                        .px(px(theme::SPACING_MD))
                        .pb(px(theme::SPACING_SM))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(copy::text("Repo Steward", "仓库管家", "倉庫管家"))
                                .text_size(px(theme::font_caption()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        )
                        .child(action::link(
                            copy::text("Back to PR", "返回 PR", "返回 PR"),
                            move || on_select_tab(ForgeTabView::PullRequests),
                        ))
                }
            },
        ))
        // Search bar (PRs & Issues only)
        .child(when(
            move || {
                matches!(
                    active_tab.get(),
                    ForgeTabView::PullRequests | ForgeTabView::Issues
                )
            },
            {
                let on_submit_search = on_submit_search.clone();
                move || {
                    let on_submit_search = on_submit_search.clone();
                    view()
                        .flex_shrink_0()
                        .px(px(theme::SPACING_MD))
                        .pb(px(theme::SPACING_SM))
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            field::text_field_well(
                                search_query,
                                copy::text("Search…", "搜索…", "搜尋…"),
                            )
                            .flex_1(),
                        )
                        .child(
                            action::tonal(copy::text("Search", "搜索", "搜尋"), move || {
                                dismiss_keyboard();
                                on_submit_search();
                            })
                            .h(px(theme::SEGMENT_HEIGHT))
                            .disabled(move || busy.get()),
                        )
                }
            },
        ))
        // Filter chips (PRs & Issues only)
        .child(when(
            move || {
                matches!(
                    active_tab.get(),
                    ForgeTabView::PullRequests | ForgeTabView::Issues
                )
            },
            {
                let on_select_filter = on_select_filter.clone();
                let on_toggle_review_requested = on_toggle_review_requested.clone();
                move || {
                    let on_select_filter = on_select_filter.clone();
                    let on_toggle_review_requested = on_toggle_review_requested.clone();
                    let is_prs = active_tab.get() == ForgeTabView::PullRequests;
                    let filters = if is_prs {
                        vec![
                            ForgeStateFilter::Open,
                            ForgeStateFilter::Merged,
                            ForgeStateFilter::Closed,
                            ForgeStateFilter::All,
                        ]
                    } else {
                        vec![
                            ForgeStateFilter::Open,
                            ForgeStateFilter::Closed,
                            ForgeStateFilter::All,
                        ]
                    };
                    view()
                        .flex_shrink_0()
                        .px(px(theme::SPACING_MD))
                        .pb(px(theme::SPACING_SM))
                        .flex_row()
                        .flex_wrap()
                        .gap(px(theme::SPACING_XS))
                        .children(filters.into_iter().map(move |filter| {
                            let on_select_filter = on_select_filter.clone();
                            button()
                                .on_press(move || on_select_filter(filter))
                                .h(px(30.0))
                                .px(px(theme::SPACING_MD))
                                .rounded_full()
                                .items_center()
                                .justify_center()
                                .bg(move || {
                                    if state_filter.get() == filter {
                                        theme::action_primary()
                                    } else {
                                        theme::fill()
                                    }
                                })
                                .child(
                                    text(filter.label())
                                        .text_size(px(theme::font_caption()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || {
                                            if state_filter.get() == filter {
                                                theme::action_primary_label()
                                            } else {
                                                theme::foreground()
                                            }
                                        }),
                                )
                        }))
                        .child(when(move || is_prs, {
                            let on_toggle_review_requested = on_toggle_review_requested.clone();
                            move || {
                                let on_toggle_review_requested = on_toggle_review_requested.clone();
                                button()
                                    .on_press(move || on_toggle_review_requested())
                                    .h(px(30.0))
                                    .px(px(theme::SPACING_MD))
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .bg(move || {
                                        if review_requested_only.get() {
                                            theme::action_primary()
                                        } else {
                                            theme::fill()
                                        }
                                    })
                                    .child(
                                        text(copy::text("Review Req", "待审阅", "待審閱"))
                                            .text_size(px(theme::font_caption()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                if review_requested_only.get() {
                                                    theme::action_primary_label()
                                                } else {
                                                    theme::foreground()
                                                }
                                            }),
                                    )
                            }
                        }))
                }
            },
        ))
        // Scrollable list body
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .w_full()
                    .px(px(theme::SPACING_MD))
                    .pb(px(theme::SPACING_XL))
                    .flex_col()
                    .gap(px(theme::SPACING_SM))
                    // Pull Requests list
                    .child(when(
                        move || active_tab.get() == ForgeTabView::PullRequests,
                        {
                            let on_open_pr = on_open_pr.clone();
                            move || {
                                let on_open_pr = on_open_pr.clone();
                                view()
                                    .flex_col()
                                    .gap(px(theme::SPACING_SM))
                                    .child(when(
                                        move || prs.with(Vec::is_empty),
                                        move || {
                                            empty_list_state(
                                                busy,
                                                copy::text(
                                                    "No pull requests match this filter.",
                                                    "当前筛选下没有合并请求。",
                                                    "目前篩選下沒有合併請求。",
                                                ),
                                            )
                                        },
                                    ))
                                    .child(each(
                                        move || prs.get(),
                                        |pr| pr.number,
                                        move |pr, _| {
                                            let on_open_pr = on_open_pr.clone();
                                            pr_row_card(pr.get(), on_open_pr)
                                        },
                                    ))
                            }
                        },
                    ))
                    // Issues list
                    .child(when(move || active_tab.get() == ForgeTabView::Issues, {
                        let on_open_issue = on_open_issue.clone();
                        move || {
                            let on_open_issue = on_open_issue.clone();
                            view()
                                .flex_col()
                                .gap(px(theme::SPACING_SM))
                                .child(when(
                                    move || issues.with(Vec::is_empty),
                                    move || {
                                        empty_list_state(
                                            busy,
                                            copy::text(
                                                "No issues match this filter.",
                                                "当前筛选下没有议题。",
                                                "目前篩選下沒有議題。",
                                            ),
                                        )
                                    },
                                ))
                                .child(each(
                                    move || issues.get(),
                                    |issue| issue.number,
                                    move |issue, _| {
                                        let on_open_issue = on_open_issue.clone();
                                        issue_row_card(issue.get(), on_open_issue)
                                    },
                                ))
                        }
                    }))
                    // CI Runs list
                    .child(when(move || active_tab.get() == ForgeTabView::CiRuns, {
                        let on_load_failed_log = on_load_failed_log.clone();
                        let on_rerun_ci = on_rerun_ci.clone();
                        let on_triage_ci = on_triage_ci.clone();
                        let on_cancel_ci = on_cancel_ci.clone();
                        move || {
                            let on_load_failed_log = on_load_failed_log.clone();
                            let on_rerun_ci = on_rerun_ci.clone();
                            let on_triage_ci = on_triage_ci.clone();
                            let on_cancel_ci = on_cancel_ci.clone();
                            view()
                                .flex_col()
                                .gap(px(theme::SPACING_SM))
                                .child(when(
                                    move || ci_runs.with(Vec::is_empty),
                                    move || {
                                        empty_list_state(
                                            busy,
                                            copy::text(
                                                "No recent CI runs found.",
                                                "暂无近期 CI 运行记录。",
                                                "尚無近期 CI 執行紀錄。",
                                            ),
                                        )
                                    },
                                ))
                                .child(each(
                                    move || ci_runs.get(),
                                    |run| run.run_id,
                                    move |run, _| {
                                        let on_load_failed_log = on_load_failed_log.clone();
                                        let on_rerun_ci = on_rerun_ci.clone();
                                        let on_triage_ci = on_triage_ci.clone();
                                        let on_cancel_ci = on_cancel_ci.clone();
                                        ci_row_card(
                                            run.get(),
                                            stale,
                                            busy,
                                            on_load_failed_log,
                                            on_rerun_ci,
                                            on_triage_ci,
                                            on_cancel_ci,
                                        )
                                    },
                                ))
                                .child(when(
                                    move || failed_log_tail.with(Option::is_some),
                                    move || {
                                        surface::card()
                                            .p(px(theme::SPACING_MD))
                                            .gap(px(theme::SPACING_XS))
                                            .child(
                                                text(copy::text(
                                                    "Failed CI Log Tail",
                                                    "失败 CI 日志尾部",
                                                    "失敗 CI 日誌尾部",
                                                ))
                                                .text_size(px(theme::font_caption()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::accent_red),
                                            )
                                            .child(
                                                text(move || {
                                                    failed_log_tail.get().unwrap_or_default()
                                                })
                                                .text_size(px(theme::font_hint()))
                                                .text_color(theme::foreground),
                                            )
                                    },
                                ))
                        }
                    }))
                    // Releases list
                    .child(when(
                        move || active_tab.get() == ForgeTabView::Releases,
                        move || {
                            view()
                                .flex_col()
                                .gap(px(theme::SPACING_SM))
                                .child(when(
                                    move || releases.with(Vec::is_empty),
                                    move || {
                                        empty_list_state(
                                            busy,
                                            copy::text(
                                                "No releases published yet.",
                                                "暂无已发布版本。",
                                                "尚無已發布版本。",
                                            ),
                                        )
                                    },
                                ))
                                .child(each(
                                    move || releases.get(),
                                    |rel| rel.tag_name.clone(),
                                    move |rel, _| release_row_card(rel.get()),
                                ))
                        },
                    ))
                    // Repo Steward Automation Console
                    .child(when(
                        move || active_tab.get() == ForgeTabView::Automation,
                        {
                            let on_bind_steward = on_bind_steward.clone();
                            let on_create_and_bind_steward = on_create_and_bind_steward.clone();
                            let on_unbind_steward = on_unbind_steward.clone();
                            let on_toggle_steward_enabled = on_toggle_steward_enabled.clone();
                            let on_apply_steward_preset = on_apply_steward_preset.clone();
                            let on_cycle_steward_rule = on_cycle_steward_rule.clone();
                            let on_accept_steward_offer = on_accept_steward_offer.clone();
                            let on_open_pr = on_open_pr.clone();
                            let on_open_issue = on_open_issue.clone();
                            move || {
                                steward_console_mobile(
                                    steward,
                                    stale,
                                    busy,
                                    on_bind_steward.clone(),
                                    on_create_and_bind_steward.clone(),
                                    on_unbind_steward.clone(),
                                    on_toggle_steward_enabled.clone(),
                                    on_apply_steward_preset.clone(),
                                    on_cycle_steward_rule.clone(),
                                    on_accept_steward_offer.clone(),
                                    on_open_pr.clone(),
                                    on_open_issue.clone(),
                                )
                            }
                        },
                    ))
                    // Cursor pagination Load more control
                    .child(when(
                        move || {
                            has_more.get()
                                && !matches!(
                                    active_tab.get(),
                                    ForgeTabView::Releases | ForgeTabView::Automation
                                )
                        },
                        {
                            let on_load_more = on_load_more.clone();
                            move || {
                                let on_load_more = on_load_more.clone();
                                action::tonal(
                                    copy::text("Load more", "加载更多", "載入更多"),
                                    move || on_load_more(),
                                )
                                .w_full()
                                .h(px(theme::TOUCH_TARGET))
                                .disabled(move || busy.get())
                            }
                        },
                    )),
            ),
        )
}

fn steward_status_strip(
    steward: Signal<ForgeStewardStateView>,
    stale: Signal<bool>,
    on_select_tab: Rc<dyn Fn(ForgeTabView)>,
    on_toggle_enabled: Rc<dyn Fn(bool)>,
) -> impl IntoElement {
    view().flex_shrink_0().child(each(
        move || vec![steward.get()],
        |s| s.revision,
        move |item, _| {
            let snapshot = item.get();
            let tone = snapshot.status_tone;
            let bound = snapshot.bound;
            let enabled = snapshot.enabled;
            let saving = snapshot.saving;
            let title = if bound {
                snapshot.bot_name.clone().unwrap_or_else(|| {
                    copy::text("Repo Steward", "仓库管家", "倉庫管家").to_string()
                })
            } else {
                copy::text("Repo Steward", "仓库管家", "倉庫管家").to_string()
            };
            let subtitle = if bound {
                if snapshot.capsule_metric.is_empty() {
                    snapshot.status_label.clone()
                } else {
                    format!("{} · {}", snapshot.status_label, snapshot.capsule_metric)
                }
            } else {
                copy::text("Unassigned", "未指派", "未指派").to_string()
            };

            let on_open_steward = on_select_tab.clone();
            let on_open_assign = on_select_tab.clone();
            let on_toggle_enabled = on_toggle_enabled.clone();
            view()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pb(px(theme::SPACING_SM))
                .child(
                    view()
                        .w_full()
                        .px(px(theme::SPACING_MD))
                        .py(px(theme::SPACING_SM))
                        .rounded(px(theme::RADIUS_CARD))
                        .bg(theme::block_surface)
                        .border_1()
                        .border_color(theme::hairline)
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .test_id("mobile-steward-status-strip")
                        .child(
                            button()
                                .on_press(move || on_open_steward(ForgeTabView::Automation))
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    view()
                                        .size(px(8.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(move || tone.color()),
                                )
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex_col()
                                        .child(
                                            text(title)
                                                .truncate()
                                                .text_size(px(theme::font_caption()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::foreground),
                                        )
                                        .child(
                                            text(subtitle)
                                                .truncate()
                                                .text_size(px(theme::font_hint()))
                                                .text_color(theme::text_muted),
                                        ),
                                ),
                        )
                        .child(when(move || bound, {
                            let on_toggle_enabled = on_toggle_enabled.clone();
                            move || {
                                let on_toggle_enabled = on_toggle_enabled.clone();
                                let label = if enabled {
                                    copy::text("Pause", "暂停", "暫停")
                                } else {
                                    copy::text("Resume", "恢复", "恢復")
                                };
                                action::tonal(label, move || on_toggle_enabled(!enabled))
                                    .h(px(30.0))
                                    .px(px(theme::SPACING_MD))
                                    .disabled(move || saving || stale.get())
                            }
                        }))
                        .child(when(move || !bound, {
                            let on_open_assign = on_open_assign.clone();
                            move || {
                                let on_open_assign = on_open_assign.clone();
                                action::link(copy::text("Assign", "指派", "指派"), move || {
                                    on_open_assign(ForgeTabView::Automation)
                                })
                            }
                        })),
                )
        },
    ))
}

#[allow(clippy::too_many_arguments)]
fn steward_console_mobile(
    steward: Signal<ForgeStewardStateView>,
    stale: Signal<bool>,
    busy: Signal<bool>,
    on_bind_steward: Rc<dyn Fn(String)>,
    on_create_and_bind_steward: Rc<dyn Fn()>,
    on_unbind_steward: Rc<dyn Fn()>,
    on_toggle_steward_enabled: Rc<dyn Fn(bool)>,
    on_apply_steward_preset: Rc<dyn Fn(u8)>,
    on_cycle_steward_rule: Rc<dyn Fn(u8)>,
    on_accept_steward_offer: Rc<dyn Fn(String, String)>,
    on_open_pr: Rc<dyn Fn(u64)>,
    on_open_issue: Rc<dyn Fn(u64)>,
) -> impl IntoElement {
    view().flex_col().child(each(
        move || vec![steward.get()],
        |s| s.revision,
        move |item, _| {
            render_steward_console_snapshot(
                item.get(),
                stale,
                busy,
                on_bind_steward.clone(),
                on_create_and_bind_steward.clone(),
                on_unbind_steward.clone(),
                on_toggle_steward_enabled.clone(),
                on_apply_steward_preset.clone(),
                on_cycle_steward_rule.clone(),
                on_accept_steward_offer.clone(),
                on_open_pr.clone(),
                on_open_issue.clone(),
            )
        },
    ))
}

#[allow(clippy::too_many_arguments)]
fn render_steward_console_snapshot(
    state: ForgeStewardStateView,
    stale: Signal<bool>,
    busy: Signal<bool>,
    on_bind_steward: Rc<dyn Fn(String)>,
    on_create_and_bind_steward: Rc<dyn Fn()>,
    on_unbind_steward: Rc<dyn Fn()>,
    on_toggle_steward_enabled: Rc<dyn Fn(bool)>,
    on_apply_steward_preset: Rc<dyn Fn(u8)>,
    on_cycle_steward_rule: Rc<dyn Fn(u8)>,
    on_accept_steward_offer: Rc<dyn Fn(String, String)>,
    on_open_pr: Rc<dyn Fn(u64)>,
    on_open_issue: Rc<dyn Fn(u64)>,
) -> impl IntoElement {
    let bound = state.bound;
    let enabled = state.enabled;
    let saving = state.saving;
    let remote_only = state.remote_only;
    let status_tone = state.status_tone;
    let bot_id_current = state.bot_id.clone();
    let bot_name = state
        .bot_name
        .clone()
        .unwrap_or_else(|| copy::text("Unassigned", "未指派管家", "未指派管家").to_string());
    let status_label = if state.status_label.is_empty() {
        copy::text("Unassigned", "未指派", "未指派").to_string()
    } else {
        state.status_label.clone()
    };
    let budget_label = state.budget_label.clone();
    let budget_ratio_pct = state.budget_ratio_pct;
    let worker_occupancy = state.worker_occupancy_label.clone();
    let pending_approval_count = state.pending_approval_count;
    let health_alert = state.health_alert.clone();
    let preset_index = state.preset_index;
    let rules = state.rules.clone();
    let bots = state.bots.clone();
    let workflows = state.workflows.clone();
    let pending_offers = state.pending_offers.clone();
    let runs = state.runs.clone();

    let on_toggle_for_card = on_toggle_steward_enabled.clone();
    let on_unbind_for_card = on_unbind_steward.clone();

    view()
        .flex_col()
        .gap(px(theme::SPACING_MD))
        .test_id("mobile-steward-console")
        // 1. Status, Workers & Daily Budget Card
        .child(
            surface::card()
                .p(px(theme::SPACING_MD))
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            view()
                                .size(px(8.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(move || status_tone.color()),
                        )
                        .child(
                            text(bot_name)
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_detail()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        )
                        .child(
                            view()
                                .px(px(theme::SPACING_SM))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(move || theme::tint(status_tone.color()))
                                .child(
                                    text(status_label)
                                        .text_size(px(theme::font_hint()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || status_tone.color()),
                                ),
                        ),
                )
                .child(when(move || bound && remote_only, move || {
                    view()
                        .px(px(theme::SPACING_SM))
                        .py(px(theme::SPACING_XS))
                        .rounded(px(theme::RADIUS_CHIP))
                        .bg(move || theme::tint(theme::accent_yellow()))
                        .child(
                            text(copy::text(
                                "Remote-only mode: code-editing rules wait until a local project is linked.",
                                "仅远程模式：修改代码类规则需关联本地项目后生效。",
                                "僅遠端模式：修改程式碼類規則需關聯本地專案後生效。",
                            ))
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::accent_yellow),
                        )
                }))
                .child(when(
                    {
                        let has_alert = health_alert.is_some();
                        move || bound && has_alert
                    },
                    {
                        let health_alert = health_alert.clone();
                        move || {
                            view()
                                .px(px(theme::SPACING_SM))
                                .py(px(theme::SPACING_XS))
                                .rounded(px(theme::RADIUS_CHIP))
                                .bg(move || theme::tint(status_tone.color()))
                                .child(
                                    text(health_alert.clone().unwrap_or_default())
                                        .text_size(px(theme::font_hint()))
                                        .text_color(move || status_tone.color()),
                                )
                        }
                    },
                ))
                .child(when(move || bound, {
                    let budget_label = budget_label.clone();
                    let capsule_metric = state.capsule_metric.clone();
                    let worker_occupancy = worker_occupancy.clone();
                    move || {
                        let ratio = budget_ratio_pct.map(|p| (p as f32 / 100.0).clamp(0.0, 1.0));
                        let over_warn = budget_ratio_pct.is_some_and(|p| p >= 80);
                        let worker_summary = if pending_approval_count > 0 {
                            format!(
                                "{} {} · {} {}",
                                copy::text("Workers", "并发", "併發"),
                                worker_occupancy,
                                pending_approval_count,
                                copy::text("pending", "待审批", "待審批")
                            )
                        } else {
                            format!(
                                "{} {}",
                                copy::text("Workers", "并发", "併發"),
                                worker_occupancy
                            )
                        };
                        view()
                            .flex_col()
                            .gap(px(theme::SPACING_XS))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        text(capsule_metric.clone())
                                            .text_size(px(theme::font_hint()))
                                            .text_color(theme::text_secondary),
                                    )
                                    .child(
                                        text(budget_label.clone())
                                            .text_size(px(theme::font_hint()))
                                            .text_color(theme::text_muted),
                                    ),
                            )
                            .child(
                                text(worker_summary)
                                    .text_size(px(theme::font_hint()))
                                    .text_color(if pending_approval_count > 0 {
                                        theme::accent_yellow
                                    } else {
                                        theme::text_muted
                                    }),
                            )
                            .child(when(move || ratio.is_some(), move || {
                                let fill_ratio = ratio.unwrap_or(0.0);
                                view()
                                    .w_full()
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(theme::fill)
                                    .overflow_hidden()
                                    .child(
                                        view()
                                            .h_full()
                                            .w(relative(fill_ratio))
                                            .rounded_full()
                                            .bg(move || {
                                                if over_warn {
                                                    theme::accent_yellow()
                                                } else {
                                                    theme::accent_success()
                                                }
                                            }),
                                    )
                            }))
                    }
                }))
                .child(when(move || bound, move || {
                    let on_toggle_for_card = on_toggle_for_card.clone();
                    let on_unbind_for_card = on_unbind_for_card.clone();
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .pt(px(theme::SPACING_XS))
                        .child(
                            action::tonal(
                                if enabled {
                                    copy::text("Pause Steward", "暂停管家", "暫停管家")
                                } else {
                                    copy::text("Resume Steward", "恢复管家", "恢復管家")
                                },
                                move || on_toggle_for_card(!enabled),
                            )
                            .h(px(theme::SEGMENT_HEIGHT))
                            .flex_1()
                            .disabled(move || saving || stale.get()),
                        )
                        .child(
                            action::tonal_danger(
                                copy::text("Unbind", "解除绑定", "解除綁定"),
                                move || {
                                    let on_unbind = on_unbind_for_card.clone();
                                    spawn(async move {
                                        let ans = nsh_base::alert_dialog()
                                            .title(copy::text(
                                                "Unbind Repo Steward?",
                                                "解除仓库管家绑定？",
                                                "解除倉庫管家綁定？",
                                            ))
                                            .description(copy::text(
                                                "Automated GitHub triage, review, and CI follow-up will stop for this repository.",
                                                "该仓库的自动分流、PR 评审与 CI 跟进将会停止。",
                                                "此儲存庫的自動分流、PR 評審與 CI 跟進將會停止。",
                                            ))
                                            .cancel(
                                                "cancel",
                                                copy::text("Cancel", "取消", "取消"),
                                            )
                                            .destructive(
                                                "unbind",
                                                copy::text("Unbind", "解除绑定", "解除綁定"),
                                            )
                                            .show()
                                            .await;
                                        if matches!(
                                            ans,
                                            Ok(a) if a.action.as_deref() == Some("unbind")
                                        ) {
                                            on_unbind();
                                        }
                                    });
                                },
                            )
                            .h(px(theme::SEGMENT_HEIGHT))
                            .disabled(move || saving || stale.get()),
                        )
                })),
        )
        // 1b. Pending Steward Approvals Card (only visible when offers are pending)
        .child(when(
            {
                let has_offers = !pending_offers.is_empty();
                move || has_offers
            },
            {
                let pending_offers = pending_offers.clone();
                let on_accept_steward_offer = on_accept_steward_offer.clone();
                let on_open_pr = on_open_pr.clone();
                let on_open_issue = on_open_issue.clone();
                move || {
                    let on_accept_steward_offer = on_accept_steward_offer.clone();
                    let on_open_pr = on_open_pr.clone();
                    let on_open_issue = on_open_issue.clone();
                    surface::card()
                        .p(px(theme::SPACING_MD))
                        .gap(px(theme::SPACING_SM))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    text(copy::text(
                                        "Pending Approvals",
                                        "待审批队列",
                                        "待審批佇列",
                                    ))
                                    .text_size(px(theme::font_caption()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::foreground),
                                )
                                .child(
                                    text(pending_offers.len().to_string())
                                        .text_size(px(theme::font_hint()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::accent_yellow),
                                ),
                        )
                        .children(pending_offers.clone().into_iter().take(5).map(move |offer| {
                            let on_accept = on_accept_steward_offer.clone();
                            let on_pr = on_open_pr.clone();
                            let on_issue = on_open_issue.clone();
                            let kind_tone = offer.kind_tone;
                            let bot_id = offer.bot_id.clone();
                            let offer_id = offer.offer_id.clone();
                            let linked_pr = offer.linked_pr;
                            let linked_issue = offer.linked_issue;
                            let action_label = offer.action_label.clone();
                            view()
                                .flex_col()
                                .gap(px(theme::SPACING_XS))
                                .pt(px(theme::SPACING_XS))
                                .border_t(px(1.0))
                                .border_color(theme::border_subtle)
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(theme::SPACING_XS))
                                        .child(
                                            text(offer.kind_label)
                                                .text_size(px(theme::font_hint()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(move || kind_tone.color()),
                                        )
                                        .child(when(
                                            move || linked_pr.is_some() || linked_issue.is_some(),
                                            move || {
                                                let on_pr = on_pr.clone();
                                                let on_issue = on_issue.clone();
                                                let label = if let Some(pr) = linked_pr {
                                                    format!("PR #{pr}")
                                                } else if let Some(issue) = linked_issue {
                                                    format!("#{issue}")
                                                } else {
                                                    String::new()
                                                };
                                                button()
                                                    .on_press(move || {
                                                        if let Some(pr) = linked_pr {
                                                            on_pr(pr);
                                                        } else if let Some(issue) = linked_issue {
                                                            on_issue(issue);
                                                        }
                                                    })
                                                    .child(
                                                        text(label)
                                                            .text_size(px(theme::font_hint()))
                                                            .text_color(theme::primary),
                                                    )
                                            },
                                        )),
                                )
                                .child(
                                    text(offer.title)
                                        .text_size(px(theme::font_body()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::foreground),
                                )
                                .child(when(
                                    {
                                        let has_desc = !offer.description.trim().is_empty();
                                        move || has_desc
                                    },
                                    {
                                        let desc = offer.description.clone();
                                        move || {
                                            text(desc.clone())
                                                .text_size(px(theme::font_hint()))
                                                .text_color(theme::text_secondary)
                                        }
                                    },
                                ))
                                .child(
                                    action::tonal(action_label, move || {
                                        on_accept(bot_id.clone(), offer_id.clone());
                                    })
                                    .h(px(theme::SEGMENT_HEIGHT))
                                    .disabled(move || saving || stale.get()),
                                )
                        }))
                }
            },
        ))
        // 1c. Live Steward Workflows Card
        .child(when(
            {
                let has_workflows = !workflows.is_empty();
                move || has_workflows
            },
            {
                let workflows = workflows.clone();
                let on_open_pr = on_open_pr.clone();
                let on_open_issue = on_open_issue.clone();
                move || {
                    let on_open_pr = on_open_pr.clone();
                    let on_open_issue = on_open_issue.clone();
                    surface::card()
                        .p(px(theme::SPACING_MD))
                        .gap(px(theme::SPACING_SM))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    text(copy::text(
                                        "Live Workflows",
                                        "实时托管工作流",
                                        "即時託管工作流",
                                    ))
                                    .text_size(px(theme::font_caption()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::foreground),
                                )
                                .child(
                                    text(workflows.len().to_string())
                                        .text_size(px(theme::font_hint()))
                                        .text_color(theme::text_muted),
                                ),
                        )
                        .children(workflows.clone().into_iter().take(6).map(move |wf| {
                            let on_pr = on_open_pr.clone();
                            let on_issue = on_open_issue.clone();
                            let tone = wf.stage_tone;
                            let linked_pr = wf.linked_pr;
                            let linked_issue = wf.linked_issue;
                            let clickable = linked_pr.is_some() || linked_issue.is_some();
                            let step = wf.step;
                            let retry_badge = wf.retry_badge.clone();
                            let summary = wf.summary.clone();
                            button()
                                .on_press(move || {
                                    if let Some(pr) = linked_pr {
                                        on_pr(pr);
                                    } else if let Some(issue) = linked_issue {
                                        on_issue(issue);
                                    }
                                })
                                .disabled(move || !clickable)
                                .w_full()
                                .flex_col()
                                .gap(px(theme::SPACING_XS))
                                .pt(px(theme::SPACING_XS))
                                .border_t(px(1.0))
                                .border_color(theme::border_subtle)
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(theme::SPACING_XS))
                                        .child(
                                            text(wf.target_label)
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .text_size(px(theme::font_body()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::foreground),
                                        )
                                        .child(
                                            view()
                                                .px(px(theme::SPACING_SM))
                                                .py(px(2.0))
                                                .rounded_full()
                                                .bg(move || theme::tint(tone.color()))
                                                .child(
                                                    text(wf.stage_label)
                                                        .text_size(px(theme::font_hint()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(move || tone.color()),
                                                ),
                                        ),
                                )
                                .child(
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .gap(px(3.0))
                                        .children((1..=6u8).map(move |idx| {
                                            let filled = idx <= step;
                                            view()
                                                .flex_1()
                                                .h(px(3.0))
                                                .rounded_full()
                                                .bg(move || {
                                                    if filled {
                                                        tone.color()
                                                    } else {
                                                        theme::fill()
                                                    }
                                                })
                                        })),
                                )
                                .child(when(
                                    {
                                        let has_meta = retry_badge.is_some() || summary.is_some();
                                        move || has_meta
                                    },
                                    move || {
                                        let text_line = match (&retry_badge, &summary) {
                                            (Some(r), Some(s)) => format!("{r} · {s}"),
                                            (Some(r), None) => r.clone(),
                                            (None, Some(s)) => s.clone(),
                                            (None, None) => String::new(),
                                        };
                                        text(text_line)
                                            .truncate()
                                            .text_size(px(theme::font_hint()))
                                            .text_color(theme::text_secondary)
                                    },
                                ))
                        }))
                }
            },
        ))
        // 2. Primary Steward Bot Selection Card
        .child(
            surface::card()
                .p(px(theme::SPACING_MD))
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            text(copy::text(
                                "Primary Steward Bot",
                                "主仓库管家 Bot",
                                "主倉庫管家 Bot",
                            ))
                            .text_size(px(theme::font_caption()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::foreground),
                        )
                        .child(
                            action::link(
                                copy::text("New Steward Bot", "新建仓库管家", "新建倉庫管家"),
                                move || on_create_and_bind_steward(),
                            )
                            .disabled(move || saving || stale.get()),
                        ),
                )
                .child(when(
                    {
                        let bots_empty = bots.is_empty();
                        move || bots_empty
                    },
                    move || {
                        text(copy::text(
                            "No active bots found. Tap New Steward Bot to create and assign one.",
                            "暂无可用 Bot，点击上方“新建仓库管家”即可创建并绑定。",
                            "尚無可用 Bot，點擊上方「新建倉庫管家」即可建立並綁定。",
                        ))
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_muted)
                    },
                ))
                .child(when(
                    {
                        let has_bots = !bots.is_empty();
                        move || has_bots
                    },
                    {
                        let bots = bots.clone();
                        let bot_id_current = bot_id_current.clone();
                        let on_bind_steward = on_bind_steward.clone();
                        move || {
                            let on_bind_steward = on_bind_steward.clone();
                            let bot_id_current = bot_id_current.clone();
                            view()
                                .flex_row()
                                .flex_wrap()
                                .gap(px(theme::SPACING_XS))
                                .children(bots.clone().into_iter().map(move |bot| {
                                    let is_selected =
                                        bot_id_current.as_deref() == Some(bot.id.as_str());
                                    let bot_id = bot.id.clone();
                                    let label = if is_selected {
                                        format!("✓ {}", bot.name)
                                    } else if bot.is_steward_template {
                                        format!(
                                            "{} · {}",
                                            bot.name,
                                            copy::text("Steward", "管家", "管家")
                                        )
                                    } else {
                                        bot.name
                                    };
                                    let on_bind = on_bind_steward.clone();
                                    button()
                                        .on_press(move || {
                                            if !is_selected {
                                                on_bind(bot_id.clone());
                                            }
                                        })
                                        .disabled(move || saving || stale.get())
                                        .h(px(32.0))
                                        .px(px(theme::SPACING_MD))
                                        .rounded_full()
                                        .items_center()
                                        .justify_center()
                                        .bg(move || {
                                            if is_selected {
                                                theme::action_primary()
                                            } else {
                                                theme::fill()
                                            }
                                        })
                                        .child(
                                            text(label)
                                                .text_size(px(theme::font_caption()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || {
                                                    if is_selected {
                                                        theme::action_primary_label()
                                                    } else {
                                                        theme::foreground()
                                                    }
                                                }),
                                        )
                                }))
                        }
                    },
                )),
        )
        // 3. Automation Policy Presets & Rules Card (when bound)
        .child(when(move || bound, {
            let rules = rules.clone();
            let on_apply_steward_preset = on_apply_steward_preset.clone();
            let on_cycle_steward_rule = on_cycle_steward_rule.clone();
            move || {
                let on_apply_steward_preset = on_apply_steward_preset.clone();
                let on_cycle_steward_rule = on_cycle_steward_rule.clone();
                let presets: [(u8, &'static str); 3] = [
                    (0, copy::text("Conservative", "保守", "保守")),
                    (1, copy::text("Balanced", "平衡", "平衡")),
                    (2, copy::text("Autonomous", "全自动", "全自動")),
                ];
                surface::card()
                    .p(px(theme::SPACING_MD))
                    .gap(px(theme::SPACING_SM))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                text(copy::text("Automation Policy", "自动化策略", "自動化策略"))
                                    .text_size(px(theme::font_caption()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::foreground),
                            )
                            .child(
                                text(if preset_index.is_none() {
                                    copy::text("Custom", "自定义", "自訂")
                                } else {
                                    copy::text("Tap rule to cycle", "点按规则切换", "點按規則切換")
                                })
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_muted),
                            ),
                    )
                    .child(
                        surface::segment_track()
                            .w_full()
                            .children(presets.into_iter().map(move |(idx, label)| {
                                let on_apply = on_apply_steward_preset.clone();
                                surface::segment(
                                    label,
                                    move || preset_index == Some(idx),
                                    move || on_apply(idx),
                                )
                                .flex_1()
                                .disabled(move || saving || stale.get())
                            })),
                    )
                    .child(
                        view()
                            .flex_col()
                            .gap(px(theme::SPACING_XS))
                            .children(rules.clone().into_iter().map(move |rule| {
                                let on_cycle = on_cycle_steward_rule.clone();
                                let key_index = rule.key_index;
                                let mode_tone = rule.mode_tone;
                                button()
                                    .on_press(move || on_cycle(key_index))
                                    .disabled(move || saving || stale.get())
                                    .w_full()
                                    .min_h(px(38.0))
                                    .px(px(theme::SPACING_SM))
                                    .py(px(theme::SPACING_XS))
                                    .rounded(px(theme::RADIUS_CHIP))
                                    .bg(theme::fill)
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(theme::SPACING_SM))
                                    .active(|style| style.opacity(0.75))
                                    .child(
                                        view()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .flex_col()
                                            .child(
                                                text(rule.label)
                                                    .truncate()
                                                    .text_size(px(theme::font_caption()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::foreground),
                                            )
                                            .child(
                                                text(rule.group_label)
                                                    .truncate()
                                                    .text_size(px(theme::font_hint()))
                                                    .text_color(theme::text_muted),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .px(px(theme::SPACING_SM))
                                            .py(px(3.0))
                                            .rounded_full()
                                            .bg(move || theme::tint(mode_tone.color()))
                                            .child(
                                                text(rule.mode_label)
                                                    .text_size(px(theme::font_hint()))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(move || mode_tone.color()),
                                            ),
                                    )
                            })),
                    )
            }
        }))
        // 4. Recent Automation Runs Audit Card
        .child(
            surface::card()
                .p(px(theme::SPACING_MD))
                .gap(px(theme::SPACING_SM))
                .child(
                    text(copy::text(
                        "Recent Automation Runs",
                        "近期自动化记录",
                        "近期自動化紀錄",
                    ))
                    .text_size(px(theme::font_caption()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::foreground),
                )
                .child(when(
                    {
                        let runs_empty = runs.is_empty();
                        move || runs_empty
                    },
                    move || {
                        empty_list_state(
                            busy,
                            copy::text(
                                "No automation runs recorded for this repository yet.",
                                "该仓库暂无自动化执行记录。",
                                "此儲存庫尚無自動化執行紀錄。",
                            ),
                        )
                    },
                ))
                .child(when(
                    {
                        let has_runs = !runs.is_empty();
                        move || has_runs
                    },
                    {
                        let runs = runs.clone();
                        let on_open_pr = on_open_pr.clone();
                        let on_open_issue = on_open_issue.clone();
                        move || {
                            let on_open_pr = on_open_pr.clone();
                            let on_open_issue = on_open_issue.clone();
                            view()
                                .flex_col()
                                .gap(px(theme::SPACING_XS))
                                .children(runs.clone().into_iter().map(move |run| {
                                    steward_run_row_card(
                                        run,
                                        on_open_pr.clone(),
                                        on_open_issue.clone(),
                                    )
                                }))
                        }
                    },
                )),
        )
}

fn steward_run_row_card(
    run: ForgeStewardRunRowView,
    on_open_pr: Rc<dyn Fn(u64)>,
    on_open_issue: Rc<dyn Fn(u64)>,
) -> impl IntoElement {
    let status_tone = run.status_tone;
    let linked_pr = run.linked_pr;
    let linked_issue = run.linked_issue;
    let clickable = linked_pr.is_some() || linked_issue.is_some();
    let meta = match run.cost_label.as_deref() {
        Some(cost) if !cost.is_empty() => {
            format!("{} · {} · {}", run.decision_label, cost, run.time_label)
        }
        _ => format!("{} · {}", run.decision_label, run.time_label),
    };
    let summary = run.summary.clone();
    let has_summary = summary.as_deref().is_some_and(|s| !s.is_empty());

    button()
        .on_press(move || {
            if let Some(pr) = linked_pr {
                on_open_pr(pr);
            } else if let Some(issue) = linked_issue {
                on_open_issue(issue);
            }
        })
        .disabled(move || !clickable)
        .w_full()
        .p(px(theme::SPACING_SM))
        .rounded(px(theme::RADIUS_CHIP))
        .bg(theme::fill)
        .flex_col()
        .gap(px(2.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_XS))
                .child(
                    view()
                        .size(px(7.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(move || status_tone.color()),
                )
                .child(
                    text(format!("{} · {}", run.event_label, run.entity_ref))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(
                    text(run.status_label)
                        .text_size(px(theme::font_hint()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || status_tone.color()),
                ),
        )
        .child(
            text(meta)
                .truncate()
                .text_size(px(theme::font_hint()))
                .text_color(theme::text_muted),
        )
        .child(when(
            move || has_summary,
            move || {
                text(summary.clone().unwrap_or_default())
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_secondary)
            },
        ))
}

fn l2_pr_detail_view(host: ForgeHost) -> impl IntoElement {
    let detail = host.detail;
    let busy = host.busy;
    let stale = host.stale;
    let comment_draft = host.comment_draft;
    let failed_log_tail = host.failed_log_tail;
    let sub_tab = signal(0_u8); // 0 = Overview, 1 = Checks, 2 = Files

    let on_post_comment = host.on_post_comment.clone();
    let on_open_submit_review = host.on_open_submit_review.clone();
    let on_open_confirm_merge = host.on_open_confirm_merge.clone();
    let on_quote_comment = host.on_quote_comment.clone();
    let on_toggle_file_viewed = host.on_toggle_file_viewed.clone();
    let on_load_failed_log = host.on_load_failed_log.clone();
    let on_rerun_ci = host.on_rerun_ci.clone();
    let on_fix_ci = host.on_fix_ci.clone();
    let on_open_session = host.on_open_session.clone();

    let pr = match detail.get() {
        ForgeDetailKind::Pr(pr) => *pr,
        _ => return view().flex_1().into_element(),
    };
    let pr_number = pr.number;
    let head_sha = pr.head_sha.clone();
    let short_sha: String = head_sha.chars().take(7).collect();
    let pr_title = pr.title.clone();
    let can_approve = pr.can_approve;
    let linked_session_ids = pr.linked_session_ids.clone();

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        // Sub-tab selector: Overview | Checks | Files
        .child(
            view()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pb(px(theme::SPACING_SM))
                .child(
                    surface::segment_track()
                        .w_full()
                        .child(
                            surface::segment(
                                copy::text("Overview", "概览", "概覽"),
                                move || sub_tab.get() == 0,
                                move || sub_tab.set(0),
                            )
                            .flex_1(),
                        )
                        .child(
                            surface::segment(
                                copy::text("Checks", "检查", "檢查"),
                                move || sub_tab.get() == 1,
                                move || sub_tab.set(1),
                            )
                            .flex_1(),
                        )
                        .child(
                            surface::segment(
                                copy::text("Files", "文件", "檔案"),
                                move || sub_tab.get() == 2,
                                move || sub_tab.set(2),
                            )
                            .flex_1(),
                        ),
                ),
        )
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .w_full()
                    .px(px(theme::SPACING_MD))
                    .pb(px(theme::SPACING_XL))
                    .flex_col()
                    .gap(px(theme::SPACING_MD))
                    // PR Header Card
                    .child(
                        surface::card()
                            .p(px(theme::SPACING_MD))
                            .gap(px(theme::SPACING_SM))
                            .child(
                                text(pr.title.clone())
                                    .text_size(px(theme::font_body()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::foreground),
                            )
                            .child(
                                text(format!(
                                    "{} · {} → {} · {}",
                                    pr.author, pr.head_branch, pr.base_branch, short_sha
                                ))
                                .text_size(px(theme::font_caption()))
                                .text_color(theme::text_muted),
                            )
                            .child(when(
                                {
                                    let linked_session_ids = linked_session_ids.clone();
                                    move || !linked_session_ids.is_empty()
                                },
                                {
                                    let linked_session_ids = linked_session_ids.clone();
                                    let on_open_session = on_open_session.clone();
                                    move || {
                                        let on_open_session = on_open_session.clone();
                                        view()
                                            .flex_row()
                                            .flex_wrap()
                                            .gap(px(theme::SPACING_XS))
                                            .children(linked_session_ids.clone().into_iter().map(
                                                move |sid| {
                                                    let on_open_session = on_open_session.clone();
                                                    let short_id: String =
                                                        sid.chars().take(8).collect();
                                                    action::tonal(
                                                        format!(
                                                            "{} {short_id}",
                                                            copy::text(
                                                                "Session",
                                                                "会话",
                                                                "工作階段"
                                                            )
                                                        ),
                                                        move || on_open_session(sid.clone()),
                                                    )
                                                    .h(px(28.0))
                                                },
                                            ))
                                    }
                                },
                            ))
                            // Primary action strip: Fix CI / Review (L3 Sheet) / Merge (L3 Sheet)
                            .child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap(px(theme::SPACING_SM))
                                    .child(when(move || pr.is_failing_ci, {
                                        let on_fix_ci = on_fix_ci.clone();
                                        move || {
                                            let on_fix_ci = on_fix_ci.clone();
                                            action::tonal_danger(
                                                copy::text("Fix CI", "修复 CI", "修復 CI"),
                                                move || on_fix_ci(pr_number),
                                            )
                                            .h(px(theme::SEGMENT_HEIGHT))
                                        }
                                    }))
                                    .child({
                                        let on_open_submit_review = on_open_submit_review.clone();
                                        let title_for_review = pr_title.clone();
                                        action::tonal(
                                            copy::text("Review", "评审", "評審"),
                                            move || {
                                                on_open_submit_review(
                                                    pr_number,
                                                    title_for_review.clone(),
                                                    can_approve,
                                                );
                                            },
                                        )
                                        .h(px(theme::SEGMENT_HEIGHT))
                                        .disabled(move || busy.get() || stale.get())
                                    })
                                    .child(when(move || pr.can_merge, {
                                        let on_open_confirm_merge = on_open_confirm_merge.clone();
                                        let head_sha = head_sha.clone();
                                        let title_for_merge = pr_title.clone();
                                        move || {
                                            let on_open_confirm_merge =
                                                on_open_confirm_merge.clone();
                                            let head_sha = head_sha.clone();
                                            let title_for_merge = title_for_merge.clone();
                                            action::solid(
                                                copy::text("Merge", "合并", "合併"),
                                                move || {
                                                    on_open_confirm_merge(
                                                        pr_number,
                                                        title_for_merge.clone(),
                                                        head_sha.clone(),
                                                    );
                                                },
                                            )
                                            .h(px(theme::SEGMENT_HEIGHT))
                                            .disabled(move || busy.get() || stale.get())
                                        }
                                    })),
                            ),
                    )
                    // Overview sub-tab
                    .child(when(move || sub_tab.get() == 0, {
                        let body = pr.body.clone();
                        let review_threads = pr.review_threads.clone();
                        let comments = pr.comments.clone();
                        let on_quote_comment = on_quote_comment.clone();
                        move || {
                            let on_quote_comment = on_quote_comment.clone();
                            let on_quote_thread = on_quote_comment.clone();
                            view()
                                .flex_col()
                                .gap(px(theme::SPACING_SM))
                                .child(when(
                                    {
                                        let body = body.clone();
                                        move || !body.trim().is_empty()
                                    },
                                    {
                                        let body = body.clone();
                                        move || {
                                            surface::card().p(px(theme::SPACING_MD)).child(
                                                text(body.clone())
                                                    .text_size(px(theme::font_detail()))
                                                    .text_color(theme::foreground),
                                            )
                                        }
                                    },
                                ))
                                .children(review_threads.clone().into_iter().map(move |thread| {
                                    review_thread_card(thread, on_quote_thread.clone())
                                }))
                                .children(
                                    comments
                                        .clone()
                                        .into_iter()
                                        .map(move |c| pr_comment_card(c, on_quote_comment.clone())),
                                )
                        }
                    }))
                    // Checks sub-tab
                    .child(when(move || sub_tab.get() == 1, {
                        let checks = pr.checks.clone();
                        let on_load_failed_log = on_load_failed_log.clone();
                        let on_rerun_ci = on_rerun_ci.clone();
                        let on_fix_ci = on_fix_ci.clone();
                        move || {
                            let on_load_failed_log = on_load_failed_log.clone();
                            let on_rerun_ci = on_rerun_ci.clone();
                            let on_fix_ci = on_fix_ci.clone();
                            view()
                                .flex_col()
                                .gap(px(theme::SPACING_SM))
                                .children(checks.clone().into_iter().map(move |chk| {
                                    let on_load_failed_log = on_load_failed_log.clone();
                                    let on_rerun_ci = on_rerun_ci.clone();
                                    let tone = chk.tone;
                                    let run_id = chk.run_id;
                                    surface::card()
                                        .p(px(theme::SPACING_MD))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme::SPACING_SM))
                                        .child(
                                            view()
                                                .size(px(8.0))
                                                .rounded_full()
                                                .bg(move || tone.color()),
                                        )
                                        .child(
                                            view()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .flex_col()
                                                .child(
                                                    text(chk.name)
                                                        .truncate()
                                                        .text_size(px(theme::font_detail()))
                                                        .text_color(theme::foreground),
                                                )
                                                .child(
                                                    text(chk.status_label)
                                                        .text_size(px(theme::font_hint()))
                                                        .text_color(theme::text_muted),
                                                ),
                                        )
                                        .child(when(
                                            move || tone == ForgeTone::Danger && run_id.is_some(),
                                            move || {
                                                let on_load_failed_log = on_load_failed_log.clone();
                                                let on_rerun_ci = on_rerun_ci.clone();
                                                let rid = run_id.unwrap_or(0);
                                                view()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(theme::SPACING_SM))
                                                        .child(action::link(
                                                            copy::text("Logs", "日志", "日誌"),
                                                            move || on_load_failed_log(rid),
                                                        ))
                                                        .child(
                                                            action::link(
                                                                copy::text("Rerun", "重跑", "重跑"),
                                                                move || on_rerun_ci(rid),
                                                            )
                                                            .disabled(move || {
                                                                busy.get() || stale.get()
                                                            }),
                                                        )
                                            },
                                        ))
                                }))
                                .child(when(
                                    move || failed_log_tail.with(Option::is_some),
                                    move || {
                                        let on_fix_ci = on_fix_ci.clone();
                                        surface::card()
                                            .p(px(theme::SPACING_MD))
                                            .gap(px(theme::SPACING_SM))
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .justify_between()
                                                    .child(
                                                        text(copy::text(
                                                            "Failed CI Log Tail",
                                                            "失败 CI 日志尾部",
                                                            "失敗 CI 日誌尾部",
                                                        ))
                                                        .text_size(px(theme::font_caption()))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme::accent_red),
                                                    )
                                                    .child(
                                                        action::tonal_danger(
                                                            copy::text(
                                                                "Fix CI",
                                                                "修复 CI",
                                                                "修復 CI",
                                                            ),
                                                            move || on_fix_ci(pr_number),
                                                        )
                                                        .h(px(30.0)),
                                                    ),
                                            )
                                            .child(
                                                text(move || {
                                                    failed_log_tail.get().unwrap_or_default()
                                                })
                                                .text_size(px(theme::font_hint()))
                                                .text_color(theme::foreground),
                                            )
                                    },
                                ))
                        }
                    }))
                    // Files sub-tab with collapsible per-file diff and Viewed toggle
                    .child(when(move || sub_tab.get() == 2, {
                        let files = pr.files.clone();
                        let on_toggle_file_viewed = on_toggle_file_viewed.clone();
                        move || {
                            let on_toggle_file_viewed = on_toggle_file_viewed.clone();
                            view().flex_col().gap(px(theme::SPACING_SM)).children(
                                files.clone().into_iter().map(move |file| {
                                    let on_toggle = on_toggle_file_viewed.clone();
                                    let path = file.path.clone();
                                    let next_viewed = !file.viewed;
                                    let has_patch = file
                                        .patch_preview
                                        .as_deref()
                                        .is_some_and(|p| !p.trim().is_empty());
                                    let expanded = signal(false);
                                    let patch_lines: Vec<String> = file
                                        .patch_preview
                                        .clone()
                                        .unwrap_or_default()
                                        .lines()
                                        .take(40)
                                        .map(ToString::to_string)
                                        .collect();
                                    surface::card()
                                        .p(px(theme::SPACING_MD))
                                        .gap(px(theme::SPACING_XS))
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(theme::SPACING_SM))
                                                .child(
                                                    view()
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .flex_col()
                                                        .child(
                                                            text(file.path)
                                                                .truncate()
                                                                .text_size(px(theme::font_detail()))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(theme::foreground),
                                                        )
                                                        .child(
                                                            text(format!(
                                                                "{} · +{} -{}",
                                                                file.status,
                                                                file.additions,
                                                                file.deletions
                                                            ))
                                                            .text_size(px(theme::font_hint()))
                                                            .text_color(theme::text_muted),
                                                        ),
                                                )
                                                .child(when(
                                                    move || has_patch,
                                                    move || {
                                                        action::link(
                                                            move || {
                                                                if expanded.get() {
                                                                    SharedString::from(copy::text(
                                                                        "Hide Diff",
                                                                        "收起差异",
                                                                        "收合差異",
                                                                    ))
                                                                } else {
                                                                    SharedString::from(copy::text(
                                                                        "Show Diff",
                                                                        "展开差异",
                                                                        "展開差異",
                                                                    ))
                                                                }
                                                            },
                                                            move || {
                                                                expanded
                                                                    .set(!expanded.get_untracked());
                                                            },
                                                        )
                                                    },
                                                ))
                                                .child(
                                                    action::tonal(
                                                        if file.viewed {
                                                            copy::text("Viewed", "已审阅", "已審閱")
                                                        } else {
                                                            copy::text(
                                                                "Mark Viewed",
                                                                "标记已阅",
                                                                "標記已閱",
                                                            )
                                                        },
                                                        move || {
                                                            on_toggle(
                                                                pr_number,
                                                                path.clone(),
                                                                next_viewed,
                                                            );
                                                        },
                                                    )
                                                    .h(px(32.0)),
                                                ),
                                        )
                                        .child(when(
                                            move || has_patch && expanded.get(),
                                            move || {
                                                let lines = patch_lines.clone();
                                                view()
                                                    .flex_col()
                                                    .p(px(theme::SPACING_SM))
                                                    .rounded(px(theme::RADIUS_CHIP))
                                                    .bg(theme::background)
                                                    .gap(px(2.0))
                                                    .children(lines.into_iter().map(|line| {
                                                        let color = if line.starts_with('+')
                                                            && !line.starts_with("+++")
                                                        {
                                                            theme::accent_success()
                                                        } else if line.starts_with('-')
                                                            && !line.starts_with("---")
                                                        {
                                                            theme::accent_red()
                                                        } else if line.starts_with("@@") {
                                                            theme::text_muted()
                                                        } else {
                                                            theme::text_secondary()
                                                        };
                                                        text(line)
                                                            .text_size(px(theme::font_hint()))
                                                            .text_color(move || color)
                                                    }))
                                            },
                                        ))
                                }),
                            )
                        }
                    })),
            ),
        )
        // Sticky comment composer
        .child(comment_composer_bar(
            comment_draft,
            busy,
            stale,
            move || {
                on_post_comment(true, pr_number);
            },
        ))
        .into_element()
}

fn l2_issue_detail_view(host: ForgeHost) -> impl IntoElement {
    let detail = host.detail;
    let busy = host.busy;
    let stale = host.stale;
    let comment_draft = host.comment_draft;
    let on_post_comment = host.on_post_comment.clone();
    let on_work_on_issue = host.on_work_on_issue.clone();
    let on_handoff_issue_to_bot = host.on_handoff_issue_to_bot.clone();
    let on_open_session = host.on_open_session.clone();
    let on_open_pr = host.on_open_pr.clone();

    let issue = match detail.get() {
        ForgeDetailKind::Issue(issue) => *issue,
        _ => return view().flex_1().into_element(),
    };
    let issue_number = issue.number;
    let labels = issue.labels.clone();
    let linked_session_ids = issue.linked_session_ids.clone();
    let linked_pr_numbers = issue.linked_pr_numbers.clone();
    let linked_bot_count = issue.linked_bot_item_ids.len();

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .w_full()
                    .px(px(theme::SPACING_MD))
                    .pb(px(theme::SPACING_XL))
                    .flex_col()
                    .gap(px(theme::SPACING_MD))
                    .child(
                        surface::card()
                            .p(px(theme::SPACING_MD))
                            .gap(px(theme::SPACING_SM))
                            .child(
                                text(issue.title)
                                    .text_size(px(theme::font_body()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::foreground),
                            )
                            .child(
                                text(format!("{} · {}", issue.author, issue.state_label))
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_muted),
                            )
                            .child(when(
                                {
                                    let labels = labels.clone();
                                    move || !labels.is_empty()
                                },
                                {
                                    let labels = labels.clone();
                                    move || {
                                        view()
                                            .flex_row()
                                            .flex_wrap()
                                            .gap(px(theme::SPACING_XS))
                                            .children(labels.clone().into_iter().map(|lbl| {
                                                view()
                                                    .px(px(theme::SPACING_SM))
                                                    .py(px(2.0))
                                                    .rounded(px(theme::RADIUS_CHIP))
                                                    .bg(theme::fill)
                                                    .child(
                                                        text(lbl)
                                                            .text_size(px(theme::font_hint()))
                                                            .text_color(theme::text_secondary),
                                                    )
                                            }))
                                    }
                                },
                            ))
                            .child(when(
                                {
                                    let has_links = !linked_session_ids.is_empty()
                                        || !linked_pr_numbers.is_empty()
                                        || linked_bot_count > 0;
                                    move || has_links
                                },
                                {
                                    let linked_session_ids = linked_session_ids.clone();
                                    let linked_pr_numbers = linked_pr_numbers.clone();
                                    let on_open_session = on_open_session.clone();
                                    let on_open_pr = on_open_pr.clone();
                                    move || {
                                        let on_open_session = on_open_session.clone();
                                        let on_open_pr = on_open_pr.clone();
                                        view()
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(theme::SPACING_XS))
                                            .children(linked_pr_numbers.clone().into_iter().map(
                                                move |pr_num| {
                                                    let on_open_pr = on_open_pr.clone();
                                                    action::tonal(
                                                        format!("PR #{pr_num}"),
                                                        move || on_open_pr(pr_num),
                                                    )
                                                    .h(px(28.0))
                                                },
                                            ))
                                            .children(linked_session_ids.clone().into_iter().map(
                                                move |sid| {
                                                    let on_open_session = on_open_session.clone();
                                                    let short_id: String =
                                                        sid.chars().take(8).collect();
                                                    action::tonal(
                                                        format!(
                                                            "{} {short_id}",
                                                            copy::text(
                                                                "Session",
                                                                "会话",
                                                                "工作階段"
                                                            )
                                                        ),
                                                        move || on_open_session(sid.clone()),
                                                    )
                                                    .h(px(28.0))
                                                },
                                            ))
                                            .child(when(
                                                move || linked_bot_count > 0,
                                                move || {
                                                    view()
                                                        .px(px(theme::SPACING_SM))
                                                        .py(px(4.0))
                                                        .rounded(px(theme::RADIUS_CHIP))
                                                        .bg(theme::fill)
                                                        .child(
                                                            text(format!(
                                                                "{} ({linked_bot_count})",
                                                                copy::text(
                                                                    "Bot Tasks",
                                                                    "助手任务",
                                                                    "助手任務"
                                                                )
                                                            ))
                                                            .text_size(px(theme::font_hint()))
                                                            .text_color(theme::text_muted),
                                                        )
                                                },
                                            ))
                                    }
                                },
                            ))
                            .child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap(px(theme::SPACING_SM))
                                    .child(
                                        action::solid(
                                            copy::text("Work on Issue", "处理此议题", "處理此議題"),
                                            move || on_work_on_issue(issue_number),
                                        )
                                        .h(px(theme::SEGMENT_HEIGHT)),
                                    )
                                    .child(
                                        action::tonal(
                                            copy::text("Hand Off to Bot", "交给助手", "交給助手"),
                                            move || on_handoff_issue_to_bot(issue_number),
                                        )
                                        .h(px(theme::SEGMENT_HEIGHT))
                                        .disabled(move || busy.get() || stale.get()),
                                    ),
                            ),
                    )
                    .child(when(
                        {
                            let body = issue.body.clone();
                            move || !body.trim().is_empty()
                        },
                        {
                            let body = issue.body.clone();
                            move || {
                                surface::card().p(px(theme::SPACING_MD)).child(
                                    text(body.clone())
                                        .text_size(px(theme::font_detail()))
                                        .text_color(theme::foreground),
                                )
                            }
                        },
                    ))
                    .children(issue.comments.into_iter().map(comment_card)),
            ),
        )
        .child(comment_composer_bar(
            comment_draft,
            busy,
            stale,
            move || {
                on_post_comment(false, issue_number);
            },
        ))
        .into_element()
}

fn l3_create_pr_view(host: ForgeHost) -> impl IntoElement {
    let title = host.create_pr_title;
    let body = host.create_pr_body;
    let base = host.create_pr_base;
    let head = host.create_pr_head;
    let draft = host.create_pr_draft;
    let busy = host.busy;
    let stale = host.stale;
    let on_submit = host.on_submit_create_pr.clone();

    scroll().flex_1().min_h(px(0.0)).child(
        view()
            .w_full()
            .px(px(theme::SPACING_MD))
            .pb(px(theme::SPACING_XL))
            .flex_col()
            .gap(px(theme::SPACING_MD))
            .child(field::text_field_well(
                title,
                copy::text("Pull request title", "合并请求标题", "合併請求標題"),
            ))
            .child(
                view()
                    .flex_row()
                    .gap(px(theme::SPACING_SM))
                    .child(
                        field::text_field_well(
                            head,
                            copy::text("Head branch", "源分支", "來源分支"),
                        )
                        .flex_1(),
                    )
                    .child(
                        field::text_field_well(
                            base,
                            copy::text("Base branch", "目标分支", "目標分支"),
                        )
                        .flex_1(),
                    ),
            )
            .child(field::text_field_well(
                body,
                copy::text("Description", "描述", "描述"),
            ))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        action::tonal(
                            move || {
                                if draft.get() {
                                    SharedString::from(copy::text(
                                        "Draft: On",
                                        "草稿：开",
                                        "草稿：開",
                                    ))
                                } else {
                                    SharedString::from(copy::text(
                                        "Draft: Off",
                                        "草稿：关",
                                        "草稿：關",
                                    ))
                                }
                            },
                            move || draft.set(!draft.get_untracked()),
                        )
                        .h(px(theme::SEGMENT_HEIGHT)),
                    )
                    .child(
                        action::solid(
                            copy::text("Create Pull Request", "创建合并请求", "建立合併請求"),
                            move || {
                                dismiss_keyboard();
                                on_submit();
                            },
                        )
                        .h(px(theme::TOUCH_TARGET))
                        .disabled(move || {
                            busy.get() || stale.get() || title.with(|t| t.trim().is_empty())
                        }),
                    ),
            ),
    )
}

fn l3_create_issue_view(host: ForgeHost) -> impl IntoElement {
    let title = host.create_issue_title;
    let body = host.create_issue_body;
    let busy = host.busy;
    let stale = host.stale;
    let on_submit = host.on_submit_create_issue.clone();

    scroll().flex_1().min_h(px(0.0)).child(
        view()
            .w_full()
            .px(px(theme::SPACING_MD))
            .pb(px(theme::SPACING_XL))
            .flex_col()
            .gap(px(theme::SPACING_MD))
            .child(field::text_field_well(
                title,
                copy::text("Issue title", "议题标题", "議題標題"),
            ))
            .child(field::text_field_well(
                body,
                copy::text("Description", "描述", "描述"),
            ))
            .child(
                action::solid(
                    copy::text("Create Issue", "创建议题", "建立議題"),
                    move || {
                        dismiss_keyboard();
                        on_submit();
                    },
                )
                .w_full()
                .h(px(theme::TOUCH_TARGET))
                .disabled(move || busy.get() || stale.get() || title.with(|t| t.trim().is_empty())),
            ),
    )
}

fn l3_confirm_merge_sheet(host: ForgeHost) -> impl IntoElement {
    let detail = host.detail;
    let busy = host.busy;
    let stale = host.stale;
    let on_merge_pr = host.on_merge_pr.clone();
    let on_back_detail = host.on_back_detail.clone();

    let (pr_number, title, head_sha) = match detail.get() {
        ForgeDetailKind::ConfirmMerge {
            pr_number,
            title,
            head_sha,
        } => (pr_number, title, head_sha),
        _ => return view().flex_1().into_element(),
    };
    let short_sha: String = head_sha.chars().take(7).collect();
    let method = signal(ForgeMergeMethodView::Squash);
    let delete_branch = signal(true);

    scroll()
        .flex_1()
        .min_h(px(0.0))
        .child(
            view()
                .w_full()
                .px(px(theme::SPACING_MD))
                .pb(px(theme::SPACING_XL))
                .flex_col()
                .gap(px(theme::SPACING_MD))
                .child(
                    surface::card()
                        .p(px(theme::SPACING_MD))
                        .gap(px(theme::SPACING_XS))
                        .child(
                            text(format!("#{pr_number} {title}"))
                                .text_size(px(theme::font_body()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        )
                        .child(
                            text(format!(
                                "{}: {short_sha}",
                                copy::text("Pinned Head SHA", "锁定提交 SHA", "鎖定提交 SHA")
                            ))
                            .text_size(px(theme::font_caption()))
                            .text_color(theme::text_muted),
                        ),
                )
                .child(
                    surface::segment_track()
                        .w_full()
                        .child(
                            surface::segment(
                                ForgeMergeMethodView::Merge.label(),
                                move || method.get() == ForgeMergeMethodView::Merge,
                                move || method.set(ForgeMergeMethodView::Merge),
                            )
                            .flex_1(),
                        )
                        .child(
                            surface::segment(
                                ForgeMergeMethodView::Squash.label(),
                                move || method.get() == ForgeMergeMethodView::Squash,
                                move || method.set(ForgeMergeMethodView::Squash),
                            )
                            .flex_1(),
                        )
                        .child(
                            surface::segment(
                                ForgeMergeMethodView::Rebase.label(),
                                move || method.get() == ForgeMergeMethodView::Rebase,
                                move || method.set(ForgeMergeMethodView::Rebase),
                            )
                            .flex_1(),
                        ),
                )
                .child(
                    action::tonal(
                        move || {
                            if delete_branch.get() {
                                SharedString::from(copy::text(
                                    "Delete head branch: On",
                                    "合并后删除分支：开",
                                    "合併後刪除分支：開",
                                ))
                            } else {
                                SharedString::from(copy::text(
                                    "Delete head branch: Off",
                                    "合并后删除分支：关",
                                    "合併後刪除分支：關",
                                ))
                            }
                        },
                        move || delete_branch.set(!delete_branch.get_untracked()),
                    )
                    .h(px(theme::SEGMENT_HEIGHT)),
                )
                .child(
                    view()
                        .flex_row()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            action::tonal(copy::text("Cancel", "取消", "取消"), move || {
                                on_back_detail()
                            })
                            .h(px(theme::TOUCH_TARGET))
                            .flex_1(),
                        )
                        .child({
                            let head_sha = head_sha.clone();
                            action::solid(
                                copy::text("Confirm Merge", "确认合并", "確認合併"),
                                move || {
                                    dismiss_keyboard();
                                    on_merge_pr(
                                        pr_number,
                                        head_sha.clone(),
                                        method.get_untracked(),
                                        delete_branch.get_untracked(),
                                    );
                                },
                            )
                            .h(px(theme::TOUCH_TARGET))
                            .flex_1()
                            .disabled(move || busy.get() || stale.get())
                        }),
                ),
        )
        .into_element()
}

fn l3_submit_review_sheet(host: ForgeHost) -> impl IntoElement {
    let detail = host.detail;
    let busy = host.busy;
    let stale = host.stale;
    let on_submit_review = host.on_submit_review.clone();
    let on_back_detail = host.on_back_detail.clone();

    let (pr_number, title, can_approve) = match detail.get() {
        ForgeDetailKind::SubmitReview {
            pr_number,
            title,
            can_approve,
        } => (pr_number, title, can_approve),
        _ => return view().flex_1().into_element(),
    };
    let event = signal(if can_approve {
        ForgeReviewEventView::Approve
    } else {
        ForgeReviewEventView::Comment
    });
    let review_body = signal(String::new());

    scroll()
        .flex_1()
        .min_h(px(0.0))
        .child(
            view()
                .w_full()
                .px(px(theme::SPACING_MD))
                .pb(px(theme::SPACING_XL))
                .flex_col()
                .gap(px(theme::SPACING_MD))
                .child(
                    surface::card().p(px(theme::SPACING_MD)).child(
                        text(format!("#{pr_number} {title}"))
                            .text_size(px(theme::font_body()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::foreground),
                    ),
                )
                .child(
                    surface::segment_track()
                        .w_full()
                        .child(
                            surface::segment(
                                ForgeReviewEventView::Comment.label(),
                                move || event.get() == ForgeReviewEventView::Comment,
                                move || event.set(ForgeReviewEventView::Comment),
                            )
                            .flex_1(),
                        )
                        .child(when(
                            move || can_approve,
                            move || {
                                surface::segment(
                                    ForgeReviewEventView::Approve.label(),
                                    move || event.get() == ForgeReviewEventView::Approve,
                                    move || event.set(ForgeReviewEventView::Approve),
                                )
                                .flex_1()
                            },
                        ))
                        .child(
                            surface::segment(
                                ForgeReviewEventView::RequestChanges.label(),
                                move || event.get() == ForgeReviewEventView::RequestChanges,
                                move || event.set(ForgeReviewEventView::RequestChanges),
                            )
                            .flex_1(),
                        ),
                )
                .child(field::text_field_well(
                    review_body,
                    copy::text("Review summary", "评审说明", "評審說明"),
                ))
                .child(
                    view()
                        .flex_row()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            action::tonal(copy::text("Cancel", "取消", "取消"), move || {
                                on_back_detail()
                            })
                            .h(px(theme::TOUCH_TARGET))
                            .flex_1(),
                        )
                        .child(
                            action::solid(
                                copy::text("Submit Review", "提交评审", "提交評審"),
                                move || {
                                    dismiss_keyboard();
                                    on_submit_review(
                                        pr_number,
                                        event.get_untracked(),
                                        review_body.get_untracked(),
                                    );
                                },
                            )
                            .h(px(theme::TOUCH_TARGET))
                            .flex_1()
                            .disabled(move || {
                                busy.get()
                                    || stale.get()
                                    || (event.get() == ForgeReviewEventView::RequestChanges
                                        && review_body.with(|b| b.trim().is_empty()))
                            }),
                        ),
                ),
        )
        .into_element()
}

fn pr_row_card(pr: ForgePrRowView, on_open: Rc<dyn Fn(u64)>) -> impl IntoElement {
    let number = pr.number;
    let state_tone = pr.state_tone;
    let check_tone = pr.check_tone;
    button()
        .on_press(move || on_open(number))
        .w_full()
        .min_h(px(theme::TOUCH_TARGET))
        .p(px(theme::SPACING_MD))
        .rounded(px(theme::RADIUS_CARD))
        .bg(theme::block_surface)
        .border_1()
        .border_color(theme::hairline)
        .flex_col()
        .gap(px(theme::SPACING_XS))
        .active(|style| style.bg(theme::row_pressed_bg()))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .size(px(8.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(move || state_tone.color()),
                )
                .child(
                    text(format!("#{} {}", pr.number, pr.title))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    text(format!(
                        "{} · {} → {}",
                        pr.author, pr.head_branch, pr.base_branch
                    ))
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(theme::font_hint()))
                    .text_color(theme::text_muted),
                )
                .child(
                    text(pr.check_label)
                        .text_size(px(theme::font_hint()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || check_tone.color()),
                ),
        )
}

fn issue_row_card(issue: ForgeIssueRowView, on_open: Rc<dyn Fn(u64)>) -> impl IntoElement {
    let number = issue.number;
    let state_tone = issue.state_tone;
    button()
        .on_press(move || on_open(number))
        .w_full()
        .min_h(px(theme::TOUCH_TARGET))
        .p(px(theme::SPACING_MD))
        .rounded(px(theme::RADIUS_CARD))
        .bg(theme::block_surface)
        .border_1()
        .border_color(theme::hairline)
        .flex_col()
        .gap(px(theme::SPACING_XS))
        .active(|style| style.bg(theme::row_pressed_bg()))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .size(px(8.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(move || state_tone.color()),
                )
                .child(
                    text(format!("#{} {}", issue.number, issue.title))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                ),
        )
        .child(
            text(copy::fill(
                "{author} · {count} comments",
                "{author} · {count} 条评论",
                "{author} · {count} 則評論",
                &[
                    ("author", issue.author),
                    ("count", issue.comments_count.to_string()),
                ],
            ))
            .text_size(px(theme::font_hint()))
            .text_color(theme::text_muted),
        )
}

fn ci_row_card(
    run: ForgeCiRowView,
    stale: Signal<bool>,
    busy: Signal<bool>,
    on_load_log: Rc<dyn Fn(u64)>,
    on_rerun_ci: Rc<dyn Fn(u64)>,
    on_triage_ci: Rc<dyn Fn(u64)>,
    on_cancel_ci: Rc<dyn Fn(u64)>,
) -> impl IntoElement {
    let tone = run.tone;
    let run_id = run.run_id;
    let failing = run.is_failing;
    let pending = run.is_pending;
    surface::card()
        .p(px(theme::SPACING_MD))
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .child(
            view()
                .size(px(8.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(move || tone.color()),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .child(
                    text(run.workflow_name)
                        .truncate()
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(
                    text(format!("{} · {}", run.head_branch, run.status_label))
                        .truncate()
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_muted),
                ),
        )
        .child(when(
            move || failing,
            move || {
                let on_load_log = on_load_log.clone();
                let on_triage_ci = on_triage_ci.clone();
                let on_rerun_ci = on_rerun_ci.clone();
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(theme::SPACING_SM))
                    .child(action::link(
                        copy::text("Logs", "日志", "日誌"),
                        move || {
                            on_load_log(run_id);
                        },
                    ))
                    .child(
                        action::link(copy::text("Triage", "分诊", "分診"), move || {
                            on_triage_ci(run_id);
                        })
                        .disabled(move || busy.get() || stale.get()),
                    )
                    .child(
                        action::link(copy::text("Rerun", "重跑", "重跑"), move || {
                            on_rerun_ci(run_id);
                        })
                        .disabled(move || busy.get() || stale.get()),
                    )
            },
        ))
        .child(when(
            move || pending,
            move || {
                let on_cancel_ci = on_cancel_ci.clone();
                action::link(copy::text("Cancel", "取消", "取消"), move || {
                    on_cancel_ci(run_id);
                })
                .disabled(move || busy.get() || stale.get())
            },
        ))
}

fn release_row_card(release: ForgeReleaseRowView) -> impl IntoElement {
    surface::card()
        .p(px(theme::SPACING_MD))
        .gap(px(theme::SPACING_XS))
        .child(
            text(format!("{} · {}", release.tag_name, release.name))
                .truncate()
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::foreground),
        )
        .child(
            text(if release.is_prerelease {
                format!(
                    "{} · {}",
                    release.published_at,
                    copy::text("Pre-release", "预发布", "預發行")
                )
            } else {
                release.published_at
            })
            .text_size(px(theme::font_hint()))
            .text_color(theme::text_muted),
        )
}

fn comment_card(comment: ForgeCommentRowView) -> impl IntoElement {
    surface::card()
        .p(px(theme::SPACING_MD))
        .gap(px(theme::SPACING_XS))
        .child(
            text(format!("{} · {}", comment.author, comment.created_at))
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted),
        )
        .child(
            text(comment.body)
                .text_size(px(theme::font_detail()))
                .text_color(theme::foreground),
        )
}

fn review_thread_card(
    thread: ForgeReviewThreadView,
    on_quote: QuoteCommentCallback,
) -> impl IntoElement {
    let location = match thread.line {
        Some(line) => format!("{}:{line}", thread.path),
        None => thread.path.clone(),
    };
    let status_label = if thread.is_resolved {
        copy::text("Resolved", "已解决", "已解決")
    } else {
        copy::text("Open Thread", "评审讨论", "評審討論")
    };
    let resolved = thread.is_resolved;
    surface::card()
        .p(px(theme::SPACING_MD))
        .gap(px(theme::SPACING_SM))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACING_SM))
                .child(
                    text(location)
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_hint()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground),
                )
                .child(
                    text(status_label)
                        .text_size(px(theme::font_hint()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            if resolved {
                                theme::accent_success()
                            } else {
                                theme::accent_yellow()
                            }
                        }),
                ),
        )
        .children(thread.comments.into_iter().map(move |comment| {
            let on_quote = on_quote.clone();
            let author = comment.author.clone();
            let body = comment.body.clone();
            view()
                .flex_col()
                .gap(px(theme::SPACING_XS))
                .pt(px(theme::SPACING_XS))
                .border_t_1()
                .border_color(theme::hairline)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            text(format!("{} · {}", comment.author, comment.created_at))
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_hint()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::text_muted),
                        )
                        .child(action::link(
                            copy::text("Quote to Session", "引用到会话", "引用到工作階段"),
                            move || on_quote(author.clone(), body.clone()),
                        )),
                )
                .child(
                    text(comment.body)
                        .text_size(px(theme::font_detail()))
                        .text_color(theme::foreground),
                )
        }))
}

fn pr_comment_card(
    comment: ForgeCommentRowView,
    on_quote: QuoteCommentCallback,
) -> impl IntoElement {
    let author = comment.author.clone();
    let body = comment.body.clone();
    surface::card()
        .p(px(theme::SPACING_MD))
        .gap(px(theme::SPACING_XS))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACING_SM))
                .child(
                    text(format!("{} · {}", comment.author, comment.created_at))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_hint()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_muted),
                )
                .child(action::link(
                    copy::text("Quote to Session", "引用到会话", "引用到工作階段"),
                    move || on_quote(author.clone(), body.clone()),
                )),
        )
        .child(
            text(comment.body)
                .text_size(px(theme::font_detail()))
                .text_color(theme::foreground),
        )
}

fn comment_composer_bar(
    draft: Signal<String>,
    busy: Signal<bool>,
    stale: Signal<bool>,
    on_send: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .flex_shrink_0()
        .px(px(theme::SPACING_MD))
        .py(px(theme::SPACING_SM))
        .border_t_1()
        .border_color(theme::hairline)
        .bg(theme::background)
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .child(
            field::text_field_well(draft, copy::text("Write a comment", "撰写评论", "撰寫評論"))
                .flex_1(),
        )
        .child(
            action::solid(copy::text("Send", "发送", "傳送"), move || {
                dismiss_keyboard();
                on_send();
            })
            .h(px(theme::TOUCH_TARGET))
            .disabled(move || busy.get() || stale.get() || draft.with(|d| d.trim().is_empty())),
        )
}

fn empty_list_state(busy: Signal<bool>, label: &'static str) -> impl IntoElement {
    view()
        .w_full()
        .py(px(theme::SPACING_XL))
        .items_center()
        .justify_center()
        .child(
            text(move || {
                if busy.get() {
                    copy::text("Loading", "加载中", "載入中").into()
                } else {
                    SharedString::from(label)
                }
            })
            .text_size(px(theme::font_caption()))
            .text_color(theme::text_muted),
        )
}
