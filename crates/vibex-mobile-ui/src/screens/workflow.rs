//! Native mobile Workflows (`工作流`) screen.
//!
//! Compact, phone-adapted counterpart to desktop `WorkflowFlowchartView`:
//! - Switch between saved workflows or create one from a built-in template.
//! - Pass a runtime task goal (`{{task}}`) and start, stop, resume, or retry a
//!   failed workflow run from the phone.
//! - Prominent inline **Approval Gate** card when a workflow pauses for human
//!   review: approve to continue or deny with revision feedback right away.
//! - Live step timeline showing agent/check badges, attempt counters, output
//!   summaries, errors, and one-tap jump into any step's Agent session.

use std::rc::Rc;

use nsh_base::{button, input};
use nsh_core::prelude::*;

use crate::{copy, layout, theme, ui::surface};

/// Semantic tone for workflow badges and step cards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkflowTone {
    #[default]
    Neutral,
    Success,
    Warning,
    Danger,
    Accent,
}

impl WorkflowTone {
    fn color(self) -> Hsla {
        match self {
            Self::Neutral => theme::text_muted(),
            Self::Success => theme::accent_success(),
            Self::Warning => theme::accent_yellow(),
            Self::Danger => theme::accent_red(),
            Self::Accent => theme::accent_blue(),
        }
    }

    fn tint(self) -> Hsla {
        self.color().opacity(0.14)
    }
}

/// One saved workflow entry in the mobile selector strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowItemView {
    pub id: String,
    pub title: String,
    pub step_count: usize,
    pub running: bool,
    pub waiting_approval: bool,
    pub has_schedule: bool,
}

/// One historical or active run of the selected workflow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowRunItemView {
    pub id: String,
    pub status_label: String,
    pub status_tone: WorkflowTone,
    pub input_preview: Option<String>,
    pub error_message: Option<String>,
    pub time_label: String,
    pub is_selected: bool,
    pub can_retry: bool,
}

/// One ordered step rendered in the mobile workflow timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowStepItemView {
    pub node_id: String,
    pub index: usize,
    pub title: String,
    pub kind_label: String,
    pub agent_label: String,
    pub status_label: String,
    pub status_tone: WorkflowTone,
    pub attempt: u32,
    pub body_preview: String,
    pub output_summary: Option<String>,
    pub error_message: Option<String>,
    pub session_id: Option<String>,
    pub waiting_permission_id: Option<String>,
    pub waiting_details: Option<String>,
}

type Action = Rc<dyn Fn()>;
type IdAction = Rc<dyn Fn(String)>;
type DecideApprovalAction = Rc<dyn Fn(String, String, bool, String)>;

/// Reactive state and callbacks for the mobile Workflows page.
#[derive(Clone)]
pub struct WorkflowHost {
    pub feature_enabled: Signal<bool>,
    pub open: Signal<bool>,
    pub loading: Signal<bool>,
    pub mutating: Signal<bool>,
    pub error: Signal<Option<SharedString>>,
    pub notice: Signal<Option<SharedString>>,
    pub runtime_label: Signal<Option<SharedString>>,
    pub attention_count: Signal<usize>,
    pub graphs: Signal<Vec<WorkflowItemView>>,
    pub selected_graph_id: Signal<Option<String>>,
    pub selected_graph_title: Signal<Option<SharedString>>,
    pub selected_graph_workspace: Signal<Option<SharedString>>,
    pub active_run_running: Signal<bool>,
    pub active_run_waiting: Signal<bool>,
    pub active_run_failed_id: Signal<Option<String>>,
    pub runs: Signal<Vec<WorkflowRunItemView>>,
    pub steps: Signal<Vec<WorkflowStepItemView>>,
    pub on_open: Action,
    pub on_close: Action,
    pub on_refresh: Action,
    pub on_clear_error: Action,
    pub on_clear_notice: Action,
    pub on_select_graph: IdAction,
    pub on_select_run: IdAction,
    pub on_start_run: IdAction,
    pub on_retry_run: IdAction,
    pub on_cancel_run: Action,
    pub on_resume_run: IdAction,
    pub on_decide_approval: DecideApprovalAction,
    pub on_open_step_session: IdAction,
    pub on_create_template: IdAction,
}

