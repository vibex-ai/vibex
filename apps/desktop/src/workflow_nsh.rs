//! Native Shell (`nsh` + `vibex-nsh-ui`) view for Visual Heterogeneous
//! Multi-Agent Workflows (`WorkflowNshRoot`).
//!
//! Renders an Apple / Linear / Kettu-grade three-tier tonal workbench:
//! - Left workflow rail with live run indicators and 3 one-click multi-agent templates
//! - Center stage with spring-animated `Flowchart | Timeline` segmented control,
//!   hardware-accelerated NSH `canvas(...)` dotted grid + smooth Bezier forward
//!   curves + dashed right-gutter loopback retry arcs, crisp NSH node cards with
//!   official Claude/Codex brand marks, floating zoom bar, and bottom mid-flight
//!   global follow-up bar
//! - Collapsible right Step Inspector & graph editor.

use std::f32::consts::TAU;
use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::{
    canvas::{LineCap, LineJoin},
    element::ImageSrc,
    prelude::*,
};
use vibex_core::{
    AutomationGraphId, AutomationNodeId, AutomationNodeKind, AutomationRunStatus, ProviderKind,
    VibexSessionId,
};
use vibex_nsh_ui::{
    NshBridge, NshLocale, NshTheme, NshThemePalette, NshUiAppearance, SegmentItem, accent_cta_btn,
    apply_ui_font, danger_btn, empty_state, ghost_btn, icon_btn, icons, mix_hsla, multiline_field,
    muted_pill, outline_action_btn, secondary_btn, segmented_control, status_pill, text_field,
    use_bridge_snapshot, with_alpha,
};
use vibex_ui::{
    FlowchartEdgeLayout, FlowchartLayout, FlowchartNodeLayout, WorkflowEdgeVisualKind,
    WorkflowNodeStatus, WorkflowTemplateKind, format_workflow_progress_fraction,
};

const RAIL_WIDTH: f32 = 248.0;
const INSPECTOR_WIDTH: f32 = 312.0;

/// Display mode for the main stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkflowNshViewMode {
    #[default]
    Flowchart,
    Timeline,
}

/// Summary row for one persisted workflow in the left rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRailItem {
    pub id: AutomationGraphId,
    pub title: String,
    pub step_count: usize,
    pub has_cross_agent: bool,
    pub running: bool,
    pub waiting_approval: bool,
}

/// Editable inspector snapshot for the currently selected node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowInspectorSnapshot {
    pub node_id: AutomationNodeId,
    pub title: String,
    pub kind: AutomationNodeKind,
    pub provider: ProviderKind,
    pub prompt_body: String,
    pub has_retry_loop: bool,
    pub session_id: Option<VibexSessionId>,
    pub can_delete: bool,
}

/// Immutable snapshot pushed from the GPUI host into [`WorkflowNshRoot`].
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowNshSnapshot {
    pub revision: u64,
    pub locale: NshLocale,
    pub palette: NshThemePalette,
    pub appearance: NshUiAppearance,
    pub loading: bool,
    pub mutating: bool,
    pub error: Option<String>,
    pub graphs: Vec<WorkflowRailItem>,
    pub selected_graph_id: Option<AutomationGraphId>,
    pub selected_graph_title: Option<String>,
    pub selected_graph_description: Option<String>,
    pub latest_run_status: Option<AutomationRunStatus>,
    pub layout: Option<FlowchartLayout>,
    pub view_mode: WorkflowNshViewMode,
    pub selected_node_id: Option<AutomationNodeId>,
    pub inspector_open: bool,
    pub inspector: Option<WorkflowInspectorSnapshot>,
    pub zoom: f32,
    pub workspace_label: String,
    pub followup_draft: String,
}

impl Default for WorkflowNshSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            locale: NshLocale::En,
            palette: NshThemePalette::default_for_mode(false),
            appearance: NshUiAppearance::default(),
            loading: false,
            mutating: false,
            error: None,
            graphs: Vec::new(),
            selected_graph_id: None,
            selected_graph_title: None,
            selected_graph_description: None,
            latest_run_status: None,
            layout: None,
            view_mode: WorkflowNshViewMode::Flowchart,
            selected_node_id: None,
            inspector_open: false,
            inspector: None,
            zoom: 1.0,
            workspace_label: ".".to_string(),
            followup_draft: String::new(),
        }
    }
}

/// Commands emitted from [`WorkflowNshRoot`] back to [`crate::workflow_flowchart::WorkflowFlowchartView`].
#[derive(Debug, Clone)]
pub enum WorkflowNshCommand {
    SelectGraph(AutomationGraphId),
    CreateTemplate(WorkflowTemplateKind),
    ArchiveGraph(AutomationGraphId),
    SetViewMode(WorkflowNshViewMode),
    SelectNode(AutomationNodeId),
    ToggleInspector(bool),
    ZoomDelta(f32),
    ZoomReset,
    AddStep,
    StartOrResumeRun,
    CancelRun,
    OpenStepSession(VibexSessionId),
    SaveInspector {
        node_id: AutomationNodeId,
        title: String,
        kind: AutomationNodeKind,
        provider: ProviderKind,
        body: String,
    },
    ToggleRetryLoop(AutomationNodeId),
    DeleteStep(AutomationNodeId),
    SubmitFollowup(String),
}

pub type WorkflowNshBridge = NshBridge<WorkflowNshSnapshot, WorkflowNshCommand>;

