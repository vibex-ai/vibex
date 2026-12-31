//! Native mobile Repo Hub (Forge) screen and compact Changes branch PR/CI card.
//!
//! Mobile Repo Hub focuses on four top-level tabs:
//! - `PR` (read-only list & detail with Markdown rendering, checks, and diff preview)
//! - `Issues` (read-only list & detail with Markdown rendering and cross-links)
//! - `Actions` (read-only CI run monitoring and failed log viewer)
//! - `Automation` (Repo Steward status monitoring, pause/resume, approvals, policy control, and audit runs)
//!
//! All modal surfaces (workspace switcher, failed CI log viewer, Steward management)
//! use native `bottom_sheet` modals so they always dismiss via header close, scrim tap,
//! swipe-down, or system back.

use std::rc::Rc;

use nsh_base::button;
use nsh_core::{element::TextSelectionEvent, prelude::*};

use crate::{
    copy, layout,
    screens::{
        bot_chat::{BotAvatarRenderer, render_bot_avatar},
        git_diff, session,
    },
    theme,
    ui::{
        action, field, markdown,
        sheet::{bottom_sheet, sheet_body, sheet_card, sheet_header},
        surface,
    },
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
    Merged,
}

impl ForgeTone {
    pub(crate) fn color(self) -> Hsla {
        match self {
            Self::Neutral => theme::text_muted(),
            Self::Success => theme::accent_success(),
            Self::Warning => theme::accent_yellow(),
            Self::Danger => theme::accent_red(),
            Self::Accent => theme::accent_blue(),
            Self::Merged => theme::accent_purple(),
        }
    }
}

/// Top-level L1 tabs inside mobile Repo Hub (strictly 4 tabs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ForgeTabView {
    #[default]
    PullRequests,
    Issues,
    CiRuns,
    Automation,
}

impl ForgeTabView {
    pub const ALL: [Self; 4] = [
        Self::Issues,
        Self::PullRequests,
        Self::CiRuns,
        Self::Automation,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Issues => "Issues",
            Self::PullRequests => "PR",
            Self::CiRuns => "Actions",
            Self::Automation => copy::text("Automation", "自动化", "自動化"),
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

/// Local read-only status filter for the Actions tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CiStatusFilter {
    #[default]
    All,
    Failing,
    Pending,
    Passing,
}

impl CiStatusFilter {
    const ALL: [Self; 4] = [Self::All, Self::Failing, Self::Pending, Self::Passing];

    fn label(self) -> &'static str {
        match self {
            Self::All => copy::text("All", "全部", "全部"),
            Self::Failing => copy::text("Failing", "失败", "失敗"),
            Self::Pending => copy::text("Running", "运行中", "執行中"),
            Self::Passing => copy::text("Passing", "通过", "通過"),
        }
    }

    fn matches(self, run: &ForgeCiRowView) -> bool {
        match self {
            Self::All => true,
            Self::Failing => run.is_failing,
            Self::Pending => run.is_pending,
            Self::Passing => run.is_passing,
        }
    }
}

/// Compact 5-state PR/CI card projected for `WorkbenchTab::Changes`.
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

/// One read-only PR/MR row in the L1 list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgePrRowView {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub head_branch: String,
    pub base_branch: String,
    pub state_label: String,
    pub state_tone: ForgeTone,
    pub check_label: Option<String>,
    pub check_tone: ForgeTone,
    pub review_label: Option<String>,
    pub review_tone: ForgeTone,
    pub additions: u32,
    pub deletions: u32,
    pub comments_count: u32,
    pub updated_at: String,
    pub is_draft: bool,
    pub head_sha: String,
}

/// One read-only Issue row in the L1 list.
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
    pub updated_at: String,
}

/// One read-only CI workflow/pipeline run row in the L1 list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeCiRowView {
    pub run_id: u64,
    pub workflow_name: String,
    pub display_title: String,
    pub head_branch: String,
    pub event: String,
    pub status_label: String,
    pub tone: ForgeTone,
    pub updated_at: String,
    pub html_url: String,
    pub is_failing: bool,
    pub is_pending: bool,
    pub is_passing: bool,
}

/// One CI check row inside L2 PR detail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeCheckRowView {
    pub name: String,
    pub workflow_name: Option<String>,
    pub status_label: String,
    pub tone: ForgeTone,
    pub run_id: Option<u64>,
}

/// State of the failed CI log viewer bottom sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeFailedLogView {
    pub run_id: u64,
    pub title: String,
    pub loading: bool,
    pub content: Option<String>,
    pub error: Option<String>,
}

/// One workspace scope option presented in the L1 workspace switcher sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeWorkspaceOptionView {
    pub id: String,
    pub label: String,
    pub detail: String,
}

/// One selectable Bot option in the mobile Repo Steward management sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeStewardBotOptionView {
    pub id: String,
    pub name: String,
    pub avatar_svg: Option<String>,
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
    pub bot_avatar_svg: Option<String>,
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

/// One read-only changed file row inside L2 PR detail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeDiffFileRowView {
    pub path: String,
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    pub viewed: bool,
    pub patch_preview: Option<String>,
}

/// Full read-only L2 PR detail view model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgePrDetailView {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub body: String,
    pub state_label: String,
    pub state_tone: ForgeTone,
    pub check_label: Option<String>,
    pub check_tone: ForgeTone,
    pub review_label: Option<String>,
    pub review_tone: ForgeTone,
    pub head_branch: String,
    pub base_branch: String,
    pub head_sha: String,
    pub additions: u32,
    pub deletions: u32,
    pub changed_files: u32,
    pub updated_at: String,
    pub html_url: String,
    pub labels: Vec<String>,
    pub checks: Vec<ForgeCheckRowView>,
    pub comments: Vec<ForgeCommentRowView>,
    pub review_threads: Vec<ForgeReviewThreadView>,
    pub files: Vec<ForgeDiffFileRowView>,
    pub linked_session_ids: Vec<String>,
}

/// Full read-only L2 Issue detail view model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeIssueDetailView {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub body: String,
    pub state_label: String,
    pub state_tone: ForgeTone,
    pub updated_at: String,
    pub html_url: String,
    pub labels: Vec<String>,
    pub comments: Vec<ForgeCommentRowView>,
    pub linked_session_ids: Vec<String>,
    pub linked_pr_numbers: Vec<u64>,
    pub linked_bot_item_ids: Vec<String>,
}

/// Which read-only detail layer is currently pushed above the L1 Repo Hub list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ForgeDetailKind {
    #[default]
    None,
    Pr(Box<ForgePrDetailView>),
    Issue(Box<ForgeIssueDetailView>),
}

pub type LoadFailedLogCallback = Rc<dyn Fn(u64, String)>;
pub type AcceptStewardOfferCallback = Rc<dyn Fn(String, String)>;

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
    pub steward: Signal<ForgeStewardStateView>,
    pub detail: Signal<ForgeDetailKind>,
    pub failed_log: Signal<Option<ForgeFailedLogView>>,
    pub branch_card: Signal<Option<ForgeBranchCardView>>,
    pub render_avatar: Option<BotAvatarRenderer>,
    pub on_open: Rc<dyn Fn()>,
    pub on_close: Rc<dyn Fn()>,
    pub on_refresh: Rc<dyn Fn()>,
    pub on_load_more: Rc<dyn Fn()>,
    pub on_clear_error: Rc<dyn Fn()>,
    pub on_clear_notice: Rc<dyn Fn()>,
    pub on_select_workspace: Rc<dyn Fn(String)>,
    pub on_select_tab: Rc<dyn Fn(ForgeTabView)>,
    pub on_select_filter: Rc<dyn Fn(ForgeStateFilter)>,
    pub on_submit_search: Rc<dyn Fn()>,
    pub on_toggle_review_requested: Rc<dyn Fn()>,
    pub on_open_pr: Rc<dyn Fn(u64)>,
    pub on_open_issue: Rc<dyn Fn(u64)>,
    pub on_open_session: Rc<dyn Fn(String)>,
    pub on_back_detail: Rc<dyn Fn()>,
    pub on_load_failed_log: LoadFailedLogCallback,
    pub on_close_failed_log: Rc<dyn Fn()>,
    pub on_branch_card_action: Rc<dyn Fn(&str)>,
    pub on_bind_steward: Rc<dyn Fn(String)>,
    pub on_create_and_bind_steward: Rc<dyn Fn()>,
    pub on_unbind_steward: Rc<dyn Fn()>,
    pub on_toggle_steward_enabled: Rc<dyn Fn(bool)>,
    pub on_apply_steward_preset: Rc<dyn Fn(u8)>,
    pub on_cycle_steward_rule: Rc<dyn Fn(u8)>,
    pub on_accept_steward_offer: AcceptStewardOfferCallback,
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
            available_tabs: signal(ForgeTabView::ALL.to_vec()),
            active_tab: signal(ForgeTabView::PullRequests),
            state_filter: signal(ForgeStateFilter::Open),
            search_query: signal(String::new()),
            review_requested_only: signal(false),
            prs: signal(Vec::new()),
            issues: signal(Vec::new()),
            ci_runs: signal(Vec::new()),
            steward: signal(ForgeStewardStateView::default()),
            detail: signal(ForgeDetailKind::None),
            failed_log: signal(None),
            branch_card: signal(None),
            render_avatar: None,
            on_open: Rc::new(|| {}),
            on_close: Rc::new(|| {}),
            on_refresh: Rc::new(|| {}),
            on_load_more: Rc::new(|| {}),
            on_clear_error: Rc::new(|| {}),
            on_clear_notice: Rc::new(|| {}),
            on_select_workspace: Rc::new(|_| {}),
            on_select_tab: Rc::new(|_| {}),
            on_select_filter: Rc::new(|_| {}),
            on_submit_search: Rc::new(|| {}),
            on_toggle_review_requested: Rc::new(|| {}),
            on_open_pr: Rc::new(|_| {}),
            on_open_issue: Rc::new(|_| {}),
            on_open_session: Rc::new(|_| {}),
            on_back_detail: Rc::new(|| {}),
            on_load_failed_log: Rc::new(|_, _| {}),
            on_close_failed_log: Rc::new(|| {}),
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
            dynamic(move || {
                let Some(snapshot) = card.get() else {
                    return view().into_element();
                };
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
                    .into_element()
            })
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
    let failed_log = host.failed_log;
    let steward = host.steward;

    // Local sheet & presentation state.
    let workspace_sheet_open = signal(false);
    let steward_manage_open = signal(false);
    let ci_filter = signal(CiStatusFilter::All);
    let rules_expanded = signal(false);
    let pr_sub_tab = signal(0_u8);
    let last_pr_number = stored(None::<u64>);

    // Close picker sheets automatically when entering detail or unbinding.
    effect(move || {
        let current = detail.get();
        if !matches!(current, ForgeDetailKind::None) {
            workspace_sheet_open.set(false);
            steward_manage_open.set(false);
        }
        if let ForgeDetailKind::Pr(pr) = current {
            let prev = last_pr_number.replace(Some(pr.number));
            if prev != Some(pr.number) {
                pr_sub_tab.set(0);
            }
        } else {
            last_pr_number.replace(None);
        }
    });

    effect(move || {
        if !steward.with(|s| s.bound) {
            steward_manage_open.set(false);
        }
    });

    let on_close = host.on_close.clone();
    let on_back_detail = host.on_back_detail.clone();
    let on_refresh = host.on_refresh.clone();
    let on_clear_error = host.on_clear_error.clone();
    let on_clear_notice = host.on_clear_notice.clone();
    let on_select_workspace = host.on_select_workspace.clone();
    let on_close_failed_log = host.on_close_failed_log.clone();
    let on_bind_steward = host.on_bind_steward.clone();
    let on_create_and_bind_steward = host.on_create_and_bind_steward.clone();
    let on_unbind_steward = host.on_unbind_steward.clone();
    let render_avatar = host.render_avatar.clone();

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .bg(theme::block_page)
        .pt_safe_area()
        .px_safe_area()
        .pb_keyboard_plus(px(theme::SPACING_SM))
        .test_id("repo-hub-page")
        // Top navigation bar (Back + Title/Workspace switcher + Refresh)
        .child(
            view()
                .flex_shrink_0()
                .min_h(px(theme::HEADER_HEIGHT))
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
                        if detail.with_untracked(|d| !matches!(d, ForgeDetailKind::None)) {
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
                        .gap(px(1.0))
                        .child(
                            text(move || match detail.get() {
                                ForgeDetailKind::None => {
                                    copy::text("Repo Hub", "仓库中心", "倉庫中心").to_string()
                                }
                                ForgeDetailKind::Pr(pr) => format!("PR #{}", pr.number),
                                ForgeDetailKind::Issue(issue) => {
                                    format!("Issue #{}", issue.number)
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
                            move || {
                                let can_switch = move || {
                                    workspaces.with(|w| w.len() > 1)
                                        && detail.with(|d| matches!(d, ForgeDetailKind::None))
                                };
                                button()
                                    .test_id("repo-hub-workspace-trigger")
                                    .disabled(move || !can_switch())
                                    .hit_slop(px(4.0))
                                    .on_press(move || {
                                        if workspaces.with_untracked(|w| w.len() > 1)
                                            && detail
                                                .with_untracked(|d| matches!(d, ForgeDetailKind::None))
                                        {
                                            dismiss_keyboard();
                                            workspace_sheet_open.set(true);
                                        }
                                    })
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .active(|style| style.opacity(0.65))
                                    .child(
                                        svg(icon!("git-branch"))
                                            .size(px(12.0))
                                            .flex_shrink_0()
                                            .text_color(theme::text_muted),
                                    )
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
                                            if stale.get() {
                                                format!(
                                                    "{base} · {}",
                                                    copy::text("Cached", "缓存", "快取")
                                                )
                                            } else {
                                                base.to_string()
                                            }
                                        })
                                        .truncate()
                                        .text_size(px(theme::font_hint()))
                                        .text_color(theme::text_muted),
                                    )
                                    .child(when(can_switch, || {
                                        svg(icon!("chevron-down"))
                                            .size(px(12.0))
                                            .flex_shrink_0()
                                            .text_color(theme::text_muted)
                                    }))
                            },
                        )),
                )
                .child(
                    surface::ghost_button(
                        icon!("refresh"),
                        copy::text("Refresh", "刷新", "重新整理"),
                        move || on_refresh(),
                    )
                    .test_id("repo-hub-refresh")
                    .disabled(move || busy.get()),
                ),
        )
        // Offline / rate-limit cached notice banner
        .child(when(
            move || stale.get(),
            move || {
                status_banner(
                    SharedString::from(copy::text(
                        "Showing cached data (offline or rate-limited). Automation controls are paused until refreshed.",
                        "当前展示缓存数据（离线或触发限流），恢复连接前自动化控制已暂停。",
                        "目前顯示快取資料（離線或觸發限流），恢復連線前自動化控制已暫停。",
                    )),
                    ForgeTone::Warning,
                    None,
                )
            },
        ))
        // Readiness diagnostic banner
        .child(when(
            move || readiness_notice.with(Option::is_some),
            move || {
                status_banner(
                    readiness_notice.get().unwrap_or_default(),
                    ForgeTone::Warning,
                    None,
                )
            },
        ))
        // Dismissible error banner
        .child(when(
            move || error.with(Option::is_some),
            {
                let on_clear_error = on_clear_error.clone();
                move || {
                    status_banner(
                        error.get().unwrap_or_default(),
                        ForgeTone::Danger,
                        Some(on_clear_error.clone()),
                    )
                }
            },
        ))
        // Dismissible notice banner
        .child(when(
            move || notice.with(Option::is_some),
            {
                let on_clear_notice = on_clear_notice.clone();
                move || {
                    status_banner(
                        notice.get().unwrap_or_default(),
                        ForgeTone::Success,
                        Some(on_clear_notice.clone()),
                    )
                }
            },
        ))
        // Reactive body: L1 list vs read-only L2 PR / Issue detail
        .child(
            layout::centered_column(layout::WIDE_CONTENT_MAX_WIDTH)
                .flex_1()
                .min_h(px(0.0))
                .child(dynamic({
                    let host = host.clone();
                    move || match detail.get() {
                        ForgeDetailKind::None => l1_list_view(
                            host.clone(),
                            ci_filter,
                            rules_expanded,
                            steward_manage_open,
                        )
                        .into_element(),
                        ForgeDetailKind::Pr(pr) => {
                            l2_pr_detail_view(*pr, host.clone(), pr_sub_tab).into_element()
                        }
                        ForgeDetailKind::Issue(issue) => {
                            l2_issue_detail_view(*issue, host.clone()).into_element()
                        }
                    }
                })),
        )
        .child(when(
            move || keyboard_height().0 == 0.0,
            || view().pb_safe_area().flex_shrink_0(),
        ))
        // Native bottom sheets (always closable via ×, scrim tap, swipe-down, or Back)
        .child(workspace_switcher_sheet(
            workspace_sheet_open,
            workspaces,
            active_workspace_id,
            on_select_workspace,
        ))
        .child(failed_log_viewer_sheet(failed_log, on_close_failed_log))
        .child(steward_manage_sheet(
            steward_manage_open,
            steward,
            stale,
            render_avatar,
            on_bind_steward,
            on_create_and_bind_steward,
            on_unbind_steward,
        ))
}