impl WorkflowHost {
    /// Inert placeholder host used by headless fixture tests.
    pub fn empty() -> Self {
        let noop: Action = Rc::new(|| {});
        let noop_id: IdAction = Rc::new(|_| {});
        Self {
            feature_enabled: signal(false),
            open: signal(false),
            loading: signal(false),
            mutating: signal(false),
            error: signal(None),
            notice: signal(None),
            runtime_label: signal(None),
            attention_count: signal(0),
            graphs: signal(Vec::new()),
            selected_graph_id: signal(None),
            selected_graph_title: signal(None),
            selected_graph_workspace: signal(None),
            active_run_running: signal(false),
            active_run_waiting: signal(false),
            active_run_failed_id: signal(None),
            runs: signal(Vec::new()),
            steps: signal(Vec::new()),
            on_open: noop.clone(),
            on_close: noop.clone(),
            on_refresh: noop.clone(),
            on_clear_error: noop.clone(),
            on_clear_notice: noop.clone(),
            on_select_graph: noop_id.clone(),
            on_select_run: noop_id.clone(),
            on_start_run: noop_id.clone(),
            on_retry_run: noop_id.clone(),
            on_cancel_run: noop,
            on_resume_run: noop_id.clone(),
            on_decide_approval: Rc::new(|_, _, _, _| {}),
            on_open_step_session: noop_id.clone(),
            on_create_template: noop_id,
        }
    }
}

fn tonal_card() -> View {
    view()
        .w_full()
        .flex_col()
        .rounded(px(theme::RADIUS_CARD))
        .bg(theme::block_surface)
        .p(px(theme::SPACING_MD))
        .gap(px(theme::SPACING_SM))
}

fn pill_badge(label: impl IntoReactive<SharedString>, tone: WorkflowTone) -> impl IntoElement {
    view()
        .px(px(8.0))
        .py(px(3.0))
        .rounded_full()
        .bg(move || tone.tint())
        .child(
            text(label)
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || tone.color()),
        )
}