/// Root Native Shell component for the Visual Multi-Agent Workflows workbench.
#[component]
pub fn WorkflowNshRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_bridge_snapshot::<WorkflowNshSnapshot, WorkflowNshCommand>();

    // Local editing buffers synced whenever the selected node changes.
    let synced_node_key = stored(String::new());
    let edit_title = signal(String::new());
    let edit_kind = signal(AutomationNodeKind::AgentPrompt);
    let edit_provider = signal(ProviderKind::Claude);
    let edit_body = signal(String::new());
    let followup_text = signal(String::new());

    effect(move || {
        snapshot.with(|snap| {
            if let Some(insp) = &snap.inspector {
                let key = format!(
                    "{}:{}:{}:{}:{}",
                    insp.node_id.as_str(),
                    insp.title,
                    insp.kind as u8,
                    insp.provider,
                    insp.prompt_body.len()
                );
                let changed = synced_node_key.with(|slot| {
                    if *slot == key {
                        false
                    } else {
                        *slot = key;
                        true
                    }
                });
                if changed {
                    edit_title.set(insp.title.clone());
                    edit_kind.set(insp.kind);
                    edit_provider.set(insp.provider);
                    edit_body.set(insp.prompt_body.clone());
                }
            }
        });
    });

    dynamic(move || {
        let snap = snapshot.get();
        let theme = NshTheme::from_palette(snap.palette);
        let locale = snap.locale;
        let bridge = bridge.clone();

        let root = view()
            .flex_row()
            .size_full()
            .bg(theme.canvas_bg)
            .overflow_hidden()
            .child(render_left_rail(&snap, theme, locale, bridge.clone()))
            .child(render_main_stage(
                &snap,
                theme,
                locale,
                bridge.clone(),
                edit_title,
                edit_kind,
                edit_provider,
                edit_body,
                followup_text,
            ));

        apply_ui_font(root, &snap.appearance).into_element()
    })
}