fn status_banner(
    message: SharedString,
    tone: ForgeTone,
    on_dismiss: Option<Rc<dyn Fn()>>,
) -> impl IntoElement {
    let has_dismiss = on_dismiss.is_some();
    view()
        .flex_shrink_0()
        .mx(px(theme::SPACING_MD))
        .mb(px(theme::SPACING_SM))
        .px(px(theme::SPACING_MD))
        .py(px(theme::SPACING_SM))
        .rounded(px(theme::RADIUS_CHIP))
        .bg(move || theme::tint(tone.color()))
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .child(
            text(message)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(theme::font_hint()))
                .line_height(theme::line_height_for(theme::font_hint()))
                .text_color(move || tone.color()),
        )
        .child(when(
            move || has_dismiss,
            move || {
                let dismiss = on_dismiss.clone();
                button()
                    .size(px(24.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .hit_slop(px(6.0))
                    .accessibility_label(copy::text("Dismiss", "关闭提示", "關閉提示"))
                    .active(|style| style.opacity(0.6))
                    .on_press(move || {
                        if let Some(cb) = &dismiss {
                            cb();
                        }
                    })
                    .child(
                        svg(icon!("x"))
                            .size(px(12.0))
                            .text_color(move || tone.color()),
                    )
            },
        ))
}

fn workspace_switcher_sheet(
    open: Signal<bool>,
    workspaces: Signal<Vec<ForgeWorkspaceOptionView>>,
    active_workspace_id: Signal<Option<String>>,
    on_select_workspace: Rc<dyn Fn(String)>,
) -> impl IntoElement {
    bottom_sheet(
        move || open.get(),
        move || open.set(false),
        view()
            .test_id("repo-hub-workspace-sheet")
            .w_full()
            .max_h(move || px(window().height.0 * 0.72))
            .min_h(px(0.0))
            .child(sheet_header(
                copy::text("Select Workspace", "选择工作区", "選擇工作區"),
                move || open.set(false),
            ))
            .child(
                scroll()
                    .flex_shrink(1.0)
                    .min_h(px(0.0))
                    .child(sheet_body().child(sheet_card().child(each(
                        move || workspaces.get(),
                        |ws: &ForgeWorkspaceOptionView| ws.id.clone(),
                        {
                            let on_select_workspace = on_select_workspace.clone();
                            move |ws, _| {
                                let on_select_workspace = on_select_workspace.clone();
                                let item: ForgeWorkspaceOptionView = ws.get();
                                let ws_id = item.id.clone();
                                let ws_id_for_check = item.id.clone();
                                let detail = item.detail.clone();
                                let has_detail = !detail.is_empty();
                                button()
                                    .w_full()
                                    .min_h(px(theme::ROW_HEIGHT))
                                    .px(px(surface::ROW_INSET))
                                    .py(px(theme::SPACING_SM))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(theme::SPACING_MD))
                                    .border_b_1()
                                    .border_b_color(theme::hairline)
                                    .active(|style| style.bg(theme::row_pressed_bg()))
                                    .on_press(move || {
                                        open.set(false);
                                        on_select_workspace(ws_id.clone());
                                    })
                                    .child(surface::tile(icon!("git-branch")))
                                    .child(
                                        view()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .flex_col()
                                            .gap(px(1.0))
                                            .child(
                                                text(item.label)
                                                    .truncate()
                                                    .text_size(px(theme::font_detail()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::foreground),
                                            )
                                            .child(when(move || has_detail, {
                                                let detail = detail.clone();
                                                move || {
                                                    text(detail.clone())
                                                        .truncate()
                                                        .text_size(px(theme::font_micro()))
                                                        .text_color(theme::text_muted)
                                                }
                                            })),
                                    )
                                    .child(when(
                                        move || {
                                            active_workspace_id
                                                .with(|id| id.as_deref() == Some(&ws_id_for_check))
                                        },
                                        || {
                                            svg(icon!("check"))
                                                .size(px(theme::ICON_MD))
                                                .flex_shrink_0()
                                                .text_color(theme::primary)
                                        },
                                    ))
                            }
                        },
                    )))),
            ),
    )
}

fn failed_log_viewer_sheet(
    failed_log: Signal<Option<ForgeFailedLogView>>,
    on_close: Rc<dyn Fn()>,
) -> impl IntoElement {
    let copied = signal(false);
    effect(move || {
        let _ = failed_log.get();
        copied.set(false);
    });

    let close_for_sheet = on_close.clone();
    let close_for_header = on_close;

    bottom_sheet(
        move || failed_log.with(Option::is_some),
        move || close_for_sheet(),
        view()
            .test_id("repo-hub-failed-log-sheet")
            .w_full()
            .max_h(move || px(window().height.0 * 0.82))
            .min_h(px(0.0))
            .child(sheet_header(
                move || {
                    failed_log
                        .with(|log| log.as_ref().map(|l| l.title.clone()))
                        .filter(|t| !t.trim().is_empty())
                        .unwrap_or_else(|| {
                            copy::text("Failed CI Log", "失败 CI 日志", "失敗 CI 日誌").to_string()
                        })
                },
                move || close_for_header(),
            ))
            .child(
                scroll()
                    .flex_shrink(1.0)
                    .min_h(px(0.0))
                    .child(sheet_body().child(dynamic(move || {
                        let Some(log) = failed_log.get() else {
                            return view().into_element();
                        };
                        if log.loading {
                            return surface::card()
                                .p(px(theme::SPACING_XL))
                                .items_center()
                                .justify_center()
                                .child(
                                    text(copy::text(
                                        "Loading redacted log tail…",
                                        "正在加载脱敏日志尾部…",
                                        "正在載入脫敏日誌尾部…",
                                    ))
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_muted),
                                )
                                .into_element();
                        }
                        if let Some(err) = log.error {
                            return surface::card()
                                .p(px(theme::SPACING_MD))
                                .child(
                                    text(err)
                                        .text_size(px(theme::font_caption()))
                                        .text_color(theme::accent_red),
                                )
                                .into_element();
                        }
                        let content = log.content.unwrap_or_default();
                        if content.trim().is_empty() {
                            return surface::card()
                                .p(px(theme::SPACING_XL))
                                .items_center()
                                .justify_center()
                                .child(
                                    text(copy::text(
                                        "No failed log output captured for this run.",
                                        "该次运行未捕获到失败日志输出。",
                                        "本次執行未擷取到失敗日誌輸出。",
                                    ))
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_muted),
                                )
                                .into_element();
                        }

                        let selection = session::track_text_selection();
                        let copy_payload = content.clone();
                        let font_size = (theme::font_hint()).max(11.0);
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
                                        text(format!("Run #{}", log.run_id))
                                            .text_size(px(theme::font_hint()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::text_muted),
                                    )
                                    .child(
                                        button()
                                            .on_press(move || {
                                                drop(set_clipboard_text(copy_payload.clone()));
                                                copied.set(true);
                                            })
                                            .h(px(28.0))
                                            .px(px(theme::SPACING_SM))
                                            .rounded(px(theme::RADIUS_CONTROL))
                                            .bg(theme::fill)
                                            .flex_row()
                                            .items_center()
                                            .gap(px(4.0))
                                            .active(|style| style.opacity(0.65))
                                            .child(
                                                svg(icon!("copy"))
                                                    .size(px(12.0))
                                                    .text_color(theme::text_secondary),
                                            )
                                            .child(
                                                text(move || {
                                                    if copied.get() {
                                                        copy::text("Copied", "已复制", "已複製")
                                                    } else {
                                                        copy::text("Copy", "复制", "複製")
                                                    }
                                                })
                                                .text_size(px(theme::font_hint()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::text_secondary),
                                            ),
                                    ),
                            )
                            .child(
                                crate::screens::session::pager::guard_horizontal_scroll(
                                    scroll().horizontal(),
                                )
                                .w_full()
                                .child(
                                    view()
                                        .p(px(theme::SPACING_SM))
                                        .rounded(px(theme::RADIUS_CONTROL))
                                        .bg(theme::block_inset)
                                        .selectable(true)
                                        .on_text_selection_change(
                                            move |event: &TextSelectionEvent| {
                                                selection.set_active(!event.text.is_empty());
                                            },
                                        )
                                        .child(
                                            text(content)
                                                .select_text()
                                                .font_family(theme::TERMINAL_FONT_FAMILY)
                                                .text_size(px(font_size))
                                                .line_height(px((font_size * 1.45).round()))
                                                .text_color(theme::foreground),
                                        ),
                                ),
                            )
                            .into_element()
                    }))),
            ),
    )
}