/// Full-height native mobile Workflows page mounted in `ShellPage::Home`.
pub fn workflow_page(host: WorkflowHost) -> impl IntoElement {
    let loading = host.loading;
    let mutating = host.mutating;
    let error = host.error;
    let notice = host.notice;
    let runtime_label = host.runtime_label;
    let graphs = host.graphs;
    let selected_graph_id = host.selected_graph_id;
    let selected_graph_title = host.selected_graph_title;
    let selected_graph_workspace = host.selected_graph_workspace;
    let active_run_running = host.active_run_running;
    let active_run_waiting = host.active_run_waiting;
    let active_run_failed_id = host.active_run_failed_id;
    let runs = host.runs;
    let steps = host.steps;

    let run_input = signal(String::new());
    let approval_note = signal(String::new());

    let on_close = host.on_close.clone();
    let on_refresh = host.on_refresh.clone();
    let on_clear_error = host.on_clear_error.clone();
    let on_clear_notice = host.on_clear_notice.clone();
    let on_select_graph = host.on_select_graph.clone();
    let on_select_run = host.on_select_run.clone();
    let on_start_run = host.on_start_run.clone();
    let on_retry_run = host.on_retry_run.clone();
    let on_cancel_run = host.on_cancel_run.clone();
    let on_resume_run = host.on_resume_run.clone();
    let on_decide_approval = host.on_decide_approval.clone();
    let on_open_step_session = host.on_open_step_session.clone();
    let on_create_template = host.on_create_template.clone();

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .bg(theme::block_page)
        .pt_safe_area()
        .px_safe_area()
        .pb_keyboard_plus(px(theme::SPACING_SM))
        .test_id("workflow-page")
        // Header: Back + Title + Refresh
        .child(
            view()
                .flex_shrink_0()
                .min_h(px(theme::HEADER_HEIGHT))
                .px(px(theme::SPACING_MD))
                .py(px(theme::SPACING_SM))
                .flex_row()
                .items_center()
                .gap(px(theme::SPACING_SM))
                .child(
                    surface::round_button(
                        icon!("chevron-left"),
                        copy::text("Back", "返回", "返回"),
                        move || {
                            dismiss_keyboard();
                            on_close();
                        },
                    )
                    .test_id("workflow-back-button"),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .child(
                            text(copy::text("Workflows", "工作流", "工作流"))
                                .text_size(px(theme::font_heading()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        )
                        .child(when(
                            move || runtime_label.with(Option::is_some),
                            move || {
                                text(move || runtime_label.get().unwrap_or_default())
                                    .truncate()
                                    .text_size(px(theme::font_hint()))
                                    .text_color(theme::text_muted)
                            },
                        )),
                )
                .child(
                    surface::round_button(
                        icon!("refresh"),
                        copy::text("Refresh", "刷新", "重新整理"),
                        move || on_refresh(),
                    )
                    .disabled(move || loading.get())
                    .test_id("workflow-refresh-button"),
                ),
        )
        // Scrollable body
        .child(
            scroll().flex_1().min_h(px(0.0)).child(
                view()
                    .w_full()
                    .flex_col()
                    .px(px(theme::SPACING_MD))
                    .pb_safe_area_plus(px(theme::SPACING_XL))
                    .child(
                        layout::centered_column(layout::WIDE_CONTENT_MAX_WIDTH)
                            .gap(px(12.0))
                            // Error banner
                            .child(when(move || error.with(Option::is_some), {
                                let on_clear_error = on_clear_error.clone();
                                move || {
                                    let on_clear_error = on_clear_error.clone();
                                    view()
                                        .w_full()
                                        .rounded(px(theme::RADIUS_CARD))
                                        .bg(move || WorkflowTone::Danger.tint())
                                        .px(px(theme::SPACING_MD))
                                        .py(px(theme::SPACING_SM))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme::SPACING_SM))
                                        .child(
                                            text(move || error.get().unwrap_or_default())
                                                .flex_1()
                                                .text_size(px(theme::font_caption()))
                                                .text_color(theme::accent_red),
                                        )
                                        .child(surface::ghost_button(
                                            icon!("x"),
                                            copy::text("Dismiss", "关闭", "關閉"),
                                            move || on_clear_error(),
                                        ))
                                }
                            }))
                            // Notice banner
                            .child(when(move || notice.with(Option::is_some), {
                                let on_clear_notice = on_clear_notice.clone();
                                move || {
                                    let on_clear_notice = on_clear_notice.clone();
                                    view()
                                        .w_full()
                                        .rounded(px(theme::RADIUS_CARD))
                                        .bg(move || WorkflowTone::Accent.tint())
                                        .px(px(theme::SPACING_MD))
                                        .py(px(theme::SPACING_SM))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(theme::SPACING_SM))
                                        .child(
                                            text(move || notice.get().unwrap_or_default())
                                                .flex_1()
                                                .text_size(px(theme::font_caption()))
                                                .text_color(theme::accent_blue),
                                        )
                                        .child(surface::ghost_button(
                                            icon!("x"),
                                            copy::text("Dismiss", "关闭", "關閉"),
                                            move || on_clear_notice(),
                                        ))
                                }
                            }))
                            // Main reactive content
                            .child(dynamic({
                                let on_select_graph = on_select_graph.clone();
                                let on_select_run = on_select_run.clone();
                                let on_start_run = on_start_run.clone();
                                let on_retry_run = on_retry_run.clone();
                                let on_cancel_run = on_cancel_run.clone();
                                let on_resume_run = on_resume_run.clone();
                                let on_decide_approval = on_decide_approval.clone();
                                let on_open_step_session = on_open_step_session.clone();
                                let on_create_template = on_create_template.clone();
                                move || {
                                    let graph_list = graphs.get();
                                    let is_loading = loading.get();
                                    let is_mutating = mutating.get();
                                    let active_id = selected_graph_id.get();

                                    if graph_list.is_empty() && is_loading {
                                        return tonal_card()
                                            .child(
                                                text(copy::text(
                                                    "Loading workflows…",
                                                    "正在加载工作流…",
                                                    "正在載入工作流…",
                                                ))
                                                .text_size(px(theme::font_detail()))
                                                .text_color(theme::text_muted),
                                            )
                                            .into_element();
                                    }

                                    if graph_list.is_empty() {
                                        return render_empty_templates(
                                            is_mutating,
                                            on_create_template.clone(),
                                        )
                                        .into_element();
                                    }

                                    let mut body = view().w_full().flex_col().gap(px(12.0));

                                    // 1. Workflow selector strip
                                    let mut pills = view()
                                        .w_full()
                                        .flex_row()
                                        .flex_wrap()
                                        .gap(px(6.0));
                                    for item in graph_list {
                                        let is_selected = active_id.as_deref() == Some(item.id.as_str());
                                        let item_id = item.id.clone();
                                        let select_cb = on_select_graph.clone();
                                        let badge = if item.waiting_approval {
                                            Some((copy::text("Approval", "待审批", "待審批"), WorkflowTone::Warning))
                                        } else if item.running {
                                            Some((copy::text("Running", "运行中", "執行中"), WorkflowTone::Accent))
                                        } else {
                                            None
                                        };
                                        let mut chip = button()
                                            .on_press(move || select_cb(item_id.clone()))
                                            .px(px(12.0))
                                            .py(px(8.0))
                                            .rounded(px(theme::RADIUS_CONTROL))
                                            .bg(move || {
                                                if is_selected {
                                                    theme::primary()
                                                } else {
                                                    theme::block_surface()
                                                }
                                            })
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .active(|s| s.opacity(0.75))
                                            .child(
                                                text(item.title.clone())
                                                    .text_size(px(theme::font_caption()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(move || {
                                                        if is_selected {
                                                            theme::primary_foreground()
                                                        } else {
                                                            theme::foreground()
                                                        }
                                                    }),
                                            );
                                        if let Some((status_txt, tone)) = badge {
                                            chip = chip.child(
                                                view()
                                                    .size(px(7.0))
                                                    .rounded_full()
                                                    .bg(move || tone.color()),
                                            );
                                            let _ = status_txt;
                                        }
                                        pills = pills.child(chip);
                                    }
                                    body = body.child(pills);

                                    // 2. Selected workflow launcher card
                                    let is_running = active_run_running.get();
                                    let is_waiting = active_run_waiting.get();
                                    let failed_run_id = active_run_failed_id.get();
                                    let title = selected_graph_title
                                        .get()
                                        .unwrap_or_else(|| SharedString::from("Workflow"));
                                    let workspace = selected_graph_workspace.get();

                                    let start_cb = on_start_run.clone();
                                    let cancel_cb = on_cancel_run.clone();
                                    let retry_cb = on_retry_run.clone();
                                    let resume_cb = on_resume_run.clone();

                                    let mut action_row = view()
                                        .w_full()
                                        .flex_row()
                                        .flex_wrap()
                                        .gap(px(theme::SPACING_SM));

                                    if is_running {
                                        action_row = action_row.child(
                                            button()
                                                .flex_1()
                                                .min_h(px(40.0))
                                                .px(px(14.0))
                                                .rounded(px(theme::RADIUS_CONTROL))
                                                .bg(move || WorkflowTone::Danger.tint())
                                                .items_center()
                                                .justify_center()
                                                .disabled(is_mutating)
                                                .active(|s| s.opacity(0.75))
                                                .on_press(move || cancel_cb())
                                                .child(
                                                    text(copy::text("Stop Run", "停止运行", "停止執行"))
                                                        .text_size(px(theme::font_detail()))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme::accent_red),
                                                ),
                                        );
                                    } else {
                                        action_row = action_row.child(
                                            button()
                                                .flex_1()
                                                .min_h(px(40.0))
                                                .px(px(14.0))
                                                .rounded(px(theme::RADIUS_CONTROL))
                                                .bg(theme::primary)
                                                .items_center()
                                                .justify_center()
                                                .disabled(is_mutating)
                                                .active(|s| s.opacity(0.8))
                                                .on_press(move || {
                                                    dismiss_keyboard();
                                                    let goal = run_input.get_untracked();
                                                    start_cb(goal);
                                                })
                                                .child(
                                                    text(copy::text("Run Workflow", "运行工作流", "執行工作流"))
                                                        .text_size(px(theme::font_detail()))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme::primary_foreground),
                                                ),
                                        );
                                    }

                                    if is_waiting {
                                        let resume_cb2 = resume_cb.clone();
                                        action_row = action_row.child(
                                            button()
                                                .min_h(px(40.0))
                                                .px(px(14.0))
                                                .rounded(px(theme::RADIUS_CONTROL))
                                                .bg(move || WorkflowTone::Warning.tint())
                                                .items_center()
                                                .justify_center()
                                                .disabled(is_mutating)
                                                .active(|s| s.opacity(0.75))
                                                .on_press(move || {
                                                    dismiss_keyboard();
                                                    resume_cb2(approval_note.get_untracked());
                                                })
                                                .child(
                                                    text(copy::text("Resume", "继续", "繼續"))
                                                        .text_size(px(theme::font_detail()))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme::accent_yellow),
                                                ),
                                        );
                                    }

                                    if let Some(fid) = failed_run_id
                                        && !is_running
                                        && !is_waiting
                                    {
                                        action_row = action_row.child(
                                            button()
                                                .min_h(px(40.0))
                                                .px(px(14.0))
                                                .rounded(px(theme::RADIUS_CONTROL))
                                                .bg(theme::fill)
                                                .items_center()
                                                .justify_center()
                                                .disabled(is_mutating)
                                                .active(|s| s.opacity(0.75))
                                                .on_press(move || retry_cb(fid.clone()))
                                                .child(
                                                    text(copy::text("Retry Failed", "断点重试", "斷點重試"))
                                                        .text_size(px(theme::font_detail()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme::foreground),
                                                ),
                                        );
                                    }

                                    let mut launcher = tonal_card().child(
                                        view()
                                            .w_full()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                text(title)
                                                    .text_size(px(theme::font_body()))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(theme::foreground),
                                            )
                                            .child(when(
                                                {
                                                    let ws = workspace.clone();
                                                    move || ws.is_some()
                                                },
                                                {
                                                    let ws = workspace.clone().unwrap_or_default();
                                                    move || {
                                                        text(ws.clone())
                                                            .truncate()
                                                            .text_size(px(theme::font_hint()))
                                                            .text_color(theme::text_muted)
                                                    }
                                                },
                                            )),
                                    );
                                    launcher = launcher
                                        .child(
                                            input()
                                                .test_id("workflow-task-input")
                                                .value(move || run_input.get())
                                                .on_change(move |v: &str| run_input.set(v.to_owned()))
                                                .placeholder(copy::text(
                                                    "Optional task goal for this run…",
                                                    "本次运行的任务目标（可选）…",
                                                    "本次執行的任務目標（可選）…",
                                                ))
                                                .placeholder_color(theme::muted_foreground)
                                                .caret_color(theme::primary)
                                                .w_full()
                                                .min_h(px(40.0))
                                                .px(px(theme::SPACING_MD))
                                                .py(px(theme::SPACING_SM))
                                                .rounded(px(theme::RADIUS_CONTROL))
                                                .bg(theme::fill)
                                                .text_size(px(theme::font_detail()))
                                                .text_color(theme::foreground),
                                        )
                                        .child(action_row);
                                    body = body.child(launcher);

                                    // 3. Prominent inline Approval Gate card (when any step waits for approval)
                                    let step_list = steps.get();
                                    if let Some(waiting_step) = step_list
                                        .iter()
                                        .find(|s| s.waiting_permission_id.is_some() && s.session_id.is_some())
                                        .cloned()
                                    {
                                        let perm_id = waiting_step.waiting_permission_id.clone().unwrap_or_default();
                                        let sess_id = waiting_step.session_id.clone().unwrap_or_default();
                                        let approve_cb = on_decide_approval.clone();
                                        let deny_cb = on_decide_approval.clone();
                                        let open_sess_cb = on_open_step_session.clone();
                                        let perm_id_approve = perm_id.clone();
                                        let sess_id_approve = sess_id.clone();
                                        let perm_id_deny = perm_id;
                                        let sess_id_deny = sess_id.clone();

                                        let approval_card = view()
                                            .w_full()
                                            .flex_col()
                                            .rounded(px(theme::RADIUS_CARD))
                                            .bg(move || WorkflowTone::Warning.tint())
                                            .p(px(theme::SPACING_MD))
                                            .gap(px(theme::SPACING_SM))
                                            .test_id("workflow-approval-card")
                                            .child(
                                                view()
                                                    .w_full()
                                                    .flex_row()
                                                    .items_center()
                                                    .justify_between()
                                                    .child(
                                                        text(copy::text(
                                                            "Approval Required",
                                                            "等待你把关审批",
                                                            "等待你把關審批",
                                                        ))
                                                        .text_size(px(theme::font_detail()))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme::accent_yellow),
                                                    )
                                                    .child(pill_badge(waiting_step.title.clone(), WorkflowTone::Warning)),
                                            )
                                            .child(
                                                text(
                                                    waiting_step
                                                        .waiting_details
                                                        .clone()
                                                        .unwrap_or_else(|| waiting_step.body_preview.clone()),
                                                )
                                                .text_size(px(theme::font_caption()))
                                                .text_color(theme::foreground),
                                            )
                                            .child(
                                                input()
                                                    .test_id("workflow-approval-note-input")
                                                    .value(move || approval_note.get())
                                                    .on_change(move |v: &str| approval_note.set(v.to_owned()))
                                                    .placeholder(copy::text(
                                                        "Optional approval note or revision feedback…",
                                                        "可选审批备注或打回修改意见…",
                                                        "可選審批備註或退回修改意見…",
                                                    ))
                                                    .placeholder_color(theme::muted_foreground)
                                                    .caret_color(theme::primary)
                                                    .w_full()
                                                    .min_h(px(38.0))
                                                    .px(px(theme::SPACING_MD))
                                                    .py(px(theme::SPACING_SM))
                                                    .rounded(px(theme::RADIUS_CONTROL))
                                                    .bg(theme::block_surface)
                                                    .text_size(px(theme::font_caption()))
                                                    .text_color(theme::foreground),
                                            )
                                            .child(
                                                view()
                                                    .w_full()
                                                    .flex_row()
                                                    .gap(px(theme::SPACING_SM))
                                                    .child(
                                                        button()
                                                            .flex_1()
                                                            .min_h(px(40.0))
                                                            .rounded(px(theme::RADIUS_CONTROL))
                                                            .bg(theme::accent_success)
                                                            .items_center()
                                                            .justify_center()
                                                            .disabled(is_mutating)
                                                            .active(|s| s.opacity(0.8))
                                                            .on_press(move || {
                                                                dismiss_keyboard();
                                                                let note = approval_note.get_untracked();
                                                                approval_note.set(String::new());
                                                                approve_cb(
                                                                    sess_id_approve.clone(),
                                                                    perm_id_approve.clone(),
                                                                    true,
                                                                    note,
                                                                );
                                                            })
                                                            .child(
                                                                text(copy::text(
                                                                    "Approve & Continue",
                                                                    "批准并继续",
                                                                    "核准並繼續",
                                                                ))
                                                                .text_size(px(theme::font_caption()))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(theme::primary_foreground),
                                                            ),
                                                    )
                                                    .child(
                                                        button()
                                                            .flex_1()
                                                            .min_h(px(40.0))
                                                            .rounded(px(theme::RADIUS_CONTROL))
                                                            .bg(move || WorkflowTone::Danger.tint())
                                                            .items_center()
                                                            .justify_center()
                                                            .disabled(is_mutating)
                                                            .active(|s| s.opacity(0.8))
                                                            .on_press(move || {
                                                                dismiss_keyboard();
                                                                let note = approval_note.get_untracked();
                                                                approval_note.set(String::new());
                                                                deny_cb(
                                                                    sess_id_deny.clone(),
                                                                    perm_id_deny.clone(),
                                                                    false,
                                                                    note,
                                                                );
                                                            })
                                                            .child(
                                                                text(copy::text(
                                                                    "Deny / Revise",
                                                                    "拒绝 / 打回",
                                                                    "拒絕 / 退回",
                                                                ))
                                                                .text_size(px(theme::font_caption()))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(theme::accent_red),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                button()
                                                    .w_full()
                                                    .min_h(px(34.0))
                                                    .rounded(px(theme::RADIUS_CONTROL))
                                                    .bg(theme::block_surface)
                                                    .items_center()
                                                    .justify_center()
                                                    .on_press(move || open_sess_cb(sess_id.clone()))
                                                    .child(
                                                        text(copy::text(
                                                            "Inspect Approval Session",
                                                            "查看审批会话",
                                                            "查看審批工作階段",
                                                        ))
                                                        .text_size(px(theme::font_hint()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme::foreground),
                                                    ),
                                            );
                                        body = body.child(approval_card);
                                    }

                                    // 4. Ordered step cards
                                    body = body.child(surface::group_label(copy::text(
                                        "Steps",
                                        "流程步骤",
                                        "流程步驟",
                                    )));
                                    for step in step_list {
                                        let open_cb = on_open_step_session.clone();
                                        let mut card = tonal_card().child(
                                            view()
                                                .w_full()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(6.0))
                                                .child(
                                                    view()
                                                        .flex_1()
                                                        .min_w(px(0.0))
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(8.0))
                                                        .child(
                                                            view()
                                                                .size(px(22.0))
                                                                .rounded_full()
                                                                .bg(theme::fill)
                                                                .items_center()
                                                                .justify_center()
                                                                .child(
                                                                    text(step.index.to_string())
                                                                        .text_size(px(theme::font_hint()))
                                                                        .font_weight(FontWeight::SEMIBOLD)
                                                                        .text_color(theme::text_secondary),
                                                                ),
                                                        )
                                                        .child(
                                                            text(step.title.clone())
                                                                .flex_1()
                                                                .truncate()
                                                                .text_size(px(theme::font_detail()))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(theme::foreground),
                                                        ),
                                                )
                                                .child(pill_badge(
                                                    step.status_label.clone(),
                                                    step.status_tone,
                                                )),
                                        );

                                        let meta = if step.attempt > 1 {
                                            format!(
                                                "{} · {} · #{}",
                                                step.kind_label, step.agent_label, step.attempt
                                            )
                                        } else {
                                            format!("{} · {}", step.kind_label, step.agent_label)
                                        };
                                        card = card.child(
                                            text(meta)
                                                .text_size(px(theme::font_hint()))
                                                .text_color(theme::text_muted),
                                        );

                                        if !step.body_preview.is_empty() {
                                            card = card.child(
                                                text(step.body_preview.clone())
                                                    .text_size(px(theme::font_caption()))
                                                    .text_color(theme::text_secondary),
                                            );
                                        }
                                        if let Some(summary) = step.output_summary.clone() {
                                            card = card.child(
                                                view()
                                                    .w_full()
                                                    .rounded(px(theme::RADIUS_CONTROL))
                                                    .bg(theme::fill)
                                                    .p(px(theme::SPACING_SM))
                                                    .child(
                                                        text(summary)
                                                            .text_size(px(theme::font_hint()))
                                                            .text_color(theme::foreground),
                                                    ),
                                            );
                                        }
                                        if let Some(err) = step.error_message.clone() {
                                            card = card.child(
                                                view()
                                                    .w_full()
                                                    .rounded(px(theme::RADIUS_CONTROL))
                                                    .bg(move || WorkflowTone::Danger.tint())
                                                    .p(px(theme::SPACING_SM))
                                                    .child(
                                                        text(err)
                                                            .text_size(px(theme::font_hint()))
                                                            .text_color(theme::accent_red),
                                                    ),
                                            );
                                        }
                                        if let Some(sid) = step.session_id.clone() {
                                            card = card.child(
                                                button()
                                                    .w_full()
                                                    .min_h(px(34.0))
                                                    .rounded(px(theme::RADIUS_CONTROL))
                                                    .bg(theme::fill)
                                                    .items_center()
                                                    .justify_center()
                                                    .active(|s| s.opacity(0.75))
                                                    .on_press(move || open_cb(sid.clone()))
                                                    .child(
                                                        text(copy::text(
                                                            "Open Step Session",
                                                            "查看该步会话",
                                                            "查看該步工作階段",
                                                        ))
                                                        .text_size(px(theme::font_hint()))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(theme::foreground),
                                                    ),
                                            );
                                        }
                                        body = body.child(card);
                                    }

                                    // 5. Run history list
                                    let run_list = runs.get();
                                    if !run_list.is_empty() {
                                        body = body.child(surface::group_label(copy::text(
                                            "Run History",
                                            "历史运行记录",
                                            "歷史執行紀錄",
                                        )));
                                        let mut hist_card = tonal_card();
                                        for run in run_list.into_iter().take(10) {
                                            let run_id = run.id.clone();
                                            let select_run_cb = on_select_run.clone();
                                            let is_sel = run.is_selected;
                                            let row = button()
                                                .w_full()
                                                .px(px(10.0))
                                                .py(px(8.0))
                                                .rounded(px(theme::RADIUS_CONTROL))
                                                .bg(move || {
                                                    if is_sel {
                                                        theme::fill_strong()
                                                    } else {
                                                        theme::fill()
                                                    }
                                                })
                                                .flex_col()
                                                .gap(px(4.0))
                                                .active(|s| s.opacity(0.75))
                                                .on_press(move || select_run_cb(run_id.clone()))
                                                .child(
                                                    view()
                                                        .w_full()
                                                        .flex_row()
                                                        .items_center()
                                                        .justify_between()
                                                        .child(pill_badge(
                                                            run.status_label.clone(),
                                                            run.status_tone,
                                                        ))
                                                        .child(
                                                            text(run.time_label.clone())
                                                                .text_size(px(theme::font_hint()))
                                                                .text_color(theme::text_muted),
                                                        ),
                                                );
                                            let row = if let Some(goal) = run.input_preview {
                                                row.child(
                                                    text(goal)
                                                        .truncate()
                                                        .text_size(px(theme::font_caption()))
                                                        .text_color(theme::foreground),
                                                )
                                            } else {
                                                row
                                            };
                                            let row = if let Some(err) = run.error_message {
                                                row.child(
                                                    text(err)
                                                        .truncate()
                                                        .text_size(px(theme::font_hint()))
                                                        .text_color(theme::accent_red),
                                                )
                                            } else {
                                                row
                                            };
                                            hist_card = hist_card.child(row);
                                        }
                                        body = body.child(hist_card);
                                    }

                                    body.into_element()
                                }
                            })),
                    ),
            ),
        )
}