fn render_left_rail(
    snap: &WorkflowNshSnapshot,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
) -> AnyElement {
    let mut list = view().flex_col().w_full().gap(px(4.0)).p(px(10.0));

    if snap.graphs.is_empty() {
        list = list.child(
            view().px(px(10.0)).py(px(18.0)).child(
                text(
                    locale
                        .tr(
                            "No workflows yet. Pick a template below to create a multi-agent pipeline.",
                            "还没有工作流，点下方模板即可一键生成异构多 Agent 流水线。",
                            "還沒有工作流，點下方範本即可一鍵建立異構多 Agent 流水線。",
                        )
                        .to_string(),
                )
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(theme.fg_muted),
            ),
        );
    } else {
        for item in &snap.graphs {
            let selected = snap.selected_graph_id.as_ref() == Some(&item.id);
            let select_bridge = bridge.clone();
            let select_id = item.id.clone();
            let archive_bridge = bridge.clone();
            let archive_id = item.id.clone();

            let row_bg = if selected {
                theme.surface_active
            } else {
                with_alpha(theme.canvas_bg, 0.0)
            };
            let row_hover = if selected {
                theme.surface_active
            } else {
                theme.surface_hover
            };
            let border_color = if selected {
                theme.card_border
            } else {
                with_alpha(theme.canvas_bg, 0.0)
            };

            let status_dot = if item.waiting_approval {
                Some(theme.warning)
            } else if item.running {
                Some(theme.success)
            } else {
                None
            };

            let subtitle = if item.has_cross_agent {
                format!(
                    "{} {} · {}",
                    item.step_count,
                    locale.tr("steps", "步", "步"),
                    locale.tr("Cross-agent", "异构协同", "異構協同")
                )
            } else {
                format!("{} {}", item.step_count, locale.tr("steps", "步", "步"))
            };

            let mut row = button()
                .on_press(move || {
                    select_bridge.send(WorkflowNshCommand::SelectGraph(select_id.clone()));
                })
                .w_full()
                .px(px(10.0))
                .py(px(9.0))
                .rounded(px(9.0))
                .bg(row_bg)
                .border_1()
                .border_color(border_color)
                .flex_row()
                .items_center()
                .gap(px(9.0))
                .transition_colors()
                .duration(120.0)
                .ease_out()
                .hover(move |s| s.bg(row_hover))
                .child(
                    view()
                        .size(px(28.0))
                        .rounded(px(7.0))
                        .flex_shrink_0()
                        .bg(if selected {
                            with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.13 })
                        } else {
                            theme.tile_surface
                        })
                        .border_1()
                        .border_color(theme.tile_border)
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(svg(icons::route()).size(px(14.0)).text_color(if selected {
                            theme.primary
                        } else {
                            theme.fg_muted
                        })),
                )
                .child(
                    view()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    text(item.title.clone())
                                        .text_size(px(12.5))
                                        .font_weight(if selected {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .children(status_dot.map(|dot| {
                                    view()
                                        .size(px(6.0))
                                        .rounded_full()
                                        .flex_shrink_0()
                                        .bg(dot)
                                        .into_element()
                                })),
                        )
                        .child(
                            text(subtitle)
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                );

            row = row.child(icon_btn(
                icons::archive(),
                24.0,
                13.0,
                theme.fg_muted,
                snap.mutating,
                theme,
                move || {
                    archive_bridge.send(WorkflowNshCommand::ArchiveGraph(archive_id.clone()));
                },
            ));

            list = list.child(row);
        }
    }

    let templates: [(WorkflowTemplateKind, ImageSrc, &str); 3] = [
        (
            WorkflowTemplateKind::FeatureDevelopment,
            icons::sparkles(),
            locale.tr(
                "Feature dev (Claude + Codex)",
                "功能开发 (Claude + Codex 交叉审查)",
                "功能開發 (Claude + Codex 交叉審查)",
            ),
        ),
        (
            WorkflowTemplateKind::BugInvestigation,
            icons::activity(),
            locale.tr(
                "Bug fix & independent check",
                "缺陷排查与独立复核",
                "缺陷排查與獨立覆核",
            ),
        ),
        (
            WorkflowTemplateKind::SecurityAudit,
            icons::shield_check(),
            locale.tr(
                "Security audit & sign-off",
                "安全审计与人工把关",
                "安全審計與人工把關",
            ),
        ),
    ];

    let mut tpl_col = view()
        .flex_col()
        .w_full()
        .gap(px(6.0))
        .p(px(12.0))
        .border_t_1()
        .border_color(theme.divider_border)
        .child(
            text(
                locale
                    .tr("Quick templates", "快速创建模板", "快速建立範本")
                    .to_string(),
            )
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg_muted),
        );

    for (kind, ic, label) in templates {
        let tpl_bridge = bridge.clone();
        let hover_bg = theme.card_hover_bg;
        let hover_border = theme.card_hover_border;
        tpl_col = tpl_col.child(
            button()
                .disabled(snap.mutating)
                .on_press(move || {
                    tpl_bridge.send(WorkflowNshCommand::CreateTemplate(kind));
                })
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .transition_all()
                .duration(120.0)
                .ease_out()
                .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                .child(
                    svg(ic)
                        .size(px(13.0))
                        .flex_shrink_0()
                        .text_color(theme.primary),
                )
                .child(
                    text(label.to_string())
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        );
    }

    view()
        .flex_col()
        .w(px(RAIL_WIDTH))
        .h_full()
        .flex_shrink_0()
        .bg(theme.canvas_bg)
        .border_r_1()
        .border_color(theme.divider_border)
        .child(
            view()
                .flex_row()
                .w_full()
                .h(px(52.0))
                .px(px(14.0))
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(theme.divider_border)
                .child(
                    text(
                        locale
                            .tr("Agent Workflows", "多 Agent 工作流", "多 Agent 工作流")
                            .to_string(),
                    )
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(muted_pill(snap.graphs.len().to_string(), true, theme)),
        )
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(list))
        .child(tpl_col)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_main_stage(
    snap: &WorkflowNshSnapshot,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
    edit_title: Signal<String>,
    edit_kind: Signal<AutomationNodeKind>,
    edit_provider: Signal<ProviderKind>,
    edit_body: Signal<String>,
    followup_text: Signal<String>,
) -> AnyElement {
    let Some(layout) = snap.layout.as_ref() else {
        let create_bridge = bridge.clone();
        return view()
            .flex_1()
            .h_full()
            .flex_col()
            .items_center()
            .justify_center()
            .p(px(32.0))
            .child(empty_state(
                icons::route(),
                locale.tr(
                    "Visual Multi-Agent Workflows",
                    "可视化异构多 Agent 工作流",
                    "視覺化異構多 Agent 工作流",
                ),
                Some(
                    locale
                        .tr(
                            "Orchestrate Claude, Codex, and human approval gates in one live flowchart with automatic cross-review retry loops and mid-flight follow-up guidance.",
                            "在一张实时流程图里编排 Claude、Codex 与人工把关节点，支持交叉审查自动打回循环与运行中不中断补充要求。",
                            "在一張即時流程圖裡編排 Claude、Codex 與人工把關節點，支援交叉審查自動退回迴圈與執行中不中斷補充要求。",
                        )
                        .to_string(),
                ),
                Some(accent_cta_btn(
                    locale.tr(
                        "Create Feature Development Workflow",
                        "创建「功能开发 + 交叉审查」工作流",
                        "建立「功能開發 + 交叉審查」工作流",
                    ),
                    Some(icons::sparkles()),
                    snap.mutating,
                    34.0,
                    theme,
                    move || {
                        create_bridge.send(WorkflowNshCommand::CreateTemplate(
                            WorkflowTemplateKind::FeatureDevelopment,
                        ));
                    },
                )),
                theme,
            ))
            .into_element();
    };

    let mut stage_row = view()
        .flex_row()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .overflow_hidden()
        .child(
            view()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .overflow_hidden()
                .child(render_top_toolbar(
                    snap,
                    layout,
                    theme,
                    locale,
                    bridge.clone(),
                ))
                .children(snap.error.as_ref().map(|err| {
                    view()
                        .mx(px(16.0))
                        .mt(px(10.0))
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(with_alpha(theme.danger, 0.12))
                        .border_1()
                        .border_color(with_alpha(theme.danger, 0.3))
                        .child(
                            text(err.clone())
                                .text_size(px(12.0))
                                .text_color(theme.danger),
                        )
                        .into_element()
                }))
                .child(match snap.view_mode {
                    WorkflowNshViewMode::Flowchart => {
                        render_flowchart_stage(snap, layout, theme, locale, bridge.clone())
                    }
                    WorkflowNshViewMode::Timeline => {
                        render_timeline_stage(snap, layout, theme, locale, bridge.clone())
                    }
                })
                .child(render_followup_bar(
                    snap,
                    theme,
                    locale,
                    bridge.clone(),
                    followup_text,
                )),
        );

    if snap.inspector_open
        && let Some(insp) = snap.inspector.as_ref()
    {
        stage_row = stage_row.child(render_step_inspector(
            snap,
            insp,
            theme,
            locale,
            bridge,
            edit_title,
            edit_kind,
            edit_provider,
            edit_body,
        ));
    }

    stage_row.into_element()
}

fn render_top_toolbar(
    snap: &WorkflowNshSnapshot,
    layout: &FlowchartLayout,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
) -> AnyElement {
    let title = snap
        .selected_graph_title
        .clone()
        .unwrap_or_else(|| locale.tr("Workflow", "工作流", "工作流").to_string());
    let progress_ratio = if layout.total_steps == 0 {
        0.0
    } else {
        (layout.completed_steps as f32 / layout.total_steps as f32).clamp(0.0, 1.0)
    };
    let progress_ring = render_progress_ring(progress_ratio, theme);
    let progress_text =
        format_workflow_progress_fraction(layout.completed_steps, layout.total_steps);

    let run_active = matches!(
        snap.latest_run_status,
        Some(AutomationRunStatus::Running | AutomationRunStatus::Queued)
    );
    let waiting_approval = snap.latest_run_status == Some(AutomationRunStatus::WaitingForApproval);

    let mode_bridge = bridge.clone();
    let add_bridge = bridge.clone();
    let run_bridge = bridge.clone();
    let insp_bridge = bridge.clone();
    let inspector_open = snap.inspector_open;

    let run_button = if run_active {
        danger_btn(
            locale.tr("Stop", "停止", "停止"),
            Some(icons::x_circle()),
            false,
            snap.mutating,
            30.0,
            theme,
            move || run_bridge.send(WorkflowNshCommand::CancelRun),
        )
    } else if waiting_approval {
        accent_cta_btn(
            locale.tr("Resume", "继续", "繼續"),
            Some(icons::play()),
            snap.mutating,
            30.0,
            theme,
            move || run_bridge.send(WorkflowNshCommand::StartOrResumeRun),
        )
    } else {
        accent_cta_btn(
            locale.tr("Run", "运行", "執行"),
            Some(icons::play()),
            snap.mutating,
            30.0,
            theme,
            move || run_bridge.send(WorkflowNshCommand::StartOrResumeRun),
        )
    };

    view()
        .flex_row()
        .w_full()
        .h(px(52.0))
        .px(px(16.0))
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .border_b_1()
        .border_color(theme.divider_border)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .min_w(px(0.0))
                .flex_1()
                .child(progress_ring)
                .child(
                    text(title)
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(muted_pill(progress_text, true, theme))
                .children(snap.latest_run_status.map(|st| {
                    let (label, color) = match st {
                        AutomationRunStatus::Running | AutomationRunStatus::Queued => {
                            (locale.tr("Running", "运行中", "執行中"), theme.primary)
                        }
                        AutomationRunStatus::WaitingForApproval => (
                            locale.tr("Waiting for you", "等你把关", "等你把關"),
                            theme.warning,
                        ),
                        AutomationRunStatus::Succeeded => {
                            (locale.tr("Succeeded", "已完成", "已完成"), theme.success)
                        }
                        AutomationRunStatus::Failed => {
                            (locale.tr("Failed", "失败", "失敗"), theme.danger)
                        }
                        AutomationRunStatus::Canceled => {
                            (locale.tr("Canceled", "已取消", "已取消"), theme.fg_muted)
                        }
                        AutomationRunStatus::Recovered => {
                            (locale.tr("Recovered", "已恢复", "已恢復"), theme.info)
                        }
                    };
                    status_pill(label, color, true, theme).into_element()
                })),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .child(segmented_control(
                    vec![
                        SegmentItem::text(locale.tr("Flowchart", "流程图", "流程圖")),
                        SegmentItem::text(locale.tr("Timeline", "时间线", "時間線")),
                    ],
                    match snap.view_mode {
                        WorkflowNshViewMode::Flowchart => 0,
                        WorkflowNshViewMode::Timeline => 1,
                    },
                    false,
                    30.0,
                    false,
                    theme,
                    move |idx| {
                        let next = if idx == 0 {
                            WorkflowNshViewMode::Flowchart
                        } else {
                            WorkflowNshViewMode::Timeline
                        };
                        mode_bridge.send(WorkflowNshCommand::SetViewMode(next));
                    },
                ))
                .child(outline_action_btn(
                    locale.tr("Add step", "添加步骤", "新增步驟"),
                    Some(icons::plus()),
                    snap.mutating,
                    30.0,
                    theme,
                    move || add_bridge.send(WorkflowNshCommand::AddStep),
                ))
                .child(run_button)
                .child(icon_btn(
                    icons::panel_right(),
                    30.0,
                    15.0,
                    if inspector_open {
                        theme.primary
                    } else {
                        theme.fg_muted
                    },
                    false,
                    theme,
                    move || insp_bridge.send(WorkflowNshCommand::ToggleInspector(!inspector_open)),
                )),
        )
        .into_element()
}

fn render_progress_ring(ratio: f32, theme: NshTheme) -> AnyElement {
    let track = with_alpha(theme.fg_muted, 0.24);
    let fill_col = if ratio >= 0.999 {
        theme.success
    } else {
        theme.primary
    };
    canvas(move || {
        let mut p = Painter::new();
        let center = 10.0;
        let radius = 7.5;
        p = p
            .stroke_color(track)
            .line_width(px(2.0))
            .begin_path()
            .arc(center, center, radius, 0.0, TAU)
            .stroke();
        if ratio > 0.001 {
            let start = -std::f32::consts::FRAC_PI_2;
            p = p
                .stroke_color(fill_col)
                .line_width(px(2.2))
                .line_cap(LineCap::Round)
                .begin_path()
                .arc(center, center, radius, start, start + TAU * ratio)
                .stroke();
        }
        p
    })
    .size(px(20.0))
    .flex_shrink_0()
    .into_element()
}

fn render_flowchart_stage(
    snap: &WorkflowNshSnapshot,
    layout: &FlowchartLayout,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
) -> AnyElement {
    let zoom = snap.zoom.clamp(0.65, 1.45);
    let stage_w = (layout.canvas_width * zoom).max(760.0);
    let stage_h = (layout.canvas_height * zoom).max(520.0);

    let edges = layout.edges.clone();
    let completed_sources: std::collections::HashSet<AutomationNodeId> = layout
        .nodes
        .iter()
        .filter(|n| n.status == WorkflowNodeStatus::Succeeded)
        .map(|n| n.node_id.clone())
        .collect();
    let dot_color = with_alpha(theme.fg_muted, if theme.dark { 0.22 } else { 0.20 });
    let edge_neutral = with_alpha(theme.fg_muted, if theme.dark { 0.42 } else { 0.36 });
    let edge_done = with_alpha(theme.success, 0.72);
    let edge_loop = with_alpha(theme.warning, if theme.dark { 0.85 } else { 0.78 });

    let bg_canvas = canvas(move || {
        let mut p = Painter::new();

        // Subtle dotted canvas matrix.
        let spacing = (22.0 * zoom).max(14.0);
        let dot_r = (1.1 * zoom).clamp(0.8, 1.4);
        p = p.fill_color(dot_color);
        let mut y = spacing * 0.6;
        while y < stage_h {
            let mut x = spacing * 0.6;
            while x < stage_w {
                p = p.begin_path().arc(x, y, dot_r, 0.0, TAU).fill();
                x += spacing;
            }
            y += spacing;
        }

        // Smooth forward Bezier connectors & dashed right-gutter loopback arcs.
        for edge in &edges {
            let highlighted = completed_sources.contains(&edge.source_id);
            p = paint_flowchart_edge(
                p,
                edge,
                highlighted,
                zoom,
                edge_neutral,
                edge_done,
                edge_loop,
            );
        }

        p
    })
    .absolute()
    .top(px(0.0))
    .left(px(0.0))
    .w(px(stage_w))
    .h(px(stage_h));

    let mut stage = view()
        .relative()
        .w(px(stage_w))
        .h(px(stage_h))
        .child(bg_canvas);

    // Floating edge labels (e.g. "Approved", "Changes needed · up to 3").
    for edge in &layout.edges {
        let Some(raw_label) = edge.label.as_deref().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let is_loop = matches!(edge.kind, WorkflowEdgeVisualKind::Loopback { .. });
        let label = localize_edge_label(raw_label, locale);
        let (lx, ly) = if is_loop {
            let gx = edge.gutter_x.unwrap_or(edge.source_x + 48.0) * zoom;
            let mid_y = ((edge.source_y + edge.target_y) * 0.5) * zoom;
            (gx + 10.0, mid_y - 11.0)
        } else {
            let mid_x = ((edge.source_x + edge.target_x) * 0.5) * zoom;
            let mid_y = ((edge.source_y + edge.target_y) * 0.5) * zoom;
            (mid_x + 12.0, mid_y - 11.0)
        };

        stage = stage.child(
            view()
                .absolute()
                .left(px(lx))
                .top(px(ly))
                .px(px(8.0))
                .py(px(2.5))
                .rounded_full()
                .bg(theme.card_surface)
                .border_1()
                .border_color(if is_loop {
                    with_alpha(theme.warning, 0.45)
                } else {
                    theme.card_border
                })
                .child(
                    text(label)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if is_loop {
                            theme.warning
                        } else {
                            theme.fg_secondary
                        }),
                ),
        );
    }

    // Interactive NSH node cards floating at exact layout coordinates.
    for node in &layout.nodes {
        stage = stage.child(render_flowchart_node_card(
            node,
            snap.selected_node_id.as_ref() == Some(&node.node_id),
            zoom,
            theme,
            locale,
            bridge.clone(),
        ));
    }

    let zoom_out_bridge = bridge.clone();
    let zoom_in_bridge = bridge.clone();
    let zoom_reset_bridge = bridge;

    let canvas_plate_bg = mix_hsla(
        theme.canvas_bg,
        theme.fg,
        if theme.dark { 0.018 } else { 0.016 },
    );

    view()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .mx(px(16.0))
        .mt(px(12.0))
        .mb(px(10.0))
        .rounded(px(14.0))
        .bg(canvas_plate_bg)
        .border_1()
        .border_color(theme.card_border)
        .overflow_hidden()
        .child(
            scroll()
                .size_full()
                .child(scroll().horizontal().size_full().child(stage)),
        )
        .child(
            view()
                .absolute()
                .left(px(14.0))
                .bottom(px(14.0))
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .p(px(4.0))
                .rounded(px(10.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
                .child(icon_btn(
                    icons::minus(),
                    24.0,
                    12.0,
                    theme.fg_secondary,
                    false,
                    theme,
                    move || zoom_out_bridge.send(WorkflowNshCommand::ZoomDelta(-0.15)),
                ))
                .child(
                    view().px(px(6.0)).child(
                        text(format!("{}%", (zoom * 100.0).round() as i32))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(theme.fg_secondary),
                    ),
                )
                .child(icon_btn(
                    icons::plus(),
                    24.0,
                    12.0,
                    theme.fg_secondary,
                    false,
                    theme,
                    move || zoom_in_bridge.send(WorkflowNshCommand::ZoomDelta(0.15)),
                ))
                .child(ghost_btn(
                    locale.tr("Reset", "重置", "重設"),
                    None,
                    false,
                    false,
                    24.0,
                    theme,
                    move || zoom_reset_bridge.send(WorkflowNshCommand::ZoomReset),
                )),
        )
        .into_element()
}

fn paint_flowchart_edge(
    mut p: Painter,
    edge: &FlowchartEdgeLayout,
    highlighted: bool,
    zoom: f32,
    neutral: Hsla,
    done: Hsla,
    loopback_col: Hsla,
) -> Painter {
    let x1 = edge.source_x * zoom;
    let y1 = edge.source_y * zoom;
    let x2 = edge.target_x * zoom;
    let y2 = edge.target_y * zoom;

    match edge.kind {
        WorkflowEdgeVisualKind::Forward | WorkflowEdgeVisualKind::Branch => {
            let color = if highlighted { done } else { neutral };
            let dy = ((y2 - y1).abs() * 0.48).max(20.0 * zoom);
            p = p
                .save()
                .stroke_color(color)
                .line_width(px((1.75 * zoom).max(1.25)))
                .line_cap(LineCap::Round)
                .begin_path()
                .move_to(x1, y1)
                .bezier_curve_to(
                    point(px(x1), px(y1 + dy)),
                    point(px(x2), px(y2 - dy)),
                    point(px(x2), px(y2 - 5.0 * zoom)),
                )
                .stroke()
                .restore();

            // Filled down-pointing arrowhead.
            let aw = 4.2 * zoom;
            let ah = 6.8 * zoom;
            p = p
                .fill_color(color)
                .begin_path()
                .move_to(x2, y2)
                .line_to(x2 - aw, y2 - ah)
                .line_to(x2 + aw, y2 - ah)
                .close_path()
                .fill();
        }
        WorkflowEdgeVisualKind::Loopback { .. } => {
            let gx = edge.gutter_x.unwrap_or(edge.source_x + 48.0) * zoom;
            let r = (12.0 * zoom).min((gx - x1).abs() * 0.45).max(4.0);
            let going_up = y2 < y1;
            let sy = if going_up { -1.0 } else { 1.0 };

            p = p
                .save()
                .stroke_color(loopback_col)
                .line_width(px((1.65 * zoom).max(1.2)))
                .line_cap(LineCap::Round)
                .line_join(LineJoin::Round)
                .line_dash(&[px(5.0 * zoom), px(4.0 * zoom)])
                .begin_path()
                .move_to(x1, y1)
                .line_to(gx - r, y1)
                .quadratic_curve_to(point(px(gx), px(y1)), point(px(gx), px(y1 + sy * r)))
                .line_to(gx, y2 - sy * r)
                .quadratic_curve_to(point(px(gx), px(y2)), point(px(gx - r), px(y2)))
                .line_to(x2 + 6.0 * zoom, y2)
                .stroke()
                .restore();

            // Filled left-pointing arrowhead into target's right edge.
            let aw = 6.8 * zoom;
            let ah = 4.2 * zoom;
            p = p
                .fill_color(loopback_col)
                .begin_path()
                .move_to(x2, y2)
                .line_to(x2 + aw, y2 - ah)
                .line_to(x2 + aw, y2 + ah)
                .close_path()
                .fill();
        }
    }
    p
}

fn render_flowchart_node_card(
    node: &FlowchartNodeLayout,
    selected: bool,
    zoom: f32,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
) -> AnyElement {
    let (status_color, status_text) = localized_node_status(node, theme, locale);
    let subtitle = localized_node_subtitle(node, locale);
    let select_bridge = bridge.clone();
    let node_id = node.node_id.clone();

    let border_col = if selected || node.status == WorkflowNodeStatus::Running {
        theme.primary
    } else if node.status == WorkflowNodeStatus::WaitingForApproval {
        theme.warning
    } else if node.status == WorkflowNodeStatus::Failed {
        theme.danger
    } else {
        theme.card_border
    };

    let card_bg = if selected {
        mix_hsla(
            theme.card_surface,
            theme.primary,
            if theme.dark { 0.08 } else { 0.045 },
        )
    } else {
        theme.card_surface
    };
    let hover_bg = theme.card_hover_bg;
    let hover_border = if selected {
        theme.primary
    } else {
        theme.card_hover_border
    };

    let mut footer = view()
        .flex_row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(status_pill(
            status_text,
            status_color,
            node.status != WorkflowNodeStatus::NotStarted,
            theme,
        ));

    if let Some(sid) = node.session_id.clone() {
        let open_bridge = bridge;
        footer = footer.child(outline_action_btn(
            locale.tr("Session", "会话", "會話"),
            Some(icons::message_square()),
            false,
            22.0,
            theme,
            move || open_bridge.send(WorkflowNshCommand::OpenStepSession(sid.clone())),
        ));
    }

    let mut card = button()
        .on_press(move || select_bridge.send(WorkflowNshCommand::SelectNode(node_id.clone())))
        .absolute()
        .left(px(node.x * zoom))
        .top(px(node.y * zoom))
        .w(px(node.width * zoom))
        .min_h(px(node.height * zoom))
        .p(px(12.0))
        .rounded(px(12.0))
        .bg(card_bg)
        .border_1()
        .border_color(border_col)
        .flex_col()
        .gap(px(8.0))
        .transition_all()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .child(render_node_badge_icon(node, theme))
                .child(
                    view()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(1.5))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    text(node.title.clone())
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .children(node.cross_agent_handoff.then(|| {
                                    view()
                                        .flex_shrink_0()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded_full()
                                        .bg(with_alpha(
                                            theme.primary,
                                            if theme.dark { 0.2 } else { 0.12 },
                                        ))
                                        .child(
                                            text(
                                                locale
                                                    .tr("Cross-agent", "异构交叉", "異構交叉")
                                                    .to_string(),
                                            )
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.primary),
                                        )
                                        .into_element()
                                })),
                        )
                        .child(
                            text(subtitle)
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                ),
        )
        .child(footer);

    if selected || node.status.is_active() {
        card = card.border_2();
    }

    card.into_element()
}