#[allow(clippy::too_many_arguments)]
fn steward_manage_sheet(
    open: Signal<bool>,
    steward: Signal<ForgeStewardStateView>,
    stale: Signal<bool>,
    render_avatar: Option<BotAvatarRenderer>,
    on_bind_steward: Rc<dyn Fn(String)>,
    on_create_and_bind_steward: Rc<dyn Fn()>,
    on_unbind_steward: Rc<dyn Fn()>,
) -> impl IntoElement {
    let confirm_unbind = signal(false);
    effect(move || {
        if !open.get() {
            confirm_unbind.set(false);
        }
    });

    bottom_sheet(
        move || open.get(),
        move || open.set(false),
        view()
            .test_id("repo-hub-steward-manage-sheet")
            .w_full()
            .max_h(move || px(window().height.0 * 0.78))
            .min_h(px(0.0))
            .child(sheet_header(
                copy::text("Manage Automation", "管理自动化", "管理自動化"),
                move || open.set(false),
            ))
            .child(scroll().flex_shrink(1.0).min_h(px(0.0)).child(
                sheet_body().child(dynamic({
                    let render_avatar = render_avatar.clone();
                    let on_bind_steward = on_bind_steward.clone();
                    let on_create_and_bind_steward = on_create_and_bind_steward.clone();
                    let on_unbind_steward = on_unbind_steward.clone();
                    move || {
                        let state = steward.get();
                        let saving = state.saving;
                        let current_bot_id = state.bot_id.clone();
                        let bots = state.bots.clone();
                        let render_avatar = render_avatar.clone();
                        let on_bind = on_bind_steward.clone();
                        let on_create = on_create_and_bind_steward.clone();
                        let on_unbind = on_unbind_steward.clone();

                        view()
                            .flex_col()
                            .gap(px(theme::SPACING_MD))
                            .child(
                                surface::group_label(copy::text(
                                    "Assigned Steward Bot",
                                    "指派的仓库管家 Bot",
                                    "指派的倉庫管家 Bot",
                                )),
                            )
                            .child(
                                sheet_card()
                                    .children(bots.into_iter().map(move |bot| {
                                        let is_selected =
                                            current_bot_id.as_deref() == Some(bot.id.as_str());
                                        let bot_id = bot.id.clone();
                                        let avatar_el = render_bot_avatar(
                                            &render_avatar,
                                            &bot.id,
                                            bot.avatar_svg.as_deref(),
                                            theme::TILE_SIZE,
                                            false,
                                        );
                                        let on_bind = on_bind.clone();
                                        let caption = if bot.paused {
                                            copy::text("Paused", "已暂停", "已暫停")
                                        } else if bot.is_steward_template {
                                            copy::text("Repo Steward", "仓库管家", "倉庫管家")
                                        } else {
                                            copy::text("Active Bot", "可用 Bot", "可用 Bot")
                                        };
                                        button()
                                            .w_full()
                                            .min_h(px(theme::ROW_HEIGHT))
                                            .px(px(surface::ROW_INSET))
                                            .py(px(theme::SPACING_SM))
                                            .flex_row()
                                            .items_center()
                                            .gap(px(theme::SPACING_MD))
                                            .border_b_1()
                                            .border_b_color(theme::hairline)
                                            .disabled(move || saving || stale.get())
                                            .active(|style| style.bg(theme::row_pressed_bg()))
                                            .on_press(move || {
                                                if !is_selected {
                                                    on_bind(bot_id.clone());
                                                }
                                                open.set(false);
                                            })
                                            .child(avatar_el)
                                            .child(
                                                view()
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .flex_col()
                                                    .gap(px(1.0))
                                                    .child(
                                                        text(bot.name)
                                                            .truncate()
                                                            .text_size(px(theme::font_detail()))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(theme::foreground),
                                                    )
                                                    .child(
                                                        text(caption)
                                                            .truncate()
                                                            .text_size(px(theme::font_micro()))
                                                            .text_color(theme::text_muted),
                                                    ),
                                            )
                                            .child(when(
                                                move || is_selected,
                                                || {
                                                    svg(icon!("check"))
                                                        .size(px(theme::ICON_MD))
                                                        .flex_shrink_0()
                                                        .text_color(theme::primary)
                                                },
                                            ))
                                    }))
                                    .child(
                                        button()
                                            .w_full()
                                            .min_h(px(theme::ROW_HEIGHT))
                                            .px(px(surface::ROW_INSET))
                                            .py(px(theme::SPACING_SM))
                                            .flex_row()
                                            .items_center()
                                            .gap(px(theme::SPACING_MD))
                                            .disabled(move || saving || stale.get())
                                            .active(|style| style.bg(theme::row_pressed_bg()))
                                            .on_press(move || {
                                                open.set(false);
                                                on_create();
                                            })
                                            .child(surface::tile(icon!("sparkles")))
                                            .child(
                                                text(copy::text(
                                                    "Create & Assign New Steward Bot",
                                                    "新建并指派仓库管家",
                                                    "新建並指派倉庫管家",
                                                ))
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .text_size(px(theme::font_detail()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::accent_blue),
                                            ),
                                    ),
                            )
                            // Safe inline 2-step Unbind confirmation (no stacked native alert)
                            .child(when(
                                move || state.bound,
                                move || {
                                    let on_unbind = on_unbind.clone();
                                    sheet_card()
                                        .p(px(theme::SPACING_MD))
                                        .gap(px(theme::SPACING_SM))
                                        .child(when(
                                            move || !confirm_unbind.get(),
                                            move || {
                                                action::tonal_danger(
                                                    copy::text(
                                                        "Unbind Repo Steward",
                                                        "解除仓库管家绑定",
                                                        "解除倉庫管家綁定",
                                                    ),
                                                    move || confirm_unbind.set(true),
                                                )
                                                .w_full()
                                                .h(px(theme::TOUCH_TARGET))
                                                .disabled(move || saving || stale.get())
                                            },
                                        ))
                                        .child(when(
                                            move || confirm_unbind.get(),
                                            move || {
                                                let on_unbind = on_unbind.clone();
                                                view()
                                                    .flex_col()
                                                    .gap(px(theme::SPACING_SM))
                                                    .child(
                                                        text(copy::text(
                                                            "Automated triage, PR review, and CI follow-up will stop for this repository.",
                                                            "解除后，该仓库的自动分流、PR 评审与 CI 跟进将会停止。",
                                                            "解除後，此儲存庫的自動分流、PR 評審與 CI 跟進將會停止。",
                                                        ))
                                                        .text_size(px(theme::font_caption()))
                                                        .line_height(theme::line_height_for(
                                                            theme::font_caption(),
                                                        ))
                                                        .text_color(theme::text_secondary),
                                                    )
                                                    .child(
                                                        view()
                                                            .flex_row()
                                                            .gap(px(theme::SPACING_SM))
                                                            .child(
                                                                action::tonal(
                                                                    copy::text(
                                                                        "Cancel", "取消", "取消",
                                                                    ),
                                                                    move || {
                                                                        confirm_unbind.set(false)
                                                                    },
                                                                )
                                                                .flex_1()
                                                                .h(px(theme::SEGMENT_HEIGHT)),
                                                            )
                                                            .child(
                                                                action::tonal_danger(
                                                                    copy::text(
                                                                        "Confirm Unbind",
                                                                        "确认解除",
                                                                        "確認解除",
                                                                    ),
                                                                    move || {
                                                                        confirm_unbind.set(false);
                                                                        open.set(false);
                                                                        on_unbind();
                                                                    },
                                                                )
                                                                .flex_1()
                                                                .h(px(theme::SEGMENT_HEIGHT))
                                                                .disabled(move || {
                                                                    saving || stale.get()
                                                                }),
                                                            ),
                                                    )
                                            },
                                        ))
                                },
                            ))
                            .into_element()
                    }
                })),
            )),
    )
}

fn l1_list_view(
    host: ForgeHost,
    ci_filter: Signal<CiStatusFilter>,
    rules_expanded: Signal<bool>,
    steward_manage_open: Signal<bool>,
) -> impl IntoElement {
    let available_tabs = host.available_tabs;
    let active_tab = host.active_tab;
    let state_filter = host.state_filter;
    let search_query = host.search_query;
    let review_requested_only = host.review_requested_only;
    let prs = host.prs;
    let issues = host.issues;
    let ci_runs = host.ci_runs;
    let steward = host.steward;
    let stale = host.stale;
    let busy = host.busy;
    let has_more = host.has_more;

    let on_select_tab = host.on_select_tab.clone();
    let on_select_filter = host.on_select_filter.clone();
    let on_submit_search = host.on_submit_search.clone();
    let on_toggle_review_requested = host.on_toggle_review_requested.clone();
    let on_open_pr = host.on_open_pr.clone();
    let on_open_issue = host.on_open_issue.clone();
    let on_load_failed_log = host.on_load_failed_log.clone();
    let on_load_more = host.on_load_more.clone();
    let on_bind_steward = host.on_bind_steward.clone();
    let on_create_and_bind_steward = host.on_create_and_bind_steward.clone();
    let on_toggle_steward_enabled = host.on_toggle_steward_enabled.clone();
    let on_apply_steward_preset = host.on_apply_steward_preset.clone();
    let on_cycle_steward_rule = host.on_cycle_steward_rule.clone();
    let on_accept_steward_offer = host.on_accept_steward_offer.clone();
    let render_avatar = host.render_avatar.clone();

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        // 4-tab top segmented control: PR | Issues | Actions | Automation
        .child(
            view()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pb(px(theme::SPACING_SM))
                .child(
                    surface::segment_track()
                        .w_full()
                        .test_id("repo-hub-tab-strip")
                        .child(each(
                            move || available_tabs.get(),
                            |tab: &ForgeTabView| *tab as u8,
                            {
                                let on_select_tab = on_select_tab.clone();
                                move |tab, _| {
                                    let on_select_tab = on_select_tab.clone();
                                    let tab_val: ForgeTabView = tab.get();
                                    let mut seg = surface::segment(
                                        tab_val.label(),
                                        move || active_tab.get() == tab_val,
                                        move || on_select_tab(tab_val),
                                    );
                                    if tab_val == ForgeTabView::Automation {
                                        seg = seg.child(when(
                                            move || {
                                                steward.with(|s| {
                                                    s.bound || s.pending_approval_count > 0
                                                })
                                            },
                                            move || {
                                                let pending =
                                                    steward.with(|s| s.pending_approval_count);
                                                if pending > 0 {
                                                    view()
                                                        .min_w(px(16.0))
                                                        .h(px(16.0))
                                                        .px(px(4.0))
                                                        .rounded_full()
                                                        .bg(theme::accent_yellow)
                                                        .items_center()
                                                        .justify_center()
                                                        .child(
                                                            text(pending.to_string())
                                                                .text_size(px(10.0))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(
                                                                    theme::action_primary_label,
                                                                ),
                                                        )
                                                        .into_element()
                                                } else {
                                                    view()
                                                        .size(px(6.0))
                                                        .flex_shrink_0()
                                                        .rounded_full()
                                                        .bg(move || {
                                                            steward.with(|s| s.status_tone.color())
                                                        })
                                                        .into_element()
                                                }
                                            },
                                        ));
                                    }
                                    seg
                                }
                            },
                        )),
                ),
        )
        // Native pill search bar (PRs & Issues only)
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
                    let on_submit_enter = on_submit_search.clone();
                    let on_submit_clear = on_submit_search.clone();
                    let on_submit_btn = on_submit_search.clone();
                    view()
                        .flex_shrink_0()
                        .px(px(theme::SPACING_MD))
                        .pb(px(theme::SPACING_SM))
                        .child(
                            surface::field_pill()
                                .w_full()
                                .child(surface::field_glyph(icon!("search")))
                                .child(
                                    field::text_field_bare(search_query, move || {
                                        if active_tab.get() == ForgeTabView::Issues {
                                            copy::text(
                                                "Search issues",
                                                "搜索 Issues",
                                                "搜尋 Issues",
                                            )
                                            .to_string()
                                        } else {
                                            copy::text("Search pull requests", "搜索 PR", "搜尋 PR")
                                                .to_string()
                                        }
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .on_submit(
                                        move |_: &str| {
                                            dismiss_keyboard();
                                            on_submit_enter();
                                        },
                                    ),
                                )
                                .child(when(
                                    move || search_query.with(|q| !q.is_empty()),
                                    move || {
                                        let on_clear = on_submit_clear.clone();
                                        surface::field_clear(
                                            copy::text("Clear search", "清空搜索", "清空搜尋"),
                                            move || {
                                                search_query.set(String::new());
                                                dismiss_keyboard();
                                                on_clear();
                                            },
                                        )
                                    },
                                ))
                                .child(when(
                                    move || search_query.with(|q| !q.trim().is_empty()),
                                    move || {
                                        let on_go = on_submit_btn.clone();
                                        action::link(
                                            copy::text("Search", "搜索", "搜尋"),
                                            move || {
                                                dismiss_keyboard();
                                                on_go();
                                            },
                                        )
                                        .disabled(move || busy.get())
                                    },
                                )),
                        )
                }
            },
        ))
        // Filter chips (PRs & Issues)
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
                    dynamic(move || {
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
                        let on_select_filter = on_select_filter.clone();
                        let on_toggle_review_requested = on_toggle_review_requested.clone();
                        view()
                            .flex_shrink_0()
                            .px(px(theme::SPACING_MD))
                            .pb(px(theme::SPACING_SM))
                            .flex_row()
                            .flex_wrap()
                            .gap(px(6.0))
                            .children(filters.into_iter().map(move |filter| {
                                let on_select_filter = on_select_filter.clone();
                                filter_chip(
                                    filter.label().to_string(),
                                    move || state_filter.get() == filter,
                                    move || on_select_filter(filter),
                                )
                            }))
                            .child(when(move || is_prs, {
                                let on_toggle_review_requested = on_toggle_review_requested.clone();
                                move || {
                                    let on_toggle = on_toggle_review_requested.clone();
                                    filter_chip(
                                        copy::text("Review Req", "待评审", "待評審").to_string(),
                                        move || review_requested_only.get(),
                                        move || on_toggle(),
                                    )
                                }
                            }))
                            .into_element()
                    })
                }
            },
        ))
        // Local read-only status filter chips (Actions tab)
        .child(when(
            move || active_tab.get() == ForgeTabView::CiRuns,
            move || {
                view()
                    .flex_shrink_0()
                    .px(px(theme::SPACING_MD))
                    .pb(px(theme::SPACING_SM))
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(CiStatusFilter::ALL.into_iter().map(move |filter| {
                        let count_label = move || {
                            let count = ci_runs
                                .with(|runs| runs.iter().filter(|r| filter.matches(r)).count());
                            if filter == CiStatusFilter::All || count == 0 {
                                filter.label().to_string()
                            } else {
                                format!("{} {count}", filter.label())
                            }
                        };
                        filter_chip_reactive(
                            count_label,
                            move || ci_filter.get() == filter,
                            move || ci_filter.set(filter),
                        )
                    }))
            },
        ))
        // Scrollable list / Automation console body
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .w_full()
                    .px(px(theme::SPACING_MD))
                    .pb(px(theme::SPACING_XL))
                    .flex_col()
                    .gap(px(theme::SPACING_SM))
                    // 1. Pull Requests (read-only)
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
                                                icon!("git-branch"),
                                                copy::text(
                                                    "No pull requests match this filter.",
                                                    "当前筛选下没有 PR。",
                                                    "目前篩選下沒有 PR。",
                                                ),
                                            )
                                        },
                                    ))
                                    .child(each(
                                        move || prs.get(),
                                        |pr| pr.number,
                                        move |pr, _| pr_row_card(pr.get(), on_open_pr.clone()),
                                    ))
                            }
                        },
                    ))
                    // 2. Issues (read-only)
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
                                            icon!("message-square"),
                                            copy::text(
                                                "No issues match this filter.",
                                                "当前筛选下没有 Issue。",
                                                "目前篩選下沒有 Issue。",
                                            ),
                                        )
                                    },
                                ))
                                .child(each(
                                    move || issues.get(),
                                    |issue| issue.number,
                                    move |issue, _| {
                                        issue_row_card(issue.get(), on_open_issue.clone())
                                    },
                                ))
                        }
                    }))
                    // 3. Actions / CI Runs (read-only)
                    .child(when(move || active_tab.get() == ForgeTabView::CiRuns, {
                        let on_load_failed_log = on_load_failed_log.clone();
                        move || {
                            let on_load_failed_log = on_load_failed_log.clone();
                            let filtered_runs = computed(move || {
                                let filter = ci_filter.get();
                                ci_runs.with(|runs| {
                                    runs.iter()
                                        .filter(|r| filter.matches(r))
                                        .cloned()
                                        .collect::<Vec<_>>()
                                })
                            });
                            view()
                                .flex_col()
                                .gap(px(theme::SPACING_SM))
                                .child(when(
                                    move || filtered_runs.with(Vec::is_empty),
                                    move || {
                                        empty_list_state(
                                            busy,
                                            icon!("activity"),
                                            copy::text(
                                                "No workflow runs match this filter.",
                                                "当前筛选下暂无工作流运行记录。",
                                                "目前篩選下尚無工作流執行紀錄。",
                                            ),
                                        )
                                    },
                                ))
                                .child(each(
                                    move || filtered_runs.get(),
                                    |run| run.run_id,
                                    move |run, _| {
                                        ci_row_card(run.get(), on_load_failed_log.clone())
                                    },
                                ))
                        }
                    }))
                    // 4. Automation (Repo Steward status viewing & control)
                    .child(when(
                        move || active_tab.get() == ForgeTabView::Automation,
                        {
                            let render_avatar = render_avatar.clone();
                            let on_bind_steward = on_bind_steward.clone();
                            let on_create_and_bind_steward = on_create_and_bind_steward.clone();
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
                                    rules_expanded,
                                    steward_manage_open,
                                    render_avatar.clone(),
                                    on_bind_steward.clone(),
                                    on_create_and_bind_steward.clone(),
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
                    // Cursor pagination Load more control (PR / Issues / Actions)
                    .child(when(
                        move || has_more.get() && active_tab.get() != ForgeTabView::Automation,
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

fn filter_chip(
    label: String,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    filter_chip_reactive(move || label.clone(), selected, on_press)
}

fn filter_chip_reactive(
    label: impl Fn() -> String + 'static,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .on_press(on_press)
        .h(px(30.0))
        .px(px(theme::SPACING_MD))
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(move || {
            if selected() {
                theme::action_primary()
            } else {
                theme::fill()
            }
        })
        .active(|style| style.opacity(0.7))
        .child(
            text(label)
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if selected() {
                        theme::action_primary_label()
                    } else {
                        theme::text_secondary()
                    }
                }),
        )
}

#[allow(clippy::too_many_arguments)]
fn steward_console_mobile(
    steward: Signal<ForgeStewardStateView>,
    stale: Signal<bool>,
    busy: Signal<bool>,
    rules_expanded: Signal<bool>,
    steward_manage_open: Signal<bool>,
    render_avatar: Option<BotAvatarRenderer>,
    on_bind_steward: Rc<dyn Fn(String)>,
    on_create_and_bind_steward: Rc<dyn Fn()>,
    on_toggle_steward_enabled: Rc<dyn Fn(bool)>,
    on_apply_steward_preset: Rc<dyn Fn(u8)>,
    on_cycle_steward_rule: Rc<dyn Fn(u8)>,
    on_accept_steward_offer: AcceptStewardOfferCallback,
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
                rules_expanded,
                steward_manage_open,
                render_avatar.clone(),
                on_bind_steward.clone(),
                on_create_and_bind_steward.clone(),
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
    rules_expanded: Signal<bool>,
    steward_manage_open: Signal<bool>,
    render_avatar: Option<BotAvatarRenderer>,
    on_bind_steward: Rc<dyn Fn(String)>,
    on_create_and_bind_steward: Rc<dyn Fn()>,
    on_toggle_steward_enabled: Rc<dyn Fn(bool)>,
    on_apply_steward_preset: Rc<dyn Fn(u8)>,
    on_cycle_steward_rule: Rc<dyn Fn(u8)>,
    on_accept_steward_offer: AcceptStewardOfferCallback,
    on_open_pr: Rc<dyn Fn(u64)>,
    on_open_issue: Rc<dyn Fn(u64)>,
) -> impl IntoElement {
    let bound = state.bound;
    let enabled = state.enabled;
    let saving = state.saving;
    let remote_only = state.remote_only;
    let status_tone = state.status_tone;
    let bot_name = state
        .bot_name
        .clone()
        .unwrap_or_else(|| copy::text("Repo Automation", "仓库自动化", "倉庫自動化").to_string());
    let status_label = if state.status_label.is_empty() {
        copy::text("Not configured", "未启用", "未啟用").to_string()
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
    let auto_rule_count = rules
        .iter()
        .filter(|r| r.mode_tone == ForgeTone::Success)
        .count();
    let ask_rule_count = rules
        .iter()
        .filter(|r| r.mode_tone == ForgeTone::Warning)
        .count();
    let off_rule_count = rules.len().saturating_sub(auto_rule_count + ask_rule_count);

    let hero_avatar: AnyElement = if let Some(bot_id) = state.bot_id.as_deref().filter(|_| bound) {
        render_bot_avatar(
            &render_avatar,
            bot_id,
            state.bot_avatar_svg.as_deref(),
            36.0,
            false,
        )
    } else {
        surface::tile(icon!("bot")).into_element()
    };

    view()
        .flex_col()
        .gap(px(theme::SPACING_MD))
        .test_id("mobile-steward-console")
        // 1. Hero Status, Metrics & Primary Control Card
        .child(
            surface::card()
                .p(px(theme::SPACING_MD))
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .child(hero_avatar)
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(bot_name)
                                        .truncate()
                                        .text_size(px(theme::font_body()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            view()
                                                .size(px(7.0))
                                                .flex_shrink_0()
                                                .rounded_full()
                                                .bg(move || status_tone.color()),
                                        )
                                        .child(
                                            text(status_label)
                                                .truncate()
                                                .text_size(px(theme::font_caption()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || status_tone.color()),
                                        ),
                                ),
                        )
                        .child(when(move || bound, move || {
                            button()
                                .test_id("steward-manage-trigger")
                                .on_press(move || steward_manage_open.set(true))
                                .h(px(32.0))
                                .px(px(theme::SPACING_SM))
                                .rounded(px(theme::RADIUS_CONTROL))
                                .bg(theme::fill)
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .active(|style| style.opacity(0.65))
                                .child(
                                    svg(icon!("sliders-horizontal"))
                                        .size(px(13.0))
                                        .text_color(theme::text_secondary),
                                )
                                .child(
                                    text(copy::text("Manage", "管理", "管理"))
                                        .text_size(px(theme::font_hint()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::text_secondary),
                                )
                        })),
                )
                // Remote-only notice
                .child(when(move || bound && remote_only, move || {
                    view()
                        .px(px(theme::SPACING_SM))
                        .py(px(theme::SPACING_XS))
                        .rounded(px(theme::RADIUS_CONTROL))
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
                // Health alert notice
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
                                .rounded(px(theme::RADIUS_CONTROL))
                                .bg(move || theme::tint(status_tone.color()))
                                .child(
                                    text(health_alert.clone().unwrap_or_default())
                                        .text_size(px(theme::font_hint()))
                                        .text_color(move || status_tone.color()),
                                )
                        }
                    },
                ))
                // Compact Metrics & Budget Bar (when bound)
                .child(when(move || bound, {
                    let budget_label = budget_label.clone();
                    let capsule_metric = state.capsule_metric.clone();
                    let worker_occupancy = worker_occupancy.clone();
                    move || {
                        let ratio = budget_ratio_pct.map(|p| (p as f32 / 100.0).clamp(0.0, 1.0));
                        let over_warn = budget_ratio_pct.is_some_and(|p| p >= 80);
                        let today_value = if capsule_metric.trim().is_empty() {
                            copy::text("Idle", "空闲", "閒置").to_string()
                        } else {
                            capsule_metric.clone()
                        };
                        view()
                            .flex_col()
                            .gap(px(theme::SPACING_SM))
                            .pt(px(theme::SPACING_XS))
                            .child(
                                view()
                                    .flex_row()
                                    .gap(px(theme::SPACING_SM))
                                    .child(steward_metric_tile(
                                        copy::text("Activity", "今日动态", "今日動態"),
                                        today_value,
                                        ForgeTone::Neutral,
                                    ))
                                    .child(steward_metric_tile(
                                        copy::text("Workers", "并发运行", "併發執行"),
                                        worker_occupancy.clone(),
                                        if pending_approval_count > 0 {
                                            ForgeTone::Warning
                                        } else {
                                            ForgeTone::Neutral
                                        },
                                    )),
                            )
                            .child(
                                view()
                                    .p(px(theme::SPACING_SM))
                                    .rounded(px(theme::RADIUS_CONTROL))
                                    .bg(theme::fill)
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                text(copy::text(
                                                    "Daily Budget",
                                                    "每日预算",
                                                    "每日預算",
                                                ))
                                                .text_size(px(theme::font_hint()))
                                                .text_color(theme::text_muted),
                                            )
                                            .child(
                                                text(budget_label.clone())
                                                    .text_size(px(theme::font_hint()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::foreground),
                                            ),
                                    )
                                    .child(when(move || ratio.is_some(), move || {
                                        let fill_ratio = ratio.unwrap_or(0.0);
                                        view()
                                            .w_full()
                                            .h(px(5.0))
                                            .rounded_full()
                                            .bg(theme::block_inset)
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
                                    })),
                            )
                    }
                }))
                // Primary Control Action: Pause / Resume Automation (when bound)
                .child(when(move || bound, move || {
                    let on_toggle_for_card = on_toggle_for_card.clone();
                    if enabled {
                        action::tonal(
                            copy::text("Pause Automation", "暂停自动化", "暫停自動化"),
                            move || on_toggle_for_card(false),
                        )
                        .w_full()
                        .h(px(theme::TOUCH_TARGET))
                        .disabled(move || saving || stale.get())
                        .into_element()
                    } else {
                        action::solid(
                            copy::text("Resume Automation", "恢复自动化", "恢復自動化"),
                            move || on_toggle_for_card(true),
                        )
                        .w_full()
                        .h(px(theme::TOUCH_TARGET))
                        .disabled(move || saving || stale.get())
                        .into_element()
                    }
                }))
                // Unbound setup onboarding right inline
                .child(when(move || !bound, {
                    let bots = bots.clone();
                    let render_avatar = render_avatar.clone();
                    let on_bind_steward = on_bind_steward.clone();
                    let on_create_and_bind_steward = on_create_and_bind_steward.clone();
                    move || {
                        let render_avatar = render_avatar.clone();
                        let on_bind_steward = on_bind_steward.clone();
                        let on_create = on_create_and_bind_steward.clone();
                        let has_bots = !bots.is_empty();
                        view()
                            .flex_col()
                            .gap(px(theme::SPACING_SM))
                            .pt(px(theme::SPACING_XS))
                            .child(
                                text(copy::text(
                                    "Assign a Steward Bot to monitor PRs, triage issues, and keep CI green automatically.",
                                    "绑定仓库管家 Bot 后，可在此实时查看自动化状态、审批操作并随时暂停或恢复。",
                                    "綁定倉庫管家 Bot 後，可在此即時查看自動化狀態、審批操作並隨時暫停或恢復。",
                                ))
                                .text_size(px(theme::font_caption()))
                                .line_height(theme::line_height_for(theme::font_caption()))
                                .text_color(theme::text_secondary),
                            )
                            .child(when(move || has_bots, {
                                let bots = bots.clone();
                                let render_avatar = render_avatar.clone();
                                let on_bind_steward = on_bind_steward.clone();
                                move || {
                                    let render_avatar = render_avatar.clone();
                                    let on_bind_steward = on_bind_steward.clone();
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .gap(px(6.0))
                                        .children(bots.clone().into_iter().map(move |bot| {
                                            let bot_id = bot.id.clone();
                                            let avatar_el = render_bot_avatar(
                                                &render_avatar,
                                                &bot.id,
                                                bot.avatar_svg.as_deref(),
                                                22.0,
                                                false,
                                            );
                                            let on_bind = on_bind_steward.clone();
                                            let label = if bot.is_steward_template {
                                                format!(
                                                    "{} · {}",
                                                    bot.name,
                                                    copy::text("Steward", "管家", "管家")
                                                )
                                            } else {
                                                bot.name
                                            };
                                            button()
                                                .on_press(move || on_bind(bot_id.clone()))
                                                .disabled(move || saving || stale.get())
                                                .h(px(34.0))
                                                .pl(px(8.0))
                                                .pr(px(theme::SPACING_MD))
                                                .rounded_full()
                                                .bg(theme::fill)
                                                .flex_row()
                                                .items_center()
                                                .justify_center()
                                                .gap(px(6.0))
                                                .active(|style| style.opacity(0.7))
                                                .child(avatar_el)
                                                .child(
                                                    text(label)
                                                        .text_size(px(theme::font_caption()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme::foreground),
                                                )
                                        }))
                                }
                            }))
                            .child(
                                action::solid(
                                    copy::text(
                                        "Create & Assign Steward Bot",
                                        "创建并绑定仓库管家",
                                        "建立並綁定倉庫管家",
                                    ),
                                    move || on_create(),
                                )
                                .w_full()
                                .h(px(theme::TOUCH_TARGET))
                                .disabled(move || saving || stale.get()),
                            )
                    }
                })),
        )
        // 2. Pending Steward Approvals Card (highest-priority action when offers await)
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
                                        "待审批操作",
                                        "待審批操作",
                                    ))
                                    .text_size(px(theme::font_caption()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::foreground),
                                )
                                .child(surface::badge(
                                    pending_offers.len().to_string(),
                                    theme::accent_yellow,
                                )),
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
                                .pt(px(theme::SPACING_SM))
                                .border_t_1()
                                .border_color(theme::hairline)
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
                                                    format!("Issue #{issue}")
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
                                                    .hit_slop(px(6.0))
                                                    .child(
                                                        text(label)
                                                            .text_size(px(theme::font_hint()))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(theme::accent_blue),
                                                    )
                                            },
                                        )),
                                )
                                .child(
                                    text(offer.title)
                                        .text_size(px(theme::font_detail()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(when(
                                    {
                                        let has_desc = !offer.description.trim().is_empty();
                                        move || has_desc
                                    },
                                    {
                                        let desc = offer.description.clone();
                                        move || markdown_block(desc.clone(), None)
                                    },
                                ))
                                .child(
                                    action::solid(action_label, move || {
                                        on_accept(bot_id.clone(), offer_id.clone());
                                    })
                                    .w_full()
                                    .h(px(theme::SEGMENT_HEIGHT))
                                    .disabled(move || saving || stale.get()),
                                )
                        }))
                }
            },
        ))
        // 3. Live Steward Workflows Card
        .child(when(
            {
                let show_workflows = bound || !workflows.is_empty();
                move || show_workflows
            },
            {
                let workflows = workflows.clone();
                let on_open_pr = on_open_pr.clone();
                let on_open_issue = on_open_issue.clone();
                move || {
                    let on_open_pr = on_open_pr.clone();
                    let on_open_issue = on_open_issue.clone();
                    let workflows_len = workflows.len();
                    let is_empty = workflows_len == 0;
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
                                .child(when(
                                    move || !is_empty,
                                    move || {
                                        text(workflows_len.to_string())
                                            .text_size(px(theme::font_hint()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::text_muted)
                                    },
                                )),
                        )
                        .child(when(
                            move || is_empty,
                            move || {
                                text(copy::text(
                                    "No active workflows running right now.",
                                    "当前暂无运行中的托管工作流。",
                                    "目前尚無執行中的託管工作流。",
                                ))
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_muted)
                            },
                        ))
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
                                .gap(px(6.0))
                                .pt(px(theme::SPACING_SM))
                                .border_t_1()
                                .border_color(theme::hairline)
                                .active(|style| style.opacity(0.75))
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
                                                .text_size(px(theme::font_detail()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::foreground),
                                        )
                                        .child(tone_pill(wf.stage_label, tone)),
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
        // 4. Automation Policy Presets & Collapsible Rules Card (when bound)
        .child(when(move || bound, {
            let rules = rules.clone();
            let on_apply_steward_preset = on_apply_steward_preset.clone();
            let on_cycle_steward_rule = on_cycle_steward_rule.clone();
            move || {
                let on_apply_steward_preset = on_apply_steward_preset.clone();
                let on_cycle_steward_rule = on_cycle_steward_rule.clone();
                let presets: [(u8, &'static str); 4] = [
                    (0, copy::text("Conservative", "保守", "保守")),
                    (1, copy::text("Balanced", "平衡", "平衡")),
                    (2, copy::text("Autonomous", "全自动", "全自動")),
                    (3, copy::text("Contributor", "贡献者", "貢獻者")),
                ];
                let summary_text = copy::fill(
                    "{auto} Auto · {ask} Ask · {off} Off",
                    "{auto} 自动 · {ask} 审批 · {off} 关闭",
                    "{auto} 自動 · {ask} 審批 · {off} 關閉",
                    &[
                        ("auto", auto_rule_count.to_string()),
                        ("ask", ask_rule_count.to_string()),
                        ("off", off_rule_count.to_string()),
                    ],
                );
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
                                    copy::text("Preset", "预设模式", "預設模式")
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
                    // Collapsible individual rule list
                    .child(
                        button()
                            .on_press(move || rules_expanded.update(|v| *v = !*v))
                            .w_full()
                            .h(px(36.0))
                            .px(px(theme::SPACING_SM))
                            .rounded(px(theme::RADIUS_CONTROL))
                            .bg(theme::fill)
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(theme::SPACING_SM))
                            .active(|style| style.opacity(0.75))
                            .child(
                                text(summary_text)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(theme::font_hint()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::text_secondary),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        text(move || {
                                            if rules_expanded.get() {
                                                copy::text("Hide rules", "收起规则", "收合規則")
                                            } else {
                                                copy::text("Edit rules", "调整规则", "調整規則")
                                            }
                                        })
                                        .text_size(px(theme::font_hint()))
                                        .text_color(theme::text_muted),
                                    )
                                    .child(dynamic(move || {
                                        svg(if rules_expanded.get() {
                                            icon!("chevron-up")
                                        } else {
                                            icon!("chevron-down")
                                        })
                                        .size(px(13.0))
                                        .text_color(theme::text_muted)
                                        .into_element()
                                    })),
                            ),
                    )
                    .child(when(move || rules_expanded.get(), {
                        let rules = rules.clone();
                        let on_cycle_steward_rule = on_cycle_steward_rule.clone();
                        move || {
                            let on_cycle_steward_rule = on_cycle_steward_rule.clone();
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
                                        .min_h(px(40.0))
                                        .px(px(theme::SPACING_SM))
                                        .py(px(theme::SPACING_XS))
                                        .rounded(px(theme::RADIUS_CONTROL))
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
                                        .child(tone_pill(rule.mode_label, mode_tone))
                                }))
                        }
                    }))
            }
        }))
        // 5. Recent Automation Runs Audit Card
        .child(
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
                                let count = runs.len();
                                move || count > 0
                            },
                            {
                                let count = runs.len();
                                move || {
                                    text(count.to_string())
                                        .text_size(px(theme::font_hint()))
                                        .text_color(theme::text_muted)
                                }
                            },
                        )),
                )
                .child(when(
                    {
                        let runs_empty = runs.is_empty();
                        move || runs_empty
                    },
                    move || {
                        empty_list_state(
                            busy,
                            icon!("workflow"),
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

fn steward_metric_tile(label: &'static str, value: String, tone: ForgeTone) -> impl IntoElement {
    let is_neutral = tone == ForgeTone::Neutral;
    view()
        .flex_1()
        .min_w(px(0.0))
        .p(px(theme::SPACING_SM))
        .rounded(px(theme::RADIUS_CONTROL))
        .bg(theme::fill)
        .flex_col()
        .gap(px(2.0))
        .child(
            text(label)
                .truncate()
                .text_size(px(theme::font_hint()))
                .text_color(theme::text_muted),
        )
        .child(
            text(value)
                .truncate()
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if is_neutral {
                        theme::foreground()
                    } else {
                        tone.color()
                    }
                }),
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
        .rounded(px(theme::RADIUS_CONTROL))
        .bg(theme::fill)
        .flex_col()
        .gap(px(3.0))
        .active(|style| style.opacity(0.75))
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
                    .line_height(theme::line_height_for(theme::font_hint()))
                    .text_color(theme::text_secondary)
            },
        ))
}