fn render_empty_templates(mutating: bool, on_create_template: IdAction) -> View {
    let templates = [
        (
            "feature_delivery",
            copy::text(
                "Feature Delivery Loop",
                "功能交付双 Agent 闭环",
                "功能交付雙 Agent 閉環",
            ),
            copy::text(
                "Plan → Build → Review (loopback) → Test → Approval",
                "规划 → 实现 → 审查打回循环 → 测试 → 人工把关",
                "規劃 → 實作 → 審查退回循環 → 測試 → 人工把關",
            ),
        ),
        (
            "bug_triage",
            copy::text("Bug Triage & Fix", "缺陷复现与修复", "缺陷復現與修復"),
            copy::text(
                "Reproduce → Diagnose → Fix → Verify",
                "复现 → 根因诊断 → 修复 → 回归验证",
                "復現 → 根因診斷 → 修復 → 回歸驗證",
            ),
        ),
        (
            "security_audit",
            copy::text(
                "Security Audit + Signoff",
                "安全审计与人工把关",
                "安全審計與人工把關",
            ),
            copy::text(
                "Audit → Review → Human Approval",
                "安全扫描 → 交叉复核 → 人工签核",
                "安全掃描 → 交叉覆核 → 人工簽核",
            ),
        ),
    ];

    let mut card = tonal_card()
        .child(
            text(copy::text(
                "No workflows yet",
                "还没有工作流",
                "還沒有工作流",
            ))
            .text_size(px(theme::font_body()))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::foreground),
        )
        .child(
            text(copy::text(
                "Create a multi-agent workflow from a template to run and approve directly from your phone.",
                "从模板一键创建多 Agent 工作流，随时在手机上启动、查看进度并审批放行。",
                "從範本一鍵建立多 Agent 工作流，隨時在手機上啟動、查看進度並審批放行。",
            ))
            .text_size(px(theme::font_caption()))
            .text_color(theme::text_muted),
        );

    for (key, title, desc) in templates {
        let cb = on_create_template.clone();
        card = card.child(
            button()
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(theme::RADIUS_CONTROL))
                .bg(theme::fill)
                .flex_col()
                .gap(px(2.0))
                .disabled(mutating)
                .active(|s| s.opacity(0.75))
                .on_press(move || cb(key.to_string()))
                .child(
                    text(title)
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(
                    text(desc)
                        .text_size(px(theme::font_hint()))
                        .text_color(theme::text_muted),
                ),
        );
    }

    card
}