fn render_node_badge_icon(node: &FlowchartNodeLayout, theme: NshTheme) -> AnyElement {
    let glyph: AnyElement = match node.kind {
        AutomationNodeKind::ApprovalGate => svg(icons::shield_alert())
            .size(px(15.0))
            .text_color(theme.warning)
            .into_element(),
        AutomationNodeKind::TerminalCheck => svg(icons::square_terminal())
            .size(px(15.0))
            .text_color(theme.info)
            .into_element(),
        AutomationNodeKind::GitCheck => svg(icons::git_branch())
            .size(px(15.0))
            .text_color(theme.success)
            .into_element(),
        AutomationNodeKind::FileCheck => svg(icons::file_text())
            .size(px(15.0))
            .text_color(theme.fg_secondary)
            .into_element(),
        AutomationNodeKind::AgentPrompt => match node.provider_kind {
            Some(ProviderKind::Claude) => {
                icons::agent_brand_logo("claude", false, 15.0, theme.fg, theme.primary)
            }
            Some(ProviderKind::Codex) => {
                icons::agent_brand_logo("codex", false, 15.0, theme.fg, theme.primary)
            }
            Some(ProviderKind::Acp) | None => svg(icons::sparkles())
                .size(px(15.0))
                .text_color(theme.primary)
                .into_element(),
        },
    };

    view()
        .size(px(30.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.tile_border)
        .flex_row()
        .items_center()
        .justify_center()
        .child(glyph)
        .into_element()
}

fn render_timeline_stage(
    snap: &WorkflowNshSnapshot,
    layout: &FlowchartLayout,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
) -> AnyElement {
    let mut rows = view()
        .flex_col()
        .w_full()
        .max_w(px(760.0))
        .py(px(18.0))
        .px(px(20.0))
        .gap(px(8.0));

    for (idx, node) in layout.nodes.iter().enumerate() {
        let selected = snap.selected_node_id.as_ref() == Some(&node.node_id);
        let (status_color, status_text) = localized_node_status(node, theme, locale);
        let subtitle = localized_node_subtitle(node, locale);
        let sel_bridge = bridge.clone();
        let node_id = node.node_id.clone();

        let hover_bg = theme.card_hover_bg;
        let hover_border = theme.card_hover_border;
        let mut row = button()
            .on_press(move || sel_bridge.send(WorkflowNshCommand::SelectNode(node_id.clone())))
            .w_full()
            .p(px(12.0))
            .rounded(px(12.0))
            .bg(if selected {
                mix_hsla(
                    theme.card_surface,
                    theme.primary,
                    if theme.dark { 0.08 } else { 0.04 },
                )
            } else {
                theme.card_surface
            })
            .border_1()
            .border_color(if selected {
                theme.primary
            } else {
                theme.card_border
            })
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .transition_all()
            .duration(120.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg).border_color(hover_border))
            .child(muted_pill((idx + 1).to_string(), true, theme))
            .child(render_node_badge_icon(node, theme))
            .child(
                view()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(
                        text(node.title.clone())
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(
                        text(format!("{subtitle} · {}", node.prompt_excerpt))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            )
            .child(status_pill(status_text, status_color, true, theme));

        if let Some(sid) = node.session_id.clone() {
            let open_bridge = bridge.clone();
            row = row.child(outline_action_btn(
                locale.tr("Open session", "打开会话", "開啟會話"),
                Some(icons::message_square()),
                false,
                26.0,
                theme,
                move || open_bridge.send(WorkflowNshCommand::OpenStepSession(sid.clone())),
            ));
        }

        rows = rows.child(row);
    }

    scroll()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .child(view().w_full().flex_row().justify_center().child(rows))
        .into_element()
}

fn render_followup_bar(
    snap: &WorkflowNshSnapshot,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
    followup_text: Signal<String>,
) -> AnyElement {
    let submit_bridge = bridge.clone();
    let enter_bridge = bridge;
    let can_send = !snap.mutating;

    view()
        .flex_col()
        .w_full()
        .px(px(16.0))
        .pb(px(14.0))
        .pt(px(8.0))
        .gap(px(6.0))
        .border_t_1()
        .border_color(theme.divider_border)
        .child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(12.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.input_border)
                .child(
                    view().flex_1().min_w(px(0.0)).child(
                        input()
                            .value(move || followup_text.get())
                            .placeholder(
                                locale
                                    .tr(
                                        "Add to the task for the running step and every step after it",
                                        "给正在运行的步骤以及后续所有步骤补充要求",
                                        "為正在執行的步驟與後續所有步驟補充要求",
                                    )
                                    .to_string(),
                            )
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(12.5))
                            .text_color(theme.fg)
                            .w_full()
                            .on_change(move |v: &str| followup_text.set(v.to_string()))
                            .on_submit(move |v: &str| {
                                let trimmed = v.trim().to_string();
                                if !trimmed.is_empty() {
                                    followup_text.set(String::new());
                                    enter_bridge
                                        .send(WorkflowNshCommand::SubmitFollowup(trimmed));
                                }
                            }),
                    ),
                )
                .child(accent_cta_btn(
                    locale.tr("Append", "追加要求", "追加要求"),
                    Some(icons::sparkles()),
                    !can_send,
                    30.0,
                    theme,
                    move || {
                        let current = followup_text.get_untracked();
                        let trimmed = current.trim().to_string();
                        if !trimmed.is_empty() {
                            followup_text.set(String::new());
                            submit_bridge.send(WorkflowNshCommand::SubmitFollowup(trimmed));
                        }
                    },
                )),
        )
        .child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .px(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(
                            svg(icons::git_branch())
                                .size(px(12.0))
                                .flex_shrink_0()
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(snap.workspace_label.clone())
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                )
                .child(
                    text(
                        locale
                            .tr(
                                "Adding doesn't advance the flow",
                                "追加要求不会打断或提前推进流程",
                                "追加要求不會中斷或提前推進流程",
                            )
                            .to_string(),
                    )
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
                ),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_step_inspector(
    snap: &WorkflowNshSnapshot,
    insp: &WorkflowInspectorSnapshot,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
    edit_title: Signal<String>,
    edit_kind: Signal<AutomationNodeKind>,
    edit_provider: Signal<ProviderKind>,
    edit_body: Signal<String>,
) -> AnyElement {
    let close_bridge = bridge.clone();
    let save_bridge = bridge.clone();
    let retry_bridge = bridge.clone();
    let delete_bridge = bridge.clone();

    let node_id_save = insp.node_id.clone();
    let node_id_retry = insp.node_id.clone();
    let node_id_delete = insp.node_id.clone();

    let kinds: [(AutomationNodeKind, &str); 5] = [
        (
            AutomationNodeKind::AgentPrompt,
            locale.tr("Agent", "Agent", "Agent"),
        ),
        (
            AutomationNodeKind::ApprovalGate,
            locale.tr("Approval", "人工把关", "人工把關"),
        ),
        (
            AutomationNodeKind::TerminalCheck,
            locale.tr("Terminal", "终端校验", "終端校驗"),
        ),
        (AutomationNodeKind::GitCheck, "Git"),
        (
            AutomationNodeKind::FileCheck,
            locale.tr("File", "文件", "檔案"),
        ),
    ];

    let cur_kind = edit_kind.get();
    let mut kind_chips = view().flex_row().flex_wrap().gap(px(6.0));
    for (k, lbl) in kinds {
        let active = cur_kind == k;
        kind_chips = kind_chips.child(secondary_btn(
            lbl,
            None,
            false,
            active,
            26.0,
            theme,
            move || edit_kind.set(k),
        ));
    }

    let providers: [(ProviderKind, &str, &str); 3] = [
        (ProviderKind::Claude, "claude", "Claude"),
        (ProviderKind::Codex, "codex", "Codex"),
        (ProviderKind::Acp, "acp", "ACP"),
    ];
    let cur_provider = edit_provider.get();
    let mut provider_row = view().flex_row().gap(px(6.0));
    for (prov, slug, lbl) in providers {
        let active = cur_provider == prov;
        let bg = if active {
            with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.13 })
        } else {
            theme.tile_surface
        };
        let border = if active {
            with_alpha(theme.primary, 0.5)
        } else {
            theme.control_border
        };
        provider_row = provider_row.child(
            button()
                .on_press(move || edit_provider.set(prov))
                .flex_1()
                .h(px(30.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .bg(bg)
                .border_1()
                .border_color(border)
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .child(icons::agent_brand_logo(
                    slug,
                    false,
                    13.0,
                    theme.fg,
                    theme.primary,
                ))
                .child(
                    text(lbl.to_string())
                        .text_size(px(11.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active { theme.primary } else { theme.fg }),
                ),
        );
    }

    let mut form = view()
        .flex_col()
        .w_full()
        .p(px(14.0))
        .gap(px(14.0))
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(locale.tr("Step title", "步骤名称", "步驟名稱").to_string())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                )
                .child(text_field(
                    move || edit_title.get(),
                    locale.tr("Step title", "步骤名称", "步驟名稱"),
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| edit_title.set(v),
                )),
        )
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(locale.tr("Step type", "步骤类型", "步驟類型").to_string())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                )
                .child(kind_chips),
        );

    if cur_kind == AutomationNodeKind::AgentPrompt {
        form = form.child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(
                        locale
                            .tr("Assigned Agent", "执行 Agent", "執行 Agent")
                            .to_string(),
                    )
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
                )
                .child(provider_row),
        );
    }

    form = form
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(
                        locale
                            .tr(
                                "Instructions / check rule",
                                "步骤指令 / 校验规则",
                                "步驟指令 / 校驗規則",
                            )
                            .to_string(),
                    )
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
                )
                .child(multiline_field(
                    move || edit_body.get(),
                    locale.tr(
                        "Prompt, approval criteria, or command preview",
                        "填写这一步的提示词、把关标准或校验命令",
                        "填寫這一步的提示詞、把關標準或校驗命令",
                    ),
                    false,
                    112.0,
                    true,
                    theme,
                    move |v| edit_body.set(v),
                )),
        )
        .child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(theme.tile_border)
                .child(
                    view()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            text(
                                locale
                                    .tr(
                                        "Retry loopback edge",
                                        "失败打回重做循环",
                                        "失敗退回重做迴圈",
                                    )
                                    .to_string(),
                            )
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(
                                locale
                                    .tr(
                                        "Loop back to previous step on failure",
                                        "审查不通过时自动打回上一步",
                                        "審查不通過時自動退回上一步",
                                    )
                                    .to_string(),
                            )
                            .text_size(px(10.5))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(outline_action_btn(
                    if insp.has_retry_loop {
                        locale.tr("Enabled", "已开启", "已開啟")
                    } else {
                        locale.tr("Enable", "开启", "開啟")
                    },
                    Some(icons::rotate_ccw()),
                    snap.mutating,
                    26.0,
                    theme,
                    move || {
                        retry_bridge
                            .send(WorkflowNshCommand::ToggleRetryLoop(node_id_retry.clone()))
                    },
                )),
        );

    if let Some(sid) = insp.session_id.clone() {
        let open_bridge = bridge;
        form = form.child(outline_action_btn(
            locale.tr("Open step session", "打开该步会话", "開啟該步會話"),
            Some(icons::message_square()),
            false,
            32.0,
            theme,
            move || open_bridge.send(WorkflowNshCommand::OpenStepSession(sid.clone())),
        ));
    }

    view()
        .flex_col()
        .w(px(INSPECTOR_WIDTH))
        .h_full()
        .flex_shrink_0()
        .bg(theme.card_surface)
        .border_l_1()
        .border_color(theme.divider_border)
        .child(
            view()
                .flex_row()
                .w_full()
                .h(px(52.0))
                .px(px(14.0))
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(theme.divider_border)
                .child(
                    text(
                        locale
                            .tr("Step Inspector", "步骤检查器", "步驟檢查器")
                            .to_string(),
                    )
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    26.0,
                    14.0,
                    theme.fg_muted,
                    false,
                    theme,
                    move || close_bridge.send(WorkflowNshCommand::ToggleInspector(false)),
                )),
        )
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(form))
        .child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .p(px(12.0))
                .border_t_1()
                .border_color(theme.divider_border)
                .child(danger_btn(
                    locale.tr("Remove", "移除", "移除"),
                    Some(icons::trash()),
                    false,
                    snap.mutating || !insp.can_delete,
                    30.0,
                    theme,
                    move || {
                        delete_bridge.send(WorkflowNshCommand::DeleteStep(node_id_delete.clone()))
                    },
                ))
                .child(accent_cta_btn(
                    locale.tr("Save step", "保存修改", "儲存變更"),
                    Some(icons::check()),
                    snap.mutating,
                    30.0,
                    theme,
                    move || {
                        save_bridge.send(WorkflowNshCommand::SaveInspector {
                            node_id: node_id_save.clone(),
                            title: edit_title.get_untracked(),
                            kind: edit_kind.get_untracked(),
                            provider: edit_provider.get_untracked(),
                            body: edit_body.get_untracked(),
                        });
                    },
                )),
        )
        .into_element()
}