fn l2_pr_detail_view(
    pr: ForgePrDetailView,
    host: ForgeHost,
    sub_tab: Signal<u8>,
) -> impl IntoElement {
    let on_load_failed_log = host.on_load_failed_log.clone();
    let on_open_session = host.on_open_session.clone();

    let short_sha: String = pr.head_sha.chars().take(7).collect();
    let state_tone = pr.state_tone;
    let check_tone = pr.check_tone;
    let review_tone = pr.review_tone;
    let checks_count = pr.checks.len();
    let files_count = pr.files.len();
    let html_url = pr.html_url.clone();
    let has_url = !html_url.trim().is_empty();
    let labels = pr.labels.clone();
    let linked_session_ids = pr.linked_session_ids.clone();

    let checks_tab_label = if checks_count > 0 {
        format!("{} ({checks_count})", copy::text("Checks", "检查", "檢查"))
    } else {
        copy::text("Checks", "检查", "檢查").to_string()
    };
    let files_tab_label = if files_count > 0 {
        format!("{} ({files_count})", copy::text("Files", "文件", "檔案"))
    } else {
        copy::text("Files", "文件", "檔案").to_string()
    };

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .test_id("repo-hub-pr-detail")
        // Sub-tab selector: Overview | Checks | Files
        .child(
            view()
                .flex_shrink_0()
                .px(px(theme::SPACING_MD))
                .pb(px(theme::SPACING_SM))
                .child(
                    surface::segment_track()
                        .w_full()
                        .child(sub_tab_segment(
                            copy::text("Overview", "概览", "概覽").to_string(),
                            move || sub_tab.get() == 0,
                            move || sub_tab.set(0),
                        ))
                        .child(sub_tab_segment(
                            checks_tab_label,
                            move || sub_tab.get() == 1,
                            move || sub_tab.set(1),
                        ))
                        .child(sub_tab_segment(
                            files_tab_label,
                            move || sub_tab.get() == 2,
                            move || sub_tab.set(2),
                        )),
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
                    // Read-only PR Header Card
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
                                        view()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .flex_row()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(tone_pill(pr.state_label.clone(), state_tone))
                                            .children(
                                                pr.check_label
                                                    .clone()
                                                    .map(|lbl| tone_pill(lbl, check_tone)),
                                            )
                                            .children(
                                                pr.review_label
                                                    .clone()
                                                    .map(|lbl| tone_pill(lbl, review_tone)),
                                            ),
                                    )
                                    .child(when(move || has_url, {
                                        let html_url = html_url.clone();
                                        move || {
                                            let url = html_url.clone();
                                            surface::ghost_button(
                                                icon!("globe"),
                                                copy::text(
                                                    "Open in Browser",
                                                    "在浏览器中打开",
                                                    "在瀏覽器中開啟",
                                                ),
                                                move || open_external_url(url.clone()),
                                            )
                                        }
                                    })),
                            )
                            .child(
                                text(pr.title.clone())
                                    .text_size(px(theme::font_body()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .line_height(theme::line_height_for(theme::font_body()))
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
                            .child(
                                view()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(theme::SPACING_SM))
                                    .child(diff_stat_badge(pr.additions, pr.deletions))
                                    .child(
                                        text(copy::fill(
                                            "{count} files",
                                            "{count} 个文件",
                                            "{count} 個檔案",
                                            &[("count", pr.changed_files.to_string())],
                                        ))
                                        .text_size(px(theme::font_hint()))
                                        .text_color(theme::text_muted),
                                    )
                                    .children((!pr.updated_at.is_empty()).then(|| {
                                        text(pr.updated_at.clone())
                                            .text_size(px(theme::font_hint()))
                                            .text_color(theme::text_muted)
                                    })),
                            )
                            .child(when(
                                {
                                    let has_labels = !labels.is_empty();
                                    move || has_labels
                                },
                                {
                                    let labels = labels.clone();
                                    move || label_chip_row(labels.clone())
                                },
                            ))
                            .child(when(
                                {
                                    let has_sessions = !linked_session_ids.is_empty();
                                    move || has_sessions
                                },
                                {
                                    let linked_session_ids = linked_session_ids.clone();
                                    let on_open_session = on_open_session.clone();
                                    move || {
                                        let on_open_session = on_open_session.clone();
                                        view()
                                            .flex_row()
                                            .flex_wrap()
                                            .gap(px(6.0))
                                            .pt(px(2.0))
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
                                                    .px(px(theme::SPACING_SM))
                                                },
                                            ))
                                    }
                                },
                            )),
                    )
                    // Overview sub-tab (Markdown description + Review threads + Comments)
                    .child(when(move || sub_tab.get() == 0, {
                        let body = pr.body.clone();
                        let review_threads = pr.review_threads.clone();
                        let comments = pr.comments.clone();
                        move || {
                            let has_threads = !review_threads.is_empty();
                            let has_comments = !comments.is_empty();
                            view()
                                .flex_col()
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    surface::card()
                                        .p(px(theme::SPACING_MD))
                                        .gap(px(theme::SPACING_SM))
                                        .child(
                                            text(copy::text("Description", "描述", "描述"))
                                                .text_size(px(theme::font_hint()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::text_muted),
                                        )
                                        .child(markdown_block(
                                            body.clone(),
                                            Some(copy::text(
                                                "No description provided.",
                                                "暂无描述。",
                                                "尚無描述。",
                                            )),
                                        )),
                                )
                                .child(when(move || has_threads, {
                                    let count = review_threads.len();
                                    move || {
                                        surface::group_label(format!(
                                            "{} ({count})",
                                            copy::text("Review Threads", "评审讨论", "評審討論")
                                        ))
                                    }
                                }))
                                .children(
                                    review_threads.clone().into_iter().map(review_thread_card),
                                )
                                .child(when(move || has_comments, {
                                    let count = comments.len();
                                    move || {
                                        surface::group_label(format!(
                                            "{} ({count})",
                                            copy::text("Comments", "评论", "評論")
                                        ))
                                    }
                                }))
                                .children(comments.clone().into_iter().map(comment_card))
                        }
                    }))
                    // Checks sub-tab (read-only status + failed log sheet trigger)
                    .child(when(move || sub_tab.get() == 1, {
                        let checks = pr.checks.clone();
                        let on_load_failed_log = on_load_failed_log.clone();
                        move || {
                            let on_load_failed_log = on_load_failed_log.clone();
                            let empty = checks.is_empty();
                            view()
                                .flex_col()
                                .gap(px(theme::SPACING_SM))
                                .child(when(
                                    move || empty,
                                    move || {
                                        surface::card().p(px(theme::SPACING_LG)).child(
                                            text(copy::text(
                                                "No checks reported for this pull request.",
                                                "该 PR 暂无检查项。",
                                                "此 PR 尚無檢查項。",
                                            ))
                                            .text_center()
                                            .text_size(px(theme::font_caption()))
                                            .text_color(theme::text_muted),
                                        )
                                    },
                                ))
                                .children(checks.clone().into_iter().map(move |chk| {
                                    let on_load_failed_log = on_load_failed_log.clone();
                                    let tone = chk.tone;
                                    let run_id = chk.run_id;
                                    let check_title = chk.name.clone();
                                    let subtitle = match chk.workflow_name.as_deref() {
                                        Some(wf) if !wf.is_empty() && wf != chk.name => {
                                            format!("{wf} · {}", chk.status_label)
                                        }
                                        _ => chk.status_label.clone(),
                                    };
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
                                                .gap(px(2.0))
                                                .child(
                                                    text(chk.name)
                                                        .truncate()
                                                        .text_size(px(theme::font_detail()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme::foreground),
                                                )
                                                .child(
                                                    text(subtitle)
                                                        .truncate()
                                                        .text_size(px(theme::font_hint()))
                                                        .text_color(theme::text_muted),
                                                ),
                                        )
                                        .child(when(
                                            move || tone == ForgeTone::Danger && run_id.is_some(),
                                            move || {
                                                let on_load_failed_log = on_load_failed_log.clone();
                                                let rid = run_id.unwrap_or(0);
                                                let title = check_title.clone();
                                                action::tonal(
                                                    copy::text("Logs", "日志", "日誌"),
                                                    move || on_load_failed_log(rid, title.clone()),
                                                )
                                                .h(px(30.0))
                                                .px(px(theme::SPACING_SM))
                                            },
                                        ))
                                }))
                        }
                    }))
                    // Files sub-tab (read-only collapsible diff with line numbers & horizontal scroll)
                    .child(when(move || sub_tab.get() == 2, {
                        let files = pr.files.clone();
                        let total_add = pr.additions;
                        let total_del = pr.deletions;
                        move || {
                            let empty = files.is_empty();
                            let count = files.len();
                            view()
                                .flex_col()
                                .gap(px(theme::SPACING_SM))
                                .child(when(
                                    move || !empty,
                                    move || {
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .px(px(theme::SPACING_XS))
                                            .child(
                                                text(copy::fill(
                                                    "{count} files changed",
                                                    "共变更 {count} 个文件",
                                                    "共變更 {count} 個檔案",
                                                    &[("count", count.to_string())],
                                                ))
                                                .text_size(px(theme::font_hint()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::text_muted),
                                            )
                                            .child(diff_stat_badge(total_add, total_del))
                                    },
                                ))
                                .child(when(
                                    move || empty,
                                    move || {
                                        surface::card().p(px(theme::SPACING_LG)).child(
                                            text(copy::text(
                                                "No changed files available.",
                                                "暂无文件变更记录。",
                                                "尚無檔案變更紀錄。",
                                            ))
                                            .text_center()
                                            .text_size(px(theme::font_caption()))
                                            .text_color(theme::text_muted),
                                        )
                                    },
                                ))
                                .children(files.clone().into_iter().map(pr_diff_file_card))
                        }
                    })),
            ),
        )
}

fn pr_diff_file_card(file: ForgeDiffFileRowView) -> impl IntoElement {
    let has_patch = file
        .patch_preview
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty());
    let expanded = signal(false);
    let parsed_lines = file
        .patch_preview
        .as_deref()
        .map(parse_pr_patch_lines)
        .unwrap_or_default();

    surface::card()
        .child(
            button()
                .disabled(move || !has_patch)
                .on_press(move || expanded.update(|v| *v = !*v))
                .w_full()
                .p(px(theme::SPACING_MD))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .active(|style| style.bg(theme::row_pressed_bg()))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            text(file.path)
                                .truncate()
                                .text_size(px(theme::font_detail()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::foreground),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    text(file.status)
                                        .text_size(px(theme::font_hint()))
                                        .text_color(theme::text_muted),
                                )
                                .child(diff_stat_badge(file.additions, file.deletions))
                                .child(when(
                                    move || file.viewed,
                                    || {
                                        tone_pill(
                                            copy::text("Viewed", "已阅", "已閱").to_string(),
                                            ForgeTone::Success,
                                        )
                                    },
                                )),
                        ),
                )
                .child(when(
                    move || has_patch,
                    move || {
                        dynamic(move || {
                            svg(if expanded.get() {
                                icon!("chevron-up")
                            } else {
                                icon!("chevron-down")
                            })
                            .size(px(14.0))
                            .flex_shrink_0()
                            .text_color(theme::text_muted)
                            .into_element()
                        })
                    },
                )),
        )
        .child(when(
            move || has_patch && expanded.get(),
            move || render_patch_lines_block(parsed_lines.clone()),
        ))
}