fn localized_node_subtitle(node: &FlowchartNodeLayout, locale: NshLocale) -> String {
    match node.kind {
        AutomationNodeKind::ApprovalGate => locale
            .tr(
                "Human gate · You see it",
                "人工把关节点 · 等你确认",
                "人工把關節點 · 等你確認",
            )
            .to_string(),
        AutomationNodeKind::TerminalCheck => locale
            .tr("Verification check", "命令校验步骤", "命令校驗步驟")
            .to_string(),
        AutomationNodeKind::GitCheck => locale
            .tr("Git policy check", "Git 状态校验", "Git 狀態校驗")
            .to_string(),
        AutomationNodeKind::FileCheck => locale
            .tr("Workspace file check", "文件规则校验", "檔案規則校驗")
            .to_string(),
        AutomationNodeKind::AgentPrompt => match node.provider_kind {
            Some(ProviderKind::Claude) => "Claude Code".to_string(),
            Some(ProviderKind::Codex) => "Codex".to_string(),
            Some(ProviderKind::Acp) => "ACP Agent".to_string(),
            None => locale
                .tr("Auto-assigned agent", "启动时自动分配", "啟動時自動分配")
                .to_string(),
        },
    }
}

fn localized_node_status(
    node: &FlowchartNodeLayout,
    theme: NshTheme,
    locale: NshLocale,
) -> (Hsla, String) {
    let dur = node
        .duration_label
        .as_deref()
        .map(|d| format!(" · {d}"))
        .unwrap_or_default();
    match node.status {
        WorkflowNodeStatus::Succeeded => (
            theme.success,
            format!("{}{dur}", locale.tr("Done", "已完成", "已完成")),
        ),
        WorkflowNodeStatus::Running => (
            theme.primary,
            format!("{}{dur}", locale.tr("Running", "运行中", "執行中")),
        ),
        WorkflowNodeStatus::WaitingForApproval => (
            theme.warning,
            locale
                .tr("Waiting for you", "等你把关", "等你把關")
                .to_string(),
        ),
        WorkflowNodeStatus::Failed => (
            theme.danger,
            locale.tr("Failed", "失败", "失敗").to_string(),
        ),
        WorkflowNodeStatus::Queued => (
            theme.info,
            locale.tr("Queued", "排队中", "排隊中").to_string(),
        ),
        WorkflowNodeStatus::Skipped => (
            theme.fg_muted,
            locale.tr("Skipped", "已跳过", "已略過").to_string(),
        ),
        WorkflowNodeStatus::Canceled => (
            theme.fg_muted,
            locale.tr("Canceled", "已取消", "已取消").to_string(),
        ),
        WorkflowNodeStatus::NotStarted => (
            theme.fg_muted,
            locale.tr("Not started", "未开始", "未開始").to_string(),
        ),
    }
}

fn localize_edge_label(raw: &str, locale: NshLocale) -> String {
    if raw.eq_ignore_ascii_case("Approved") {
        locale.tr("Approved", "已批准", "已核准").to_string()
    } else if raw.contains("up to 3") {
        locale
            .tr(
                "Changes needed · up to 3",
                "需修改 · 最多 3 次",
                "需修改 · 最多 3 次",
            )
            .to_string()
    } else {
        raw.to_string()
    }
}