fn parse_pr_patch_lines(patch: &str) -> Vec<git_diff::DiffLine> {
    let sections = git_diff::parse_unified_diff(patch);
    if !sections.is_empty() {
        return sections
            .into_iter()
            .flat_map(|section| section.lines)
            .collect();
    }
    patch
        .lines()
        .map(|raw| {
            let kind = if raw.starts_with("@@") {
                git_diff::DiffLineKind::Hunk
            } else if raw.starts_with('+') && !raw.starts_with("+++") {
                git_diff::DiffLineKind::Added
            } else if raw.starts_with('-') && !raw.starts_with("---") {
                git_diff::DiffLineKind::Removed
            } else {
                git_diff::DiffLineKind::Context
            };
            git_diff::DiffLine {
                kind,
                old_line: None,
                new_line: None,
                text: raw.to_string(),
            }
        })
        .collect()
}

fn render_patch_lines_block(lines: Vec<git_diff::DiffLine>) -> impl IntoElement {
    let font_size = (theme::font_hint()).max(11.0);
    let row_lh = px((font_size * 1.46).round());
    let max_line = lines
        .iter()
        .filter_map(|line| line.old_line.max(line.new_line))
        .max()
        .unwrap_or(0);
    let show_gutter = max_line > 0;
    let gutter_w = ((max_line.to_string().len().max(2) as f32) * 7.0 + 6.0).max(24.0);

    view()
        .w_full()
        .border_t_1()
        .border_color(theme::hairline)
        .bg(theme::block_inset)
        .child(
            crate::screens::session::pager::guard_horizontal_scroll(scroll().horizontal())
                .w_full()
                .child(view().flex_col().flex_shrink_0().py(px(4.0)).children(
                    lines.into_iter().map(move |line| {
                        if line.kind == git_diff::DiffLineKind::Hunk {
                            return view()
                                .w_full()
                                .px(px(theme::SPACING_SM))
                                .py(px(3.0))
                                .bg(theme::diff_hunk_bg)
                                .child(
                                    text(line.text)
                                        .font_family(theme::TERMINAL_FONT_FAMILY)
                                        .text_size(px(font_size - 0.5))
                                        .line_height(row_lh)
                                        .text_color(theme::accent_blue),
                                )
                                .into_element();
                        }

                        struct DiffRowStyle {
                            bg: fn() -> Hsla,
                            sign: &'static str,
                            sign_color: fn() -> Hsla,
                            fg: fn() -> Hsla,
                        }
                        let row_style = match line.kind {
                            git_diff::DiffLineKind::Added => DiffRowStyle {
                                bg: theme::diff_added_bg,
                                sign: "+",
                                sign_color: theme::accent_success,
                                fg: theme::foreground,
                            },
                            git_diff::DiffLineKind::Removed => DiffRowStyle {
                                bg: theme::diff_removed_bg,
                                sign: "-",
                                sign_color: theme::accent_red,
                                fg: theme::foreground,
                            },
                            _ => DiffRowStyle {
                                bg: || theme::background().opacity(0.0),
                                sign: " ",
                                sign_color: theme::text_muted,
                                fg: theme::text_secondary,
                            },
                        };
                        let old_label = line.old_line.map(|n| n.to_string()).unwrap_or_default();
                        let new_label = line.new_line.map(|n| n.to_string()).unwrap_or_default();

                        let mut row = view()
                            .w_full()
                            .flex_row()
                            .items_start()
                            .bg(row_style.bg)
                            .pr(px(theme::SPACING_MD));

                        if show_gutter {
                            row = row
                                .child(
                                    text(old_label)
                                        .w(px(gutter_w))
                                        .flex_shrink_0()
                                        .pr(px(4.0))
                                        .text_right()
                                        .font_family(theme::TERMINAL_FONT_FAMILY)
                                        .text_size(px(font_size - 1.0))
                                        .line_height(row_lh)
                                        .text_color(|| theme::text_muted().opacity(0.65)),
                                )
                                .child(
                                    text(new_label)
                                        .w(px(gutter_w))
                                        .flex_shrink_0()
                                        .pr(px(6.0))
                                        .text_right()
                                        .font_family(theme::TERMINAL_FONT_FAMILY)
                                        .text_size(px(font_size - 1.0))
                                        .line_height(row_lh)
                                        .text_color(|| theme::text_muted().opacity(0.65)),
                                );
                        } else {
                            row = row.pl(px(theme::SPACING_XS));
                        }

                        row.child(
                            text(row_style.sign)
                                .w(px(14.0))
                                .flex_shrink_0()
                                .text_center()
                                .font_family(theme::TERMINAL_FONT_FAMILY)
                                .text_size(px(font_size))
                                .font_weight(FontWeight::SEMIBOLD)
                                .line_height(row_lh)
                                .text_color(row_style.sign_color),
                        )
                        .child(
                            text(line.text)
                                .font_family(theme::TERMINAL_FONT_FAMILY)
                                .text_size(px(font_size))
                                .line_height(row_lh)
                                .text_color(row_style.fg),
                        )
                        .into_element()
                    }),
                )),
        )
}

fn l2_issue_detail_view(issue: ForgeIssueDetailView, host: ForgeHost) -> impl IntoElement {
    let on_open_session = host.on_open_session.clone();
    let on_open_pr = host.on_open_pr.clone();

    let state_tone = issue.state_tone;
    let labels = issue.labels.clone();
    let linked_session_ids = issue.linked_session_ids.clone();
    let linked_pr_numbers = issue.linked_pr_numbers.clone();
    let linked_bot_count = issue.linked_bot_item_ids.len();
    let html_url = issue.html_url.clone();
    let has_url = !html_url.trim().is_empty();
    let comments_count = issue.comments.len();

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .test_id("repo-hub-issue-detail")
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .w_full()
                    .px(px(theme::SPACING_MD))
                    .pb(px(theme::SPACING_XL))
                    .flex_col()
                    .gap(px(theme::SPACING_MD))
                    // Read-only Issue Header Card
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
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(theme::SPACING_SM))
                                            .child(tone_pill(issue.state_label, state_tone))
                                            .children((!issue.updated_at.is_empty()).then(|| {
                                                text(issue.updated_at.clone())
                                                    .text_size(px(theme::font_hint()))
                                                    .text_color(theme::text_muted)
                                            })),
                                    )
                                    .child(when(move || has_url, {
                                        let html_url = html_url.clone();
                                        move || {
                                            let url = html_url.clone();
                                            surface::ghost_button(
                                                icon!("globe"),
                                                copy::text(
                                                    "Open in Browser",
                                                    "在浏览器中打开",
                                                    "在瀏覽器中開啟",
                                                ),
                                                move || open_external_url(url.clone()),
                                            )
                                        }
                                    })),
                            )
                            .child(
                                text(issue.title)
                                    .text_size(px(theme::font_body()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .line_height(theme::line_height_for(theme::font_body()))
                                    .text_color(theme::foreground),
                            )
                            .child(
                                text(issue.author)
                                    .text_size(px(theme::font_caption()))
                                    .text_color(theme::text_muted),
                            )
                            .child(when(
                                {
                                    let has_labels = !labels.is_empty();
                                    move || has_labels
                                },
                                {
                                    let labels = labels.clone();
                                    move || label_chip_row(labels.clone())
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
                                            .gap(px(6.0))
                                            .pt(px(2.0))
                                            .children(linked_pr_numbers.clone().into_iter().map(
                                                move |pr_num| {
                                                    let on_open_pr = on_open_pr.clone();
                                                    action::tonal(
                                                        format!("PR #{pr_num}"),
                                                        move || on_open_pr(pr_num),
                                                    )
                                                    .h(px(28.0))
                                                    .px(px(theme::SPACING_SM))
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
                                                    .px(px(theme::SPACING_SM))
                                                },
                                            ))
                                            .child(when(
                                                move || linked_bot_count > 0,
                                                move || {
                                                    view()
                                                        .px(px(theme::SPACING_SM))
                                                        .py(px(4.0))
                                                        .rounded(px(theme::RADIUS_CONTROL))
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
                            )),
                    )
                    // Markdown Issue Body
                    .child(
                        surface::card()
                            .p(px(theme::SPACING_MD))
                            .gap(px(theme::SPACING_SM))
                            .child(
                                text(copy::text("Description", "描述", "描述"))
                                    .text_size(px(theme::font_hint()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text_muted),
                            )
                            .child(markdown_block(
                                issue.body,
                                Some(copy::text(
                                    "No description provided.",
                                    "暂无描述。",
                                    "尚無描述。",
                                )),
                            )),
                    )
                    // Markdown Comments
                    .child(when(
                        move || comments_count > 0,
                        move || {
                            surface::group_label(format!(
                                "{} ({comments_count})",
                                copy::text("Comments", "评论", "評論")
                            ))
                        },
                    ))
                    .children(issue.comments.into_iter().map(comment_card)),
            ),
        )
}

fn pr_row_card(pr: ForgePrRowView, on_open: Rc<dyn Fn(u64)>) -> impl IntoElement {
    let number = pr.number;
    let state_tone = pr.state_tone;
    let check_tone = pr.check_tone;
    let review_tone = pr.review_tone;

    button()
        .on_press(move || on_open(number))
        .w_full()
        .min_h(px(theme::TOUCH_TARGET))
        .p(px(theme::SPACING_MD))
        .rounded(px(theme::RADIUS_GROUP))
        .bg(theme::block_surface)
        .border_1()
        .border_color(theme::hairline)
        .flex_col()
        .gap(px(6.0))
        .active(|style| style.bg(theme::row_pressed_bg()))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            view()
                                .size(px(8.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(move || state_tone.color()),
                        )
                        .child(
                            text(format!("#{number}"))
                                .text_size(px(theme::font_hint()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text_muted),
                        )
                        .child(tone_pill(pr.state_label, state_tone)),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .children(pr.check_label.map(|lbl| tone_pill(lbl, check_tone)))
                        .children((!pr.updated_at.is_empty()).then(|| {
                            text(pr.updated_at)
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_muted)
                        })),
                ),
        )
        .child(
            text(pr.title)
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::MEDIUM)
                .line_height(theme::line_height_for(theme::font_detail()))
                .text_color(theme::foreground),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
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
                    view()
                        .flex_row()
                        .items_center()
                        .flex_shrink_0()
                        .gap(px(6.0))
                        .children(pr.review_label.map(|lbl| {
                            text(lbl)
                                .text_size(px(theme::font_hint()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || review_tone.color())
                        }))
                        .child(diff_stat_badge(pr.additions, pr.deletions))
                        .children((pr.comments_count > 0).then(|| {
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .child(
                                    svg(icon!("message-square"))
                                        .size(px(11.0))
                                        .text_color(theme::text_muted),
                                )
                                .child(
                                    text(pr.comments_count.to_string())
                                        .text_size(px(theme::font_hint()))
                                        .text_color(theme::text_muted),
                                )
                        })),
                ),
        )
}

fn issue_row_card(issue: ForgeIssueRowView, on_open: Rc<dyn Fn(u64)>) -> impl IntoElement {
    let number = issue.number;
    let state_tone = issue.state_tone;
    let visible_labels: Vec<String> = issue.labels.into_iter().take(3).collect();
    let has_labels = !visible_labels.is_empty();

    button()
        .on_press(move || on_open(number))
        .w_full()
        .min_h(px(theme::TOUCH_TARGET))
        .p(px(theme::SPACING_MD))
        .rounded(px(theme::RADIUS_GROUP))
        .bg(theme::block_surface)
        .border_1()
        .border_color(theme::hairline)
        .flex_col()
        .gap(px(6.0))
        .active(|style| style.bg(theme::row_pressed_bg()))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            view()
                                .size(px(8.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(move || state_tone.color()),
                        )
                        .child(
                            text(format!("#{number}"))
                                .text_size(px(theme::font_hint()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text_muted),
                        )
                        .child(tone_pill(issue.state_label, state_tone)),
                )
                .children((!issue.updated_at.is_empty()).then(|| {
                    text(issue.updated_at)
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_muted)
                })),
        )
        .child(
            text(issue.title)
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::MEDIUM)
                .line_height(theme::line_height_for(theme::font_detail()))
                .text_color(theme::foreground),
        )
        .child(when(move || has_labels, {
            let visible_labels = visible_labels.clone();
            move || label_chip_row(visible_labels.clone())
        }))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACING_SM))
                .child(
                    text(issue.author)
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_muted),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .children((issue.linked_session_count > 0).then(|| {
                            text(copy::fill(
                                "{count} sessions",
                                "{count} 个会话",
                                "{count} 個工作階段",
                                &[("count", issue.linked_session_count.to_string())],
                            ))
                            .text_size(px(theme::font_hint()))
                            .text_color(theme::accent_blue)
                        }))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .child(
                                    svg(icon!("message-square"))
                                        .size(px(11.0))
                                        .text_color(theme::text_muted),
                                )
                                .child(
                                    text(issue.comments_count.to_string())
                                        .text_size(px(theme::font_hint()))
                                        .text_color(theme::text_muted),
                                ),
                        ),
                ),
        )
}

fn ci_row_card(run: ForgeCiRowView, on_load_log: LoadFailedLogCallback) -> impl IntoElement {
    let tone = run.tone;
    let run_id = run.run_id;
    let failing = run.is_failing;
    let show_display_title =
        !run.display_title.trim().is_empty() && run.display_title != run.workflow_name;
    let log_title = run.workflow_name.clone();
    let mut meta_parts = Vec::new();
    if !run.head_branch.is_empty() {
        meta_parts.push(run.head_branch);
    }
    if !run.event.is_empty() {
        meta_parts.push(run.event);
    }
    if !run.updated_at.is_empty() {
        meta_parts.push(run.updated_at);
    }
    let meta = meta_parts.join(" · ");

    surface::card()
        .p(px(theme::SPACING_MD))
        .gap(px(6.0))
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
                    text(run.workflow_name)
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(tone_pill(run.status_label, tone)),
        )
        .children(show_display_title.then(|| {
            text(run.display_title)
                .truncate()
                .text_size(px(theme::font_caption()))
                .text_color(theme::text_secondary)
        }))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme::SPACING_SM))
                .child(
                    text(meta)
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_muted),
                )
                .child(when(
                    move || failing,
                    move || {
                        let on_load_log = on_load_log.clone();
                        let title = log_title.clone();
                        button()
                            .on_press(move || on_load_log(run_id, title.clone()))
                            .h(px(28.0))
                            .px(px(theme::SPACING_SM))
                            .rounded(px(theme::RADIUS_CONTROL))
                            .bg(move || theme::tint(theme::accent_red()))
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .active(|style| style.opacity(0.7))
                            .child(
                                svg(icon!("file-text"))
                                    .size(px(12.0))
                                    .text_color(theme::accent_red),
                            )
                            .child(
                                text(copy::text("Logs", "日志", "日誌"))
                                    .text_size(px(theme::font_hint()))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::accent_red),
                            )
                    },
                )),
        )
}

fn comment_card(comment: ForgeCommentRowView) -> impl IntoElement {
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
                    text(comment.author)
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground),
                )
                .child(
                    text(comment.created_at)
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_muted),
                ),
        )
        .child(markdown_block(comment.body, None))
}

fn review_thread_card(thread: ForgeReviewThreadView) -> impl IntoElement {
    let location = match thread.line {
        Some(line) => format!("{}:{line}", thread.path),
        None => thread.path.clone(),
    };
    let status_label = if thread.is_resolved {
        copy::text("Resolved", "已解决", "已解決")
    } else {
        copy::text("Open", "待解决", "待解決")
    };
    let status_tone = if thread.is_resolved {
        ForgeTone::Success
    } else {
        ForgeTone::Warning
    };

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
                        .font_family(theme::TERMINAL_FONT_FAMILY)
                        .text_size(px(theme::font_hint()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(tone_pill(status_label.to_string(), status_tone)),
        )
        .children(thread.comments.into_iter().map(|comment| {
            view()
                .flex_col()
                .gap(px(theme::SPACING_XS))
                .pt(px(theme::SPACING_SM))
                .border_t_1()
                .border_color(theme::hairline)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            text(comment.author)
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_hint()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text_secondary),
                        )
                        .child(
                            text(comment.created_at)
                                .text_size(px(theme::font_hint()))
                                .text_color(theme::text_muted),
                        ),
                )
                .child(markdown_block(comment.body, None))
        }))
}

fn sub_tab_segment(
    label: String,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .accessibility_label(label.clone())
        .on_press(on_press)
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .px(px(6.0))
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(px(theme::RADIUS_CHIP - 3.0))
        .style_when(selected, |style| style.bg(theme::raised()).shadow_xs())
        .active(|style| style.opacity(0.7))
        .child(
            text(label)
                .truncate()
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if selected() {
                        theme::foreground()
                    } else {
                        theme::text_muted()
                    }
                }),
        )
}

fn tone_pill(label: String, tone: ForgeTone) -> impl IntoElement {
    view()
        .h(px(20.0))
        .px(px(7.0))
        .flex_shrink_0()
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(move || theme::tint(tone.color()))
        .child(
            text(label)
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || tone.color()),
        )
}

fn diff_stat_badge(additions: u32, deletions: u32) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(4.0))
        .child(
            text(format!("+{additions}"))
                .font_family(theme::TERMINAL_FONT_FAMILY)
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::accent_success),
        )
        .child(
            text(format!("-{deletions}"))
                .font_family(theme::TERMINAL_FONT_FAMILY)
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::accent_red),
        )
}

fn label_chip_row(labels: Vec<String>) -> impl IntoElement {
    view()
        .flex_row()
        .flex_wrap()
        .gap(px(4.0))
        .children(labels.into_iter().map(|lbl| {
            view()
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .child(
                    text(lbl)
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_secondary),
                )
        }))
}

/// Renders Markdown natively with autolink + CJK emphasis preprocessing, link
/// opening, and text-selection protection so dragging handles does not fight
/// pager swipes.
fn markdown_block(content: String, empty_fallback: Option<&'static str>) -> AnyElement {
    if content.trim().is_empty() {
        return match empty_fallback {
            Some(fallback) => text(fallback)
                .text_size(px(theme::font_caption()))
                .text_color(theme::text_muted)
                .into_element(),
            None => view().into_element(),
        };
    }

    markdown::static_block(content, theme::font_detail(), theme::foreground).into_element()
}

fn open_external_url(url: String) {
    if url.trim().is_empty() {
        return;
    }
    Owner::detached().run(move || {
        drop(spawn(async move {
            let _ = nsh_core::element::open_url(url).await;
        }));
    });
}

fn empty_list_state(
    busy: Signal<bool>,
    icon: nsh_core::element::ImageSrc,
    label: &'static str,
) -> impl IntoElement {
    surface::card()
        .w_full()
        .py(px(theme::SPACING_XL))
        .px(px(theme::SPACING_LG))
        .items_center()
        .justify_center()
        .gap(px(theme::SPACING_SM))
        .child(
            view()
                .size(px(40.0))
                .rounded(px(theme::RADIUS_CHIP))
                .bg(theme::fill)
                .items_center()
                .justify_center()
                .child(svg(icon).size(px(18.0)).text_color(theme::text_muted)),
        )
        .child(
            text(move || {
                if busy.get() {
                    copy::text("Loading…", "加载中…", "載入中…").into()
                } else {
                    SharedString::from(label)
                }
            })
            .text_center()
            .text_size(px(theme::font_caption()))
            .text_color(theme::text_muted),
        )
}

#[cfg(test)]
mod tests {
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;

    use super::*;

    #[test]
    fn mobile_repo_hub_has_only_four_tabs() {
        assert_eq!(
            ForgeTabView::ALL,
            [
                ForgeTabView::Issues,
                ForgeTabView::PullRequests,
                ForgeTabView::CiRuns,
                ForgeTabView::Automation,
            ]
        );

        let previous = copy::preference();
        copy::set_preference(copy::LanguagePreference::English);
        assert_eq!(ForgeTabView::Issues.label(), "Issues");
        assert_eq!(ForgeTabView::PullRequests.label(), "PR");
        assert_eq!(ForgeTabView::CiRuns.label(), "Actions");
        assert_eq!(ForgeTabView::Automation.label(), "Automation");

        copy::set_preference(copy::LanguagePreference::SimplifiedChinese);
        assert_eq!(ForgeTabView::Issues.label(), "Issues");
        assert_eq!(ForgeTabView::PullRequests.label(), "PR");
        assert_eq!(ForgeTabView::CiRuns.label(), "Actions");
        assert_eq!(ForgeTabView::Automation.label(), "自动化");

        copy::set_preference(copy::LanguagePreference::French);
        assert_eq!(ForgeTabView::Issues.label(), "Issues");
        assert_eq!(ForgeTabView::PullRequests.label(), "PR");
        assert_eq!(ForgeTabView::CiRuns.label(), "Actions");
        assert_eq!(ForgeTabView::Automation.label(), "Automatisation");
        copy::set_preference(previous);
    }

    #[test]
    fn ci_status_filter_matches_expected_runs() {
        let make = |failing, pending, passing| ForgeCiRowView {
            run_id: 1,
            workflow_name: "CI".to_string(),
            display_title: "build".to_string(),
            head_branch: "main".to_string(),
            event: "push".to_string(),
            status_label: "status".to_string(),
            tone: ForgeTone::Neutral,
            updated_at: String::new(),
            html_url: String::new(),
            is_failing: failing,
            is_pending: pending,
            is_passing: passing,
        };
        let failing = make(true, false, false);
        let pending = make(false, true, false);
        let passing = make(false, false, true);

        assert!(CiStatusFilter::All.matches(&failing));
        assert!(CiStatusFilter::All.matches(&pending));
        assert!(CiStatusFilter::All.matches(&passing));
        assert!(CiStatusFilter::Failing.matches(&failing));
        assert!(!CiStatusFilter::Failing.matches(&passing));
        assert!(CiStatusFilter::Pending.matches(&pending));
        assert!(CiStatusFilter::Passing.matches(&passing));
    }

    #[test]
    fn parse_pr_patch_lines_extracts_hunks_and_line_numbers() {
        let patch = "@@ -10,2 +10,3 @@\n context\n-old\n+new\n+added";
        let lines = parse_pr_patch_lines(patch);
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0].kind, git_diff::DiffLineKind::Hunk);
        assert_eq!(lines[1].kind, git_diff::DiffLineKind::Context);
        assert_eq!(lines[1].old_line, Some(10));
        assert_eq!(lines[2].kind, git_diff::DiffLineKind::Removed);
        assert_eq!(lines[3].kind, git_diff::DiffLineKind::Added);
        assert_eq!(lines[4].new_line, Some(12));
    }

    #[component]
    fn RepoHubTestHarness() -> impl IntoElement {
        let mut host = ForgeHost::empty();
        host.feature_enabled.set(true);
        host.open.set(true);
        host.repo_label.set(Some("vibex-ai/vibex".into()));
        host.active_workspace_id.set(Some("ws-1".to_string()));
        host.workspaces.set(vec![
            ForgeWorkspaceOptionView {
                id: "ws-1".to_string(),
                label: "vibex".to_string(),
                detail: "main".to_string(),
            },
            ForgeWorkspaceOptionView {
                id: "ws-2".to_string(),
                label: "vibex-docs".to_string(),
                detail: "docs".to_string(),
            },
            ForgeWorkspaceOptionView {
                id: "ws-3".to_string(),
                label: "vibex-relay".to_string(),
                detail: "dev".to_string(),
            },
            ForgeWorkspaceOptionView {
                id: "ws-4".to_string(),
                label: "vibex-cli".to_string(),
                detail: "feat".to_string(),
            },
        ]);
        host.prs.set(vec![ForgePrRowView {
            number: 42,
            title: "Read-only mobile Repo Hub".to_string(),
            author: "alice".to_string(),
            head_branch: "feat/mobile-forge".to_string(),
            base_branch: "main".to_string(),
            state_label: "Open".to_string(),
            state_tone: ForgeTone::Success,
            check_label: Some("Passing".to_string()),
            check_tone: ForgeTone::Success,
            review_label: Some("Approved".to_string()),
            review_tone: ForgeTone::Success,
            additions: 120,
            deletions: 35,
            comments_count: 1,
            updated_at: "2026-12-21 16:00".to_string(),
            is_draft: false,
            head_sha: "abc1234def".to_string(),
        }]);
        host.ci_runs.set(vec![ForgeCiRowView {
            run_id: 901,
            workflow_name: "Rust CI".to_string(),
            display_title: "Fix mobile forge".to_string(),
            head_branch: "main".to_string(),
            event: "push".to_string(),
            status_label: "Failing".to_string(),
            tone: ForgeTone::Danger,
            updated_at: "2026-12-21 16:00".to_string(),
            html_url: "https://example.com/runs/901".to_string(),
            is_failing: true,
            is_pending: false,
            is_passing: false,
        }]);
        host.steward.set(ForgeStewardStateView {
            revision: 1,
            bound: true,
            enabled: true,
            bot_id: Some("bot-1".to_string()),
            bot_name: Some("Repo Steward".to_string()),
            status_label: "Active".to_string(),
            status_tone: ForgeTone::Success,
            capsule_metric: "3 runs today".to_string(),
            worker_occupancy_label: "1 / 2".to_string(),
            budget_label: "$0.12 / $10.00".to_string(),
            budget_ratio_pct: Some(1),
            bots: vec![ForgeStewardBotOptionView {
                id: "bot-1".to_string(),
                name: "Repo Steward".to_string(),
                avatar_svg: None,
                paused: false,
                is_steward_template: true,
            }],
            ..ForgeStewardStateView::default()
        });
        host.render_avatar = Some(Rc::new(move |_bot_id: &str, size_px: f32, _interactive| {
            let tid = if (size_px - 36.0).abs() < 0.5 {
                "steward-3d-avatar-hero"
            } else if (size_px - theme::TILE_SIZE).abs() < 0.5 {
                "steward-3d-avatar-row"
            } else {
                "steward-3d-avatar-chip"
            };
            view().test_id(tid).size(px(size_px)).into_element()
        }));

        let active_tab = host.active_tab;
        let active_workspace = host.active_workspace_id;
        let failed_log = host.failed_log;
        let detail = host.detail;
        host.on_select_tab = Rc::new(move |tab| active_tab.set(tab));
        host.on_select_workspace = Rc::new(move |ws_id| active_workspace.set(Some(ws_id)));
        host.on_open_pr = Rc::new(move |number| {
            detail.set(ForgeDetailKind::Pr(Box::new(ForgePrDetailView {
                number,
                title: "Read-only mobile Repo Hub".to_string(),
                author: "alice".to_string(),
                body: "## Summary\n\nSupports **Markdown** and `inline code`.".to_string(),
                state_label: "Open".to_string(),
                state_tone: ForgeTone::Success,
                check_label: Some("Passing".to_string()),
                check_tone: ForgeTone::Success,
                review_label: Some("Approved".to_string()),
                review_tone: ForgeTone::Success,
                head_branch: "feat/mobile-forge".to_string(),
                base_branch: "main".to_string(),
                head_sha: "abc1234def".to_string(),
                additions: 120,
                deletions: 35,
                changed_files: 2,
                updated_at: "2026-12-21 16:00".to_string(),
                html_url: "https://example.com/pull/42".to_string(),
                labels: vec!["mobile".to_string()],
                checks: Vec::new(),
                comments: vec![ForgeCommentRowView {
                    id: "c1".to_string(),
                    author: "bob".to_string(),
                    body: "Looks **great**!".to_string(),
                    created_at: "2026-12-21 16:05".to_string(),
                }],
                review_threads: Vec::new(),
                files: Vec::new(),
                linked_session_ids: Vec::new(),
            })));
        });
        host.on_back_detail = Rc::new(move || detail.set(ForgeDetailKind::None));
        host.on_load_failed_log = Rc::new(move |run_id, title| {
            failed_log.set(Some(ForgeFailedLogView {
                run_id,
                title,
                loading: false,
                content: Some("error[E0425]: sample failure tail".to_string()),
                error: None,
            }));
        });
        host.on_close_failed_log = Rc::new(move || failed_log.set(None));

        view().size_full().child(repo_hub_page(host))
    }

    #[test]
    fn repo_hub_modals_open_and_close_cleanly() {
        let config = EngineConfig::new(Root::of::<RepoHubTestHarness>());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("id:repo-hub-tab-strip").unwrap();

        // Only the 4 tabs exist; no Releases, Create, or More buttons.
        app.wait_for("role:button[PR]").unwrap();
        app.wait_for("role:button[Issues]").unwrap();
        app.wait_for("role:button[Actions]").unwrap();
        app.wait_for("role:button[Automation]").unwrap();
        assert!(
            app.screen()
                .layout("role:button[Create]")
                .unwrap()
                .is_none()
        );
        assert!(app.screen().layout("role:button[More]").unwrap().is_none());
        assert!(
            app.screen()
                .layout("role:button[Releases]")
                .unwrap()
                .is_none()
        );

        // 1. Workspace switcher bottom sheet opens even with 4 workspaces and closes cleanly.
        app.press("id:repo-hub-workspace-trigger").unwrap();
        app.wait_for("id:repo-hub-workspace-sheet").unwrap();
        app.press("role:button[Close]").unwrap();
        assert!(
            app.screen()
                .layout("id:repo-hub-workspace-sheet")
                .unwrap()
                .is_none(),
            "workspace sheet must dismiss when Close is pressed"
        );

        // 2. PR detail renders Markdown read-only (no Merge/Review/Send actions) and backs out.
        app.press("text:Read-only mobile Repo Hub").unwrap();
        app.wait_for("id:repo-hub-pr-detail").unwrap();
        app.wait_for("text:Summary").unwrap();
        assert!(app.screen().layout("role:button[Merge]").unwrap().is_none());
        assert!(
            app.screen()
                .layout("role:button[Review]")
                .unwrap()
                .is_none()
        );
        assert!(app.screen().layout("role:button[Send]").unwrap().is_none());
        app.press("role:button[Back]").unwrap();
        app.wait_for("id:repo-hub-tab-strip").unwrap();

        // 3. Actions tab failed log sheet opens and closes cleanly.
        app.press("role:button[Actions]").unwrap();
        app.wait_for("text:Logs").unwrap();
        app.press("text:Logs").unwrap();
        app.wait_for("id:repo-hub-failed-log-sheet").unwrap();
        app.wait_for("text:error[E0425]: sample failure tail")
            .unwrap();
        app.press("role:button[Close]").unwrap();
        assert!(
            app.screen()
                .layout("id:repo-hub-failed-log-sheet")
                .unwrap()
                .is_none(),
            "failed log sheet must dismiss when Close is pressed"
        );

        // 4. Automation tab renders 3D Steward Bot avatars and Steward manage sheet closes cleanly.
        app.press("role:button[Automation]").unwrap();
        app.wait_for("id:steward-manage-trigger").unwrap();
        app.wait_for("id:steward-3d-avatar-hero").unwrap();
        app.press("id:steward-manage-trigger").unwrap();
        app.wait_for("id:repo-hub-steward-manage-sheet").unwrap();
        app.wait_for("id:steward-3d-avatar-row").unwrap();
        app.press("role:button[Close]").unwrap();
        assert!(
            app.screen()
                .layout("id:repo-hub-steward-manage-sheet")
                .unwrap()
                .is_none(),
            "steward manage sheet must dismiss when Close is pressed"
        );
    }
}
