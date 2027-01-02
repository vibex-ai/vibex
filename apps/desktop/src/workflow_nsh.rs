//! Native Shell (`nsh` + `vibex-nsh-ui`) view for Visual Heterogeneous
//! Multi-Agent Workflows (`WorkflowNshRoot`).
//!
//! Renders a three-tier tonal workbench:
//! - Left workflow rail with blank creation, brief-to-workflow generation,
//!   JSON import, duplication, live run indicators, and 3 curated templates
//! - Center stage with `Flowchart | Timeline | History` tabs, inline workflow
//!   metadata/workspace/schedule settings strip, hardware-accelerated canvas
//!   with smooth Bezier forward curves & dashed right-gutter retry loops,
//!   in-place approval controls on waiting cards, floating zoom/layout bar,
//!   and bottom task-input / mid-flight follow-up bar
//! - Collapsible right Step Inspector with full normal-session-parity Agent,
//!   Profile/Route, Model, Reasoning Effort, Mode, and user-controlled Safety
//!   (including YOLO / BypassAll) configuration, plus topology & retry controls.

use std::f32::consts::TAU;
use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::{
    canvas::{LineCap, LineJoin},
    element::ImageSrc,
    prelude::*,
};
use vibex_core::{
    AgentSessionSafety, AutomationGraphId, AutomationNodeId, AutomationNodeKind, AutomationRunId,
    AutomationRunStatus, AutomationRunTrigger, PermissionMode, ProjectId, ProviderKind, RequestId,
    SessionRuntimeSelection, VibexSessionId, WorkspaceId, WorkspaceMode,
};
use vibex_nsh_ui::{
    DropdownOption, NshBridge, NshLocale, NshTheme, NshThemePalette, NshUiAppearance, SegmentItem,
    accent_cta_btn, apply_ui_font, danger_btn, empty_state, ghost_btn, icon_btn, icons, mix_hsla,
    multiline_field, muted_pill, outline_action_btn, secondary_btn, segmented_control,
    select_dropdown, status_pill, text_field, use_bridge_snapshot, with_alpha,
};
use vibex_ui::{
    FlowchartEdgeLayout, FlowchartLayout, FlowchartNodeLayout, WorkflowEdgeVisualKind,
    WorkflowNodeStatus, WorkflowTemplateKind, format_step_duration,
    format_workflow_progress_fraction,
};

const RAIL_WIDTH: f32 = 262.0;
const INSPECTOR_WIDTH: f32 = 344.0;

/// Display mode for the main stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkflowNshViewMode {
    #[default]
    Flowchart,
    Timeline,
    History,
}

/// User-controlled permission/safety posture for a workflow Agent step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkflowSafetyPreset {
    AskOnRisk,
    #[default]
    WorkspaceWrite,
    AutoEdit,
    YoloBypassAll,
}

impl WorkflowSafetyPreset {
    pub const ALL: [Self; 4] = [
        Self::AskOnRisk,
        Self::WorkspaceWrite,
        Self::AutoEdit,
        Self::YoloBypassAll,
    ];

    pub fn from_safety(safety: Option<&AgentSessionSafety>) -> Self {
        let Some(s) = safety else {
            return Self::WorkspaceWrite;
        };
        if s.bypass_all_permissions || s.permission_mode == PermissionMode::BypassAll {
            return Self::YoloBypassAll;
        }
        match s.permission_mode {
            PermissionMode::AskOnRisk => Self::AskOnRisk,
            PermissionMode::WorkspaceWrite if !s.ask_on_risk => Self::AutoEdit,
            PermissionMode::WorkspaceWrite => Self::WorkspaceWrite,
            PermissionMode::BypassAll => Self::YoloBypassAll,
        }
    }

    pub fn to_safety(self) -> AgentSessionSafety {
        match self {
            Self::AskOnRisk => AgentSessionSafety {
                permission_mode: PermissionMode::AskOnRisk,
                ask_on_risk: true,
                bypass_all_permissions: false,
            },
            Self::WorkspaceWrite => AgentSessionSafety {
                permission_mode: PermissionMode::WorkspaceWrite,
                ask_on_risk: true,
                bypass_all_permissions: false,
            },
            Self::AutoEdit => AgentSessionSafety {
                permission_mode: PermissionMode::WorkspaceWrite,
                ask_on_risk: false,
                bypass_all_permissions: false,
            },
            Self::YoloBypassAll => AgentSessionSafety {
                permission_mode: PermissionMode::BypassAll,
                ask_on_risk: false,
                bypass_all_permissions: true,
            },
        }
    }

    fn label(self, locale: NshLocale) -> &'static str {
        match self {
            Self::AskOnRisk => locale.tr("Ask", "询问风险", "詢問風險"),
            Self::WorkspaceWrite => locale.tr("Safe write", "可写询问", "可寫詢問"),
            Self::AutoEdit => locale.tr("Auto-edit", "自动编辑", "自動編輯"),
            Self::YoloBypassAll => locale.tr("YOLO", "全自动 YOLO", "全自動 YOLO"),
        }
    }
}

/// Schedule preset bound to a workflow via `ScheduledTask`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkflowSchedulePreset {
    #[default]
    Manual,
    EveryHour,
    Every6Hours,
    Daily9Am,
}

impl WorkflowSchedulePreset {
    pub const ALL: [Self; 4] = [
        Self::Manual,
        Self::EveryHour,
        Self::Every6Hours,
        Self::Daily9Am,
    ];

    fn label(self, locale: NshLocale) -> &'static str {
        match self {
            Self::Manual => locale.tr("Manual", "手动触发", "手動觸發"),
            Self::EveryHour => locale.tr("Hourly", "每小时", "每小時"),
            Self::Every6Hours => locale.tr("Every 6h", "每 6 小时", "每 6 小時"),
            Self::Daily9Am => locale.tr("Daily 09:00", "每天 09:00", "每天 09:00"),
        }
    }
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
    pub has_schedule: bool,
}

/// Projected registered Agent entry from the live runtime catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRuntimeAgentItem {
    pub agent_id: String,
    pub label: String,
}

/// Projected selectable Agent/Source/Model combination from the live runtime catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRuntimeOptionItem {
    pub key: String,
    pub agent_id: String,
    pub agent_label: String,
    pub auth_source_label: String,
    pub model_label: String,
    pub selection: SessionRuntimeSelection,
    pub reasoning_efforts: Vec<(String, String)>,
    pub modes: Vec<(String, String)>,
}

/// Selectable workspace option for binding a workflow to a project directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowWorkspaceOption {
    pub project_id: ProjectId,
    pub workspace_id: WorkspaceId,
    pub label: String,
    pub root_path: String,
    pub mode: WorkspaceMode,
}

/// Summary row for one historical workflow run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRunHistoryItem {
    pub run_id: AutomationRunId,
    pub status: AutomationRunStatus,
    pub trigger: AutomationRunTrigger,
    pub input_preview: Option<String>,
    pub error_message: Option<String>,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub is_selected: bool,
}

/// Editable inspector snapshot for the currently selected node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowInspectorSnapshot {
    pub node_id: AutomationNodeId,
    pub title: String,
    pub kind: AutomationNodeKind,
    pub provider: ProviderKind,
    pub runtime_selection: Option<SessionRuntimeSelection>,
    pub safety_preset: WorkflowSafetyPreset,
    pub prompt_body: String,
    pub check_condition: String,
    pub has_retry_loop: bool,
    pub retry_target_id: Option<AutomationNodeId>,
    pub retry_max_retries: u8,
    pub forward_targets: Vec<AutomationNodeId>,
    pub node_choices: Vec<(AutomationNodeId, String)>,
    pub session_id: Option<VibexSessionId>,
    pub output_summary: Option<String>,
    pub error_message: Option<String>,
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
    pub status_notice: Option<String>,
    pub graphs: Vec<WorkflowRailItem>,
    pub selected_graph_id: Option<AutomationGraphId>,
    pub selected_graph_title: Option<String>,
    pub selected_graph_description: Option<String>,
    pub selected_graph_workspace_root: String,
    pub selected_graph_workspace_mode: WorkspaceMode,
    pub selected_graph_schedule: WorkflowSchedulePreset,
    pub latest_run_status: Option<AutomationRunStatus>,
    pub viewing_run_id: Option<AutomationRunId>,
    pub viewing_run_input: Option<String>,
    pub viewing_run_is_latest: bool,
    pub runs_history: Vec<WorkflowRunHistoryItem>,
    pub layout: Option<FlowchartLayout>,
    pub view_mode: WorkflowNshViewMode,
    pub selected_node_id: Option<AutomationNodeId>,
    pub inspector_open: bool,
    pub inspector: Option<WorkflowInspectorSnapshot>,
    pub runtime_agents: Vec<WorkflowRuntimeAgentItem>,
    pub runtime_options: Vec<WorkflowRuntimeOptionItem>,
    pub workspaces: Vec<WorkflowWorkspaceOption>,
    pub zoom: f32,
    pub workspace_label: String,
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
            status_notice: None,
            graphs: Vec::new(),
            selected_graph_id: None,
            selected_graph_title: None,
            selected_graph_description: None,
            selected_graph_workspace_root: ".".to_string(),
            selected_graph_workspace_mode: WorkspaceMode::CurrentCheckout,
            selected_graph_schedule: WorkflowSchedulePreset::Manual,
            latest_run_status: None,
            viewing_run_id: None,
            viewing_run_input: None,
            viewing_run_is_latest: true,
            runs_history: Vec::new(),
            layout: None,
            view_mode: WorkflowNshViewMode::Flowchart,
            selected_node_id: None,
            inspector_open: false,
            inspector: None,
            runtime_agents: Vec::new(),
            runtime_options: Vec::new(),
            workspaces: Vec::new(),
            zoom: 1.0,
            workspace_label: ".".to_string(),
        }
    }
}

/// Commands emitted from [`WorkflowNshRoot`] back to [`crate::workflow_flowchart::WorkflowFlowchartView`].
#[derive(Debug, Clone)]
pub enum WorkflowNshCommand {
    SelectGraph(AutomationGraphId),
    CreateBlankWorkflow {
        title: String,
        description: String,
    },
    CreateTemplate(WorkflowTemplateKind),
    DuplicateGraph(AutomationGraphId),
    GenerateFromBrief(String),
    ImportJson(String),
    ExportJson,
    UpdateGraphMeta {
        title: String,
        description: String,
        workspace_root: Option<String>,
        workspace_id: Option<WorkspaceId>,
        project_id: Option<ProjectId>,
        workspace_mode: Option<WorkspaceMode>,
    },
    SetGraphSchedule(WorkflowSchedulePreset),
    ArchiveGraph(AutomationGraphId),
    SetViewMode(WorkflowNshViewMode),
    SelectRun(AutomationRunId),
    Refresh,
    SelectNode(AutomationNodeId),
    ToggleInspector(bool),
    ZoomDelta(f32),
    ZoomReset,
    AddStep,
    InsertStepAfter(AutomationNodeId),
    AddParallelBranch(AutomationNodeId),
    MoveStep {
        node_id: AutomationNodeId,
        move_up: bool,
    },
    NudgeNodePosition {
        node_id: AutomationNodeId,
        dx: i32,
        dy: i32,
    },
    ResetAutoLayout,
    ToggleForwardEdge {
        source_id: AutomationNodeId,
        target_id: AutomationNodeId,
    },
    StartRun {
        input: String,
    },
    RetryRunFromFailed {
        run_id: AutomationRunId,
    },
    ResumeRun {
        note: String,
    },
    CancelRun,
    ApproveWaitingStep {
        session_id: VibexSessionId,
        permission_request_id: RequestId,
        approve: bool,
        note: String,
    },
    OpenStepSession(VibexSessionId),
    SaveInspector {
        node_id: AutomationNodeId,
        title: String,
        kind: AutomationNodeKind,
        provider: ProviderKind,
        runtime_selection: Option<SessionRuntimeSelection>,
        safety_preset: WorkflowSafetyPreset,
        body: String,
        check_condition: String,
    },
    SetRetryLoop {
        node_id: AutomationNodeId,
        target_id: Option<AutomationNodeId>,
        max_retries: u8,
    },
    DeleteStep(AutomationNodeId),
    SubmitFollowup(String),
}

pub type WorkflowNshBridge = NshBridge<Arc<WorkflowNshSnapshot>, WorkflowNshCommand>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RailQuickPanel {
    None,
    NewBlank,
    AiBrief,
    ImportJson,
}

/// Root Native Shell component for the Visual Multi-Agent Workflows workbench.
#[component]
pub fn WorkflowNshRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_bridge_snapshot::<Arc<WorkflowNshSnapshot>, WorkflowNshCommand>();

    // Left rail creation / AI generator / import buffers.
    let rail_panel = signal(RailQuickPanel::None);
    let new_wf_title = signal(String::new());
    let new_wf_desc = signal(String::new());
    let ai_brief_text = signal(String::new());
    let import_json_text = signal(String::new());

    // Graph metadata strip buffers (synced on selected graph change).
    let settings_open = signal(false);
    let synced_graph_key = stored(String::new());
    let graph_title_buf = signal(String::new());
    let graph_desc_buf = signal(String::new());
    let graph_ws_root_buf = signal(String::new());
    let graph_ws_mode_buf = signal(WorkspaceMode::CurrentCheckout);

    // Step inspector editing buffers (synced whenever selected node changes).
    let synced_node_key = stored(String::new());
    let edit_title = signal(String::new());
    let edit_kind = signal(AutomationNodeKind::AgentPrompt);
    let edit_provider = signal(ProviderKind::Claude);
    let edit_agent_id = signal(String::new());
    let edit_runtime_selection = signal(Option::<SessionRuntimeSelection>::None);
    let edit_safety = signal(WorkflowSafetyPreset::WorkspaceWrite);
    let edit_body = signal(String::new());
    let edit_check_cond = signal(String::new());

    // Bottom task-input / mid-flight follow-up bar & approval note.
    let bottom_input_text = signal(String::new());
    let approval_note_text = signal(String::new());

    // Shared dropdown state for searchable select_dropdown popovers.
    let open_dropdown = signal(Option::<String>::None);
    let dropdown_search = signal(String::new());

    effect(move || {
        snapshot.with(|snap| {
            if let Some(gid) = &snap.selected_graph_id {
                let gkey = format!(
                    "{}:{}:{}:{}",
                    gid.as_str(),
                    snap.selected_graph_title.as_deref().unwrap_or(""),
                    snap.selected_graph_workspace_root,
                    snap.selected_graph_workspace_mode as u8
                );
                let g_changed = synced_graph_key.with(|slot| {
                    if *slot == gkey {
                        false
                    } else {
                        *slot = gkey;
                        true
                    }
                });
                if g_changed {
                    graph_title_buf.set(snap.selected_graph_title.clone().unwrap_or_default());
                    graph_desc_buf.set(snap.selected_graph_description.clone().unwrap_or_default());
                    graph_ws_root_buf.set(snap.selected_graph_workspace_root.clone());
                    graph_ws_mode_buf.set(snap.selected_graph_workspace_mode);
                }
            }

            if let Some(insp) = &snap.inspector {
                let sel_fp = insp
                    .runtime_selection
                    .as_ref()
                    .map(|s| {
                        format!(
                            "{}:{}:{}:{}",
                            s.agent_id.as_str(),
                            s.model_id().unwrap_or(""),
                            s.reasoning_effort.as_deref().unwrap_or(""),
                            s.mode_id.as_deref().unwrap_or("")
                        )
                    })
                    .unwrap_or_default();
                let key = format!(
                    "{}:{}:{}:{}:{}:{}:{}:{}",
                    insp.node_id.as_str(),
                    insp.title,
                    insp.kind as u8,
                    insp.provider,
                    insp.safety_preset as u8,
                    sel_fp,
                    insp.prompt_body.len(),
                    insp.check_condition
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
                    let agent_slug = insp
                        .runtime_selection
                        .as_ref()
                        .map(|s| s.agent_id.as_str().to_string())
                        .unwrap_or_else(|| match insp.provider {
                            ProviderKind::Claude => "claude".to_string(),
                            ProviderKind::Codex => "codex".to_string(),
                            ProviderKind::Acp => "acp".to_string(),
                        });
                    edit_agent_id.set(agent_slug);
                    edit_runtime_selection.set(insp.runtime_selection.clone());
                    edit_safety.set(insp.safety_preset);
                    edit_body.set(insp.prompt_body.clone());
                    edit_check_cond.set(insp.check_condition.clone());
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
            .child(render_left_rail(
                &snap,
                theme,
                locale,
                bridge.clone(),
                rail_panel,
                new_wf_title,
                new_wf_desc,
                ai_brief_text,
                import_json_text,
            ))
            .child(render_main_stage(
                &snap,
                theme,
                locale,
                bridge.clone(),
                settings_open,
                graph_title_buf,
                graph_desc_buf,
                graph_ws_root_buf,
                graph_ws_mode_buf,
                edit_title,
                edit_kind,
                edit_provider,
                edit_agent_id,
                edit_runtime_selection,
                edit_safety,
                edit_body,
                edit_check_cond,
                bottom_input_text,
                approval_note_text,
                open_dropdown,
                dropdown_search,
            ));

        apply_ui_font(root, &snap.appearance).into_element()
    })
}

#[allow(clippy::too_many_arguments)]
fn render_left_rail(
    snap: &WorkflowNshSnapshot,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
    rail_panel: Signal<RailQuickPanel>,
    new_wf_title: Signal<String>,
    new_wf_desc: Signal<String>,
    ai_brief_text: Signal<String>,
    import_json_text: Signal<String>,
) -> AnyElement {
    let mut list = view().flex_col().w_full().gap(px(4.0)).p(px(10.0));

    let active_panel = rail_panel.get();
    if active_panel != RailQuickPanel::None {
        list = list.child(render_rail_quick_panel(
            active_panel,
            snap.mutating,
            theme,
            locale,
            bridge.clone(),
            rail_panel,
            new_wf_title,
            new_wf_desc,
            ai_brief_text,
            import_json_text,
        ));
    }

    if snap.graphs.is_empty() {
        list = list.child(
            view().px(px(10.0)).py(px(14.0)).child(
                text(
                    locale
                        .tr(
                            "No workflows yet. Create a blank workflow, generate one from a brief, or pick a template below.",
                            "还没有工作流，可点上方「新建」「AI 生成」，或点下方模板一键创建。",
                            "還沒有工作流，可點上方「新增」「AI 產生」，或點下方範本一鍵建立。",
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
            let dup_bridge = bridge.clone();
            let dup_id = item.id.clone();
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

            let mut meta_parts = vec![format!(
                "{} {}",
                item.step_count,
                locale.tr("steps", "步", "步")
            )];
            if item.has_cross_agent {
                meta_parts.push(locale.tr("Cross-agent", "异构", "異構").to_string());
            }
            if item.has_schedule {
                meta_parts.push(locale.tr("Scheduled", "定时", "定時").to_string());
            }
            let subtitle = meta_parts.join(" · ");

            let row = button()
                .on_press(move || {
                    select_bridge.send(WorkflowNshCommand::SelectGraph(select_id.clone()));
                })
                .w_full()
                .px(px(9.0))
                .py(px(8.0))
                .rounded(px(9.0))
                .bg(row_bg)
                .border_1()
                .border_color(border_color)
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .transition_colors()
                .duration(120.0)
                .ease_out()
                .hover(move |s| s.bg(row_hover))
                .child(
                    view()
                        .size(px(26.0))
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
                        .child(svg(icons::route()).size(px(13.0)).text_color(if selected {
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
                                .gap(px(5.0))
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
                                .text_size(px(10.5))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                )
                .child(icon_btn(
                    icons::copy(),
                    22.0,
                    12.0,
                    theme.fg_muted,
                    snap.mutating,
                    theme,
                    move || {
                        dup_bridge.send(WorkflowNshCommand::DuplicateGraph(dup_id.clone()));
                    },
                ))
                .child(icon_btn(
                    icons::archive(),
                    22.0,
                    12.0,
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
                "功能开发 (Claude + Codex)",
                "功能開發 (Claude + Codex)",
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
        .gap(px(5.0))
        .p(px(11.0))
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
                .h(px(30.0))
                .px(px(9.0))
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
                .px(px(12.0))
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .border_b_1()
                .border_color(theme.divider_border)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .child(
                            text(locale.tr("Workflows", "工作流", "工作流").to_string())
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(muted_pill(snap.graphs.len().to_string(), true, theme)),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .flex_shrink_0()
                        .child(icon_btn(
                            icons::plus(),
                            26.0,
                            14.0,
                            if active_panel == RailQuickPanel::NewBlank {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            },
                            snap.mutating,
                            theme,
                            move || {
                                rail_panel.set(if active_panel == RailQuickPanel::NewBlank {
                                    RailQuickPanel::None
                                } else {
                                    RailQuickPanel::NewBlank
                                });
                            },
                        ))
                        .child(icon_btn(
                            icons::sparkles(),
                            26.0,
                            13.0,
                            if active_panel == RailQuickPanel::AiBrief {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            },
                            snap.mutating,
                            theme,
                            move || {
                                rail_panel.set(if active_panel == RailQuickPanel::AiBrief {
                                    RailQuickPanel::None
                                } else {
                                    RailQuickPanel::AiBrief
                                });
                            },
                        ))
                        .child(icon_btn(
                            icons::import(),
                            26.0,
                            13.0,
                            if active_panel == RailQuickPanel::ImportJson {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            },
                            snap.mutating,
                            theme,
                            move || {
                                rail_panel.set(if active_panel == RailQuickPanel::ImportJson {
                                    RailQuickPanel::None
                                } else {
                                    RailQuickPanel::ImportJson
                                });
                            },
                        )),
                ),
        )
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(list))
        .child(tpl_col)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_rail_quick_panel(
    panel: RailQuickPanel,
    mutating: bool,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
    rail_panel: Signal<RailQuickPanel>,
    new_wf_title: Signal<String>,
    new_wf_desc: Signal<String>,
    ai_brief_text: Signal<String>,
    import_json_text: Signal<String>,
) -> AnyElement {
    let mut card = view()
        .flex_col()
        .w_full()
        .p(px(10.0))
        .mb(px(6.0))
        .gap(px(8.0))
        .rounded(px(10.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border);

    match panel {
        RailQuickPanel::NewBlank => {
            let create_bridge = bridge;
            card = card
                .child(
                    text(
                        locale
                            .tr("New blank workflow", "新建空白工作流", "新增空白工作流")
                            .to_string(),
                    )
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(text_field(
                    move || new_wf_title.get(),
                    locale.tr("Workflow name", "输入工作流名称", "輸入工作流名稱"),
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| new_wf_title.set(v),
                ))
                .child(text_field(
                    move || new_wf_desc.get(),
                    locale.tr("Optional description", "可选说明", "可選說明"),
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| new_wf_desc.set(v),
                ))
                .child(
                    view()
                        .flex_row()
                        .justify_end()
                        .gap(px(6.0))
                        .child(ghost_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            26.0,
                            theme,
                            move || rail_panel.set(RailQuickPanel::None),
                        ))
                        .child(accent_cta_btn(
                            locale.tr("Create", "创建", "建立"),
                            Some(icons::plus()),
                            mutating,
                            26.0,
                            theme,
                            move || {
                                let title = new_wf_title.get_untracked();
                                let desc = new_wf_desc.get_untracked();
                                new_wf_title.set(String::new());
                                new_wf_desc.set(String::new());
                                rail_panel.set(RailQuickPanel::None);
                                create_bridge.send(WorkflowNshCommand::CreateBlankWorkflow {
                                    title,
                                    description: desc,
                                });
                            },
                        )),
                );
        }
        RailQuickPanel::AiBrief => {
            let gen_bridge = bridge;
            card = card
                .child(
                    text(
                        locale
                            .tr(
                                "Generate from brief",
                                "一句话生成工作流",
                                "一句話產生工作流",
                            )
                            .to_string(),
                    )
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(multiline_field(
                    move || ai_brief_text.get(),
                    locale.tr(
                        "e.g. Parallel security & code review with approval gate and tests",
                        "例如：先人工把关，再并行安全审查并打回重做，最后跑测试校验",
                        "例如：先人工把關，再並行安全審查並退回重做，最後跑測試校驗",
                    ),
                    false,
                    74.0,
                    true,
                    theme,
                    move |v| ai_brief_text.set(v),
                ))
                .child(
                    view()
                        .flex_row()
                        .justify_end()
                        .gap(px(6.0))
                        .child(ghost_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            26.0,
                            theme,
                            move || rail_panel.set(RailQuickPanel::None),
                        ))
                        .child(accent_cta_btn(
                            locale.tr("Generate", "生成", "產生"),
                            Some(icons::sparkles()),
                            mutating,
                            26.0,
                            theme,
                            move || {
                                let brief = ai_brief_text.get_untracked();
                                if !brief.trim().is_empty() {
                                    ai_brief_text.set(String::new());
                                    rail_panel.set(RailQuickPanel::None);
                                    gen_bridge.send(WorkflowNshCommand::GenerateFromBrief(brief));
                                }
                            },
                        )),
                );
        }
        RailQuickPanel::ImportJson => {
            let imp_bridge = bridge;
            card = card
                .child(
                    text(
                        locale
                            .tr("Import workflow JSON", "导入工作流 JSON", "匯入工作流 JSON")
                            .to_string(),
                    )
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
                )
                .child(multiline_field(
                    move || import_json_text.get(),
                    locale.tr(
                        "Paste exported workflow JSON",
                        "粘贴导出的工作流 JSON",
                        "貼上匯出的工作流 JSON",
                    ),
                    false,
                    82.0,
                    true,
                    theme,
                    move |v| import_json_text.set(v),
                ))
                .child(
                    view()
                        .flex_row()
                        .justify_end()
                        .gap(px(6.0))
                        .child(ghost_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            26.0,
                            theme,
                            move || rail_panel.set(RailQuickPanel::None),
                        ))
                        .child(accent_cta_btn(
                            locale.tr("Import", "导入", "匯入"),
                            Some(icons::import()),
                            mutating,
                            26.0,
                            theme,
                            move || {
                                let raw = import_json_text.get_untracked();
                                if !raw.trim().is_empty() {
                                    import_json_text.set(String::new());
                                    rail_panel.set(RailQuickPanel::None);
                                    imp_bridge.send(WorkflowNshCommand::ImportJson(raw));
                                }
                            },
                        )),
                );
        }
        RailQuickPanel::None => {}
    }

    card.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_main_stage(
    snap: &WorkflowNshSnapshot,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
    settings_open: Signal<bool>,
    graph_title_buf: Signal<String>,
    graph_desc_buf: Signal<String>,
    graph_ws_root_buf: Signal<String>,
    graph_ws_mode_buf: Signal<WorkspaceMode>,
    edit_title: Signal<String>,
    edit_kind: Signal<AutomationNodeKind>,
    edit_provider: Signal<ProviderKind>,
    edit_agent_id: Signal<String>,
    edit_runtime_selection: Signal<Option<SessionRuntimeSelection>>,
    edit_safety: Signal<WorkflowSafetyPreset>,
    edit_body: Signal<String>,
    edit_check_cond: Signal<String>,
    bottom_input_text: Signal<String>,
    approval_note_text: Signal<String>,
    open_dropdown: Signal<Option<String>>,
    dropdown_search: Signal<String>,
) -> AnyElement {
    let Some(layout) = snap.layout.as_ref() else {
        let create_tpl_bridge = bridge.clone();
        let create_blank_bridge = bridge;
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
                            "Orchestrate any Agent, Model, parallel reviews, human approval gates, and terminal/git/file checks with retry loops and user-controlled safety.",
                            "在一张实时流程图里自由编排任意 Agent、模型、并行审查、人工把关与命令/Git/文件校验，支持打回循环与自控权限模式。",
                            "在一張即時流程圖裡自由編排任意 Agent、模型、並行審查、人工把關與命令/Git/檔案校驗，支援退回迴圈與自控權限模式。",
                        )
                        .to_string(),
                ),
                Some(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(outline_action_btn(
                            locale.tr("New blank workflow", "新建空白工作流", "新增空白工作流"),
                            Some(icons::plus()),
                            snap.mutating,
                            34.0,
                            theme,
                            move || {
                                create_blank_bridge.send(WorkflowNshCommand::CreateBlankWorkflow {
                                    title: locale
                                        .tr("My workflow", "我的工作流", "我的工作流")
                                        .to_string(),
                                    description: String::new(),
                                });
                            },
                        ))
                        .child(accent_cta_btn(
                            locale.tr(
                                "Create Feature Development Workflow",
                                "创建「功能开发 + 交叉审查」模板",
                                "建立「功能開發 + 交叉審查」範本",
                            ),
                            Some(icons::sparkles()),
                            snap.mutating,
                            34.0,
                            theme,
                            move || {
                                create_tpl_bridge.send(WorkflowNshCommand::CreateTemplate(
                                    WorkflowTemplateKind::FeatureDevelopment,
                                ));
                            },
                        ))
                        .into_element(),
                ),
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
                    settings_open,
                    bottom_input_text,
                    approval_note_text,
                ))
                .children(settings_open.get().then(|| {
                    render_workflow_settings_strip(
                        snap,
                        theme,
                        locale,
                        bridge.clone(),
                        settings_open,
                        graph_title_buf,
                        graph_desc_buf,
                        graph_ws_root_buf,
                        graph_ws_mode_buf,
                        open_dropdown,
                        dropdown_search,
                    )
                }))
                .children(snap.error.as_ref().map(|err| {
                    view()
                        .mx(px(16.0))
                        .mt(px(8.0))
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
                .children(snap.status_notice.as_ref().map(|note| {
                    view()
                        .mx(px(16.0))
                        .mt(px(8.0))
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .bg(with_alpha(theme.success, 0.12))
                        .border_1()
                        .border_color(with_alpha(theme.success, 0.3))
                        .child(
                            text(note.clone())
                                .text_size(px(12.0))
                                .text_color(theme.success),
                        )
                        .into_element()
                }))
                .child(match snap.view_mode {
                    WorkflowNshViewMode::Flowchart => render_flowchart_stage(
                        snap,
                        layout,
                        theme,
                        locale,
                        bridge.clone(),
                        approval_note_text,
                    ),
                    WorkflowNshViewMode::Timeline => render_timeline_stage(
                        snap,
                        layout,
                        theme,
                        locale,
                        bridge.clone(),
                        approval_note_text,
                    ),
                    WorkflowNshViewMode::History => {
                        render_history_stage(snap, theme, locale, bridge.clone())
                    }
                })
                .child(render_bottom_bar(
                    snap,
                    theme,
                    locale,
                    bridge.clone(),
                    bottom_input_text,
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
            edit_agent_id,
            edit_runtime_selection,
            edit_safety,
            edit_body,
            edit_check_cond,
            open_dropdown,
            dropdown_search,
        ));
    }

    stage_row.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_top_toolbar(
    snap: &WorkflowNshSnapshot,
    layout: &FlowchartLayout,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
    settings_open: Signal<bool>,
    bottom_input_text: Signal<String>,
    approval_note_text: Signal<String>,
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

    let run_active = snap.viewing_run_is_latest
        && matches!(
            snap.latest_run_status,
            Some(AutomationRunStatus::Running | AutomationRunStatus::Queued)
        );
    let waiting_approval = snap.viewing_run_is_latest
        && snap.latest_run_status == Some(AutomationRunStatus::WaitingForApproval);

    let mode_bridge = bridge.clone();
    let add_bridge = bridge.clone();
    let run_bridge = bridge.clone();
    let refresh_bridge = bridge.clone();
    let insp_bridge = bridge;
    let inspector_open = snap.inspector_open;
    let is_settings_open = settings_open.get();

    // Never disable Stop while a run is active.
    let run_button = if run_active {
        danger_btn(
            locale.tr("Stop", "停止", "停止"),
            Some(icons::x_circle()),
            false,
            false,
            30.0,
            theme,
            move || run_bridge.send(WorkflowNshCommand::CancelRun),
        )
    } else if waiting_approval {
        accent_cta_btn(
            locale.tr("Resume", "继续", "繼續"),
            Some(icons::play()),
            false,
            30.0,
            theme,
            move || {
                let note = approval_note_text.get_untracked();
                approval_note_text.set(String::new());
                run_bridge.send(WorkflowNshCommand::ResumeRun { note });
            },
        )
    } else {
        accent_cta_btn(
            locale.tr("Run", "运行", "執行"),
            Some(icons::play()),
            snap.mutating,
            30.0,
            theme,
            move || {
                let input = bottom_input_text.get_untracked();
                run_bridge.send(WorkflowNshCommand::StartRun { input });
            },
        )
    };

    view()
        .flex_row()
        .w_full()
        .h(px(52.0))
        .px(px(14.0))
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .border_b_1()
        .border_color(theme.divider_border)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_w(px(0.0))
                .flex_1()
                .child(progress_ring)
                .child(
                    text(title)
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(muted_pill(progress_text, true, theme))
                .children(snap.latest_run_status.map(|st| {
                    let (label, color) = localized_run_status(st, theme, locale);
                    status_pill(label, color, true, theme).into_element()
                }))
                .children(
                    (snap.selected_graph_schedule != WorkflowSchedulePreset::Manual).then(|| {
                        status_pill(
                            snap.selected_graph_schedule.label(locale),
                            theme.info,
                            false,
                            theme,
                        )
                        .into_element()
                    }),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(segmented_control(
                    vec![
                        SegmentItem::text(locale.tr("Flowchart", "流程图", "流程圖")),
                        SegmentItem::text(locale.tr("Timeline", "时间线", "時間線")),
                        SegmentItem::text(locale.tr("History", "历史", "歷史")),
                    ],
                    match snap.view_mode {
                        WorkflowNshViewMode::Flowchart => 0,
                        WorkflowNshViewMode::Timeline => 1,
                        WorkflowNshViewMode::History => 2,
                    },
                    false,
                    30.0,
                    false,
                    theme,
                    move |idx| {
                        let next = match idx {
                            0 => WorkflowNshViewMode::Flowchart,
                            1 => WorkflowNshViewMode::Timeline,
                            _ => WorkflowNshViewMode::History,
                        };
                        mode_bridge.send(WorkflowNshCommand::SetViewMode(next));
                    },
                ))
                .child(icon_btn(
                    icons::sliders(),
                    30.0,
                    14.0,
                    if is_settings_open {
                        theme.primary
                    } else {
                        theme.fg_muted
                    },
                    false,
                    theme,
                    move || settings_open.set(!is_settings_open),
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
                    icons::refresh(),
                    30.0,
                    14.0,
                    theme.fg_muted,
                    false,
                    theme,
                    move || refresh_bridge.send(WorkflowNshCommand::Refresh),
                ))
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

#[allow(clippy::too_many_arguments)]
fn render_workflow_settings_strip(
    snap: &WorkflowNshSnapshot,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
    settings_open: Signal<bool>,
    graph_title_buf: Signal<String>,
    graph_desc_buf: Signal<String>,
    graph_ws_root_buf: Signal<String>,
    graph_ws_mode_buf: Signal<WorkspaceMode>,
    open_dropdown: Signal<Option<String>>,
    dropdown_search: Signal<String>,
) -> AnyElement {
    let save_bridge = bridge.clone();
    let export_bridge = bridge.clone();
    let workspaces_for_save = snap.workspaces.clone();

    let ws_options: Vec<DropdownOption> = snap
        .workspaces
        .iter()
        .map(|ws| {
            DropdownOption::new(ws.root_path.clone(), ws.label.clone())
                .with_detail(ws.root_path.clone())
        })
        .collect();
    let cur_ws_root = graph_ws_root_buf.get();
    let cur_ws_label = snap
        .workspaces
        .iter()
        .find(|w| w.root_path == cur_ws_root)
        .map(|w| w.label.clone())
        .unwrap_or_else(|| cur_ws_root.clone());

    let cur_mode = graph_ws_mode_buf.get();
    let mut sched_row = view().flex_row().items_center().gap(px(4.0));
    for preset in WorkflowSchedulePreset::ALL {
        let sched_bridge = bridge.clone();
        let active = snap.selected_graph_schedule == preset;
        sched_row = sched_row.child(secondary_btn(
            preset.label(locale),
            None,
            snap.mutating,
            active,
            26.0,
            theme,
            move || sched_bridge.send(WorkflowNshCommand::SetGraphSchedule(preset)),
        ));
    }

    view()
        .flex_col()
        .w_full()
        .px(px(16.0))
        .py(px(12.0))
        .gap(px(10.0))
        .bg(theme.card_surface)
        .border_b_1()
        .border_color(theme.divider_border)
        .child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .gap(px(10.0))
                .child(view().flex_1().min_w(px(0.0)).child(text_field(
                    move || graph_title_buf.get(),
                    locale.tr("Workflow title", "工作流名称", "工作流名稱"),
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| graph_title_buf.set(v),
                )))
                .child(view().flex_1().min_w(px(0.0)).child(text_field(
                    move || graph_desc_buf.get(),
                    locale.tr("Workflow description", "工作流说明", "工作流說明"),
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| graph_desc_buf.set(v),
                )))
                .child(outline_action_btn(
                    locale.tr("Export JSON", "导出 JSON", "匯出 JSON"),
                    Some(icons::download()),
                    false,
                    30.0,
                    theme,
                    move || export_bridge.send(WorkflowNshCommand::ExportJson),
                ))
                .child(accent_cta_btn(
                    locale.tr("Save", "保存", "儲存"),
                    Some(icons::check()),
                    snap.mutating,
                    30.0,
                    theme,
                    move || {
                        let root = graph_ws_root_buf.get_untracked();
                        let matched = workspaces_for_save.iter().find(|w| w.root_path == root);
                        save_bridge.send(WorkflowNshCommand::UpdateGraphMeta {
                            title: graph_title_buf.get_untracked(),
                            description: graph_desc_buf.get_untracked(),
                            workspace_root: (!root.trim().is_empty()).then_some(root),
                            workspace_id: matched.map(|w| w.workspace_id.clone()),
                            project_id: matched.map(|w| w.project_id.clone()),
                            workspace_mode: Some(graph_ws_mode_buf.get_untracked()),
                        });
                        settings_open.set(false);
                    },
                )),
        )
        .child(
            view()
                .flex_row()
                .w_full()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(locale.tr("Workspace", "目标项目", "目標專案").to_string())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        )
                        .child(if ws_options.is_empty() {
                            text(cur_ws_label)
                                .text_size(px(11.5))
                                .text_color(theme.fg)
                                .into_element()
                        } else {
                            select_dropdown(
                                "wf_workspace_select",
                                cur_ws_label,
                                &cur_ws_root,
                                ws_options,
                                true,
                                false,
                                210.0,
                                open_dropdown,
                                dropdown_search,
                                locale,
                                theme,
                                move |val| graph_ws_root_buf.set(val),
                            )
                        })
                        .child(segmented_control(
                            vec![
                                SegmentItem::text(locale.tr("Checkout", "当前分支", "目前分支")),
                                SegmentItem::text(locale.tr(
                                    "Worktree",
                                    "独立 Worktree",
                                    "獨立 Worktree",
                                )),
                            ],
                            match cur_mode {
                                WorkspaceMode::CurrentCheckout => 0,
                                WorkspaceMode::VibexWorktree => 1,
                            },
                            false,
                            28.0,
                            false,
                            theme,
                            move |idx| {
                                graph_ws_mode_buf.set(if idx == 0 {
                                    WorkspaceMode::CurrentCheckout
                                } else {
                                    WorkspaceMode::VibexWorktree
                                });
                            },
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            text(locale.tr("Trigger", "触发方式", "觸發方式").to_string())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg_muted),
                        )
                        .child(sched_row),
                ),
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
    approval_note_text: Signal<String>,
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

    for node in &layout.nodes {
        stage = stage.child(render_flowchart_node_card(
            node,
            snap.selected_node_id.as_ref() == Some(&node.node_id),
            snap.viewing_run_is_latest,
            zoom,
            theme,
            locale,
            bridge.clone(),
            approval_note_text,
        ));
    }

    let zoom_out_bridge = bridge.clone();
    let zoom_in_bridge = bridge.clone();
    let zoom_reset_bridge = bridge.clone();
    let layout_reset_bridge = bridge;

    let canvas_plate_bg = mix_hsla(
        theme.canvas_bg,
        theme.fg,
        if theme.dark { 0.018 } else { 0.016 },
    );

    let mut zoom_bar = view()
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
        ));

    if layout.has_custom_positions {
        zoom_bar = zoom_bar.child(ghost_btn(
            locale.tr("Auto layout", "自动排版", "自動排版"),
            None,
            false,
            false,
            24.0,
            theme,
            move || layout_reset_bridge.send(WorkflowNshCommand::ResetAutoLayout),
        ));
    }

    view()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .mx(px(16.0))
        .mt(px(10.0))
        .mb(px(8.0))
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
        .child(zoom_bar)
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

#[allow(clippy::too_many_arguments)]
fn render_flowchart_node_card(
    node: &FlowchartNodeLayout,
    selected: bool,
    is_latest_run: bool,
    zoom: f32,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
    approval_note_text: Signal<String>,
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
        .gap(px(5.0))
        .child(status_pill(
            status_text,
            status_color,
            node.status != WorkflowNodeStatus::NotStarted,
            theme,
        ));

    if let Some(sid) = node.session_id.clone() {
        let open_bridge = bridge.clone();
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
        .p(px(11.0))
        .rounded(px(12.0))
        .bg(card_bg)
        .border_1()
        .border_color(border_col)
        .flex_col()
        .gap(px(6.0))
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
                        .gap(px(2.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    text(node.title.clone())
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .children(node.cross_agent_handoff.then(|| {
                                    view()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(with_alpha(
                                            theme.primary,
                                            if theme.dark { 0.2 } else { 0.12 },
                                        ))
                                        .child(
                                            text(locale.tr("Cross", "交叉", "交叉").to_string())
                                                .text_size(px(9.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.primary),
                                        )
                                        .into_element()
                                }))
                                .children(node.is_yolo.then(|| {
                                    view()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(with_alpha(
                                            theme.warning,
                                            if theme.dark { 0.22 } else { 0.15 },
                                        ))
                                        .child(
                                            text("YOLO".to_string())
                                                .text_size(px(9.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.warning),
                                        )
                                        .into_element()
                                }))
                                .children((node.attempt > 1).then(|| {
                                    muted_pill(format!("#{}", node.attempt), true, theme)
                                })),
                        )
                        .child(
                            text(subtitle)
                                .text_size(px(10.5))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                ),
        )
        .child(footer);

    // In-place approval controls right on the waiting card!
    if is_latest_run
        && node.status == WorkflowNodeStatus::WaitingForApproval
        && let (Some(sid), Some(pid)) =
            (node.session_id.clone(), node.permission_request_id.clone())
    {
        let approve_bridge = bridge.clone();
        let deny_bridge = bridge;
        let sid_a = sid.clone();
        let pid_a = pid.clone();
        card = card.child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .gap(px(6.0))
                .pt(px(2.0))
                .child(accent_cta_btn(
                    locale.tr("Approve", "批准继续", "核准繼續"),
                    Some(icons::check()),
                    false,
                    24.0,
                    theme,
                    move || {
                        let note = approval_note_text.get_untracked();
                        approval_note_text.set(String::new());
                        approve_bridge.send(WorkflowNshCommand::ApproveWaitingStep {
                            session_id: sid_a.clone(),
                            permission_request_id: pid_a.clone(),
                            approve: true,
                            note,
                        });
                    },
                ))
                .child(danger_btn(
                    locale.tr("Deny", "打回", "退回"),
                    Some(icons::x_mark()),
                    false,
                    false,
                    24.0,
                    theme,
                    move || {
                        let note = approval_note_text.get_untracked();
                        approval_note_text.set(String::new());
                        deny_bridge.send(WorkflowNshCommand::ApproveWaitingStep {
                            session_id: sid.clone(),
                            permission_request_id: pid.clone(),
                            approve: false,
                            note,
                        });
                    },
                )),
        );
    }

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
        AutomationNodeKind::AgentPrompt => {
            if let Some(slug) = node.agent_id.as_deref() {
                icons::agent_brand_logo(slug, false, 15.0, theme.fg, theme.primary)
            } else {
                svg(icons::sparkles())
                    .size(px(15.0))
                    .text_color(theme.primary)
                    .into_element()
            }
        }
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
    approval_note_text: Signal<String>,
) -> AnyElement {
    let mut rows = view()
        .flex_col()
        .w_full()
        .max_w(px(780.0))
        .py(px(16.0))
        .px(px(20.0))
        .gap(px(8.0));

    if let Some(task_input) = snap
        .viewing_run_input
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        rows = rows.child(
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(theme.tile_border)
                .child(
                    text(format!(
                        "{}: {}",
                        locale.tr("Task goal", "任务目标", "任務目標"),
                        task_input
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg),
                ),
        );
    }

    for (idx, node) in layout.nodes.iter().enumerate() {
        let selected = snap.selected_node_id.as_ref() == Some(&node.node_id);
        let (status_color, status_text) = localized_node_status(node, theme, locale);
        let subtitle = localized_node_subtitle(node, locale);
        let sel_bridge = bridge.clone();
        let node_id = node.node_id.clone();

        let hover_bg = theme.card_hover_bg;
        let hover_border = theme.card_hover_border;

        let mut detail_col =
            view()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(3.0))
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
                        .children(node.is_yolo.then(|| {
                            status_pill("YOLO", theme.warning, false, theme).into_element()
                        }))
                        .children(
                            (node.attempt > 1)
                                .then(|| muted_pill(format!("#{}", node.attempt), true, theme)),
                        ),
                )
                .child(
                    text(format!("{subtitle} · {}", node.prompt_excerpt))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                );

        if let Some(err) = node.error_message.as_deref() {
            detail_col = detail_col.child(
                text(err.to_string())
                    .text_size(px(11.0))
                    .text_color(theme.danger)
                    .truncate(),
            );
        } else if let Some(out) = node.output_summary.as_deref() {
            let first_line = out.lines().find(|l| !l.trim().is_empty()).unwrap_or(out);
            detail_col = detail_col.child(
                text(first_line.to_string())
                    .text_size(px(11.0))
                    .text_color(theme.fg_secondary)
                    .truncate(),
            );
        }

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
            .child(detail_col)
            .child(status_pill(status_text, status_color, true, theme));

        if snap.viewing_run_is_latest
            && node.status == WorkflowNodeStatus::WaitingForApproval
            && let (Some(sid), Some(pid)) =
                (node.session_id.clone(), node.permission_request_id.clone())
        {
            let approve_bridge = bridge.clone();
            row = row.child(accent_cta_btn(
                locale.tr("Approve", "批准继续", "核准繼續"),
                Some(icons::check()),
                false,
                26.0,
                theme,
                move || {
                    let note = approval_note_text.get_untracked();
                    approval_note_text.set(String::new());
                    approve_bridge.send(WorkflowNshCommand::ApproveWaitingStep {
                        session_id: sid.clone(),
                        permission_request_id: pid.clone(),
                        approve: true,
                        note,
                    });
                },
            ));
        }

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

fn render_history_stage(
    snap: &WorkflowNshSnapshot,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
) -> AnyElement {
    let mut rows = view()
        .flex_col()
        .w_full()
        .max_w(px(780.0))
        .py(px(16.0))
        .px(px(20.0))
        .gap(px(8.0));

    if snap.runs_history.is_empty() {
        rows = rows.child(
            view().py(px(36.0)).flex_row().justify_center().child(
                text(
                    locale
                        .tr(
                            "No run history yet. Click Run to execute this workflow.",
                            "还没有运行记录，点击右上角「运行」即可执行。",
                            "還沒有執行紀錄，點擊右上角「執行」即可啟動。",
                        )
                        .to_string(),
                )
                .text_size(px(12.5))
                .text_color(theme.fg_muted),
            ),
        );
    } else {
        for run in &snap.runs_history {
            let (st_label, st_col) = localized_run_status(run.status, theme, locale);
            let sel_bridge = bridge.clone();
            let sel_id = run.run_id.clone();
            let retry_bridge = bridge.clone();
            let retry_id = run.run_id.clone();
            let dur = run
                .ended_at_ms
                .and_then(|end| format_step_duration(run.started_at_ms, end))
                .unwrap_or_else(|| locale.tr("In progress", "进行中", "進行中").to_string());
            let trigger_str = match run.trigger {
                AutomationRunTrigger::Manual => locale.tr("Manual", "手动", "手動"),
                AutomationRunTrigger::ScheduledTask => locale.tr("Scheduled", "定时", "定時"),
                AutomationRunTrigger::Recovery => locale.tr("Recovery", "恢复", "恢復"),
            };
            let title_text = run
                .input_preview
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| {
                    format!(
                        "{} · {}",
                        trigger_str,
                        run.run_id.as_str().chars().take(18).collect::<String>()
                    )
                });
            let can_retry = matches!(
                run.status,
                AutomationRunStatus::Failed | AutomationRunStatus::Canceled
            );

            let hover_bg = theme.card_hover_bg;
            let hover_border = theme.card_hover_border;
            let mut row = button()
                .on_press(move || sel_bridge.send(WorkflowNshCommand::SelectRun(sel_id.clone())))
                .w_full()
                .p(px(12.0))
                .rounded(px(12.0))
                .bg(if run.is_selected {
                    mix_hsla(
                        theme.card_surface,
                        theme.primary,
                        if theme.dark { 0.08 } else { 0.04 },
                    )
                } else {
                    theme.card_surface
                })
                .border_1()
                .border_color(if run.is_selected {
                    theme.primary
                } else {
                    theme.card_border
                })
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                .child(
                    view()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(3.0))
                        .child(
                            text(title_text)
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(format!(
                                "{trigger_str} · {dur}{}",
                                run.error_message
                                    .as_deref()
                                    .map(|e| format!(" · {e}"))
                                    .unwrap_or_default()
                            ))
                            .text_size(px(11.0))
                            .text_color(if run.error_message.is_some() {
                                theme.danger
                            } else {
                                theme.fg_muted
                            })
                            .truncate(),
                        ),
                )
                .child(status_pill(st_label, st_col, true, theme));

            if can_retry {
                row = row.child(outline_action_btn(
                    locale.tr("Retry failed", "从失败重试", "從失敗重試"),
                    Some(icons::rotate_ccw()),
                    false,
                    26.0,
                    theme,
                    move || {
                        retry_bridge.send(WorkflowNshCommand::RetryRunFromFailed {
                            run_id: retry_id.clone(),
                        })
                    },
                ));
            }

            rows = rows.child(row);
        }
    }

    scroll()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .child(view().w_full().flex_row().justify_center().child(rows))
        .into_element()
}

fn render_bottom_bar(
    snap: &WorkflowNshSnapshot,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
    bottom_input_text: Signal<String>,
) -> AnyElement {
    let run_active = snap.viewing_run_is_latest
        && matches!(
            snap.latest_run_status,
            Some(
                AutomationRunStatus::Running
                    | AutomationRunStatus::Queued
                    | AutomationRunStatus::WaitingForApproval
            )
        );
    let submit_bridge = bridge.clone();
    let enter_bridge = bridge;

    let placeholder = if run_active {
        locale.tr(
            "Append instructions for the active step and remaining downstream steps",
            "为当前执行步骤及后续下游步骤补充指令",
            "為目前執行步驟及後續下游步驟補充指令",
        )
    } else {
        locale.tr(
            "Describe the task goal for this run (optional), then press Enter or click Run",
            "输入本次运行要完成的任务目标（可选），回车直接启动或点「追加要求」写入模板",
            "輸入本次執行要完成的任務目標（可選），按 Enter 直接啟動或點「追加要求」寫入範本",
        )
    };

    let cta_label = if run_active {
        locale.tr("Append", "追加要求", "追加要求")
    } else {
        locale.tr("Run with task", "带任务运行", "帶任務執行")
    };
    let cta_icon = if run_active {
        icons::sparkles()
    } else {
        icons::play()
    };

    view()
        .flex_col()
        .w_full()
        .px(px(16.0))
        .pb(px(12.0))
        .pt(px(8.0))
        .gap(px(5.0))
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
                            .value(move || bottom_input_text.get())
                            .placeholder(placeholder.to_string())
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(12.5))
                            .text_color(theme.fg)
                            .w_full()
                            .on_change(move |v: &str| bottom_input_text.set(v.to_string()))
                            .on_submit(move |v: &str| {
                                let trimmed = v.trim().to_string();
                                if run_active {
                                    if !trimmed.is_empty() {
                                        bottom_input_text.set(String::new());
                                        enter_bridge
                                            .send(WorkflowNshCommand::SubmitFollowup(trimmed));
                                    }
                                } else {
                                    enter_bridge
                                        .send(WorkflowNshCommand::StartRun { input: trimmed });
                                }
                            }),
                    ),
                )
                .child(accent_cta_btn(
                    cta_label,
                    Some(cta_icon),
                    snap.mutating,
                    30.0,
                    theme,
                    move || {
                        let current = bottom_input_text.get_untracked();
                        let trimmed = current.trim().to_string();
                        if run_active {
                            if !trimmed.is_empty() {
                                bottom_input_text.set(String::new());
                                submit_bridge.send(WorkflowNshCommand::SubmitFollowup(trimmed));
                            }
                        } else {
                            submit_bridge.send(WorkflowNshCommand::StartRun { input: trimmed });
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
                        if run_active {
                            locale.tr(
                                "Adding doesn't interrupt or reset the flow",
                                "追加要求不会打断或重置当前流程",
                                "追加要求不會中斷或重設目前流程",
                            )
                        } else {
                            locale.tr(
                                "Task goal & upstream summaries flow automatically to every step",
                                "任务目标与上一步产出会自动传递给下游步骤",
                                "任務目標與上一步產出會自動傳遞給下游步驟",
                            )
                        }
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
    edit_agent_id: Signal<String>,
    edit_runtime_selection: Signal<Option<SessionRuntimeSelection>>,
    edit_safety: Signal<WorkflowSafetyPreset>,
    edit_body: Signal<String>,
    edit_check_cond: Signal<String>,
    open_dropdown: Signal<Option<String>>,
    dropdown_search: Signal<String>,
) -> AnyElement {
    let close_bridge = bridge.clone();
    let save_bridge = bridge.clone();
    let delete_bridge = bridge.clone();
    let up_bridge = bridge.clone();
    let down_bridge = bridge.clone();
    let ins_bridge = bridge.clone();
    let par_bridge = bridge.clone();

    let node_id_save = insp.node_id.clone();
    let node_id_delete = insp.node_id.clone();
    let node_id_up = insp.node_id.clone();
    let node_id_down = insp.node_id.clone();
    let node_id_ins = insp.node_id.clone();
    let node_id_par = insp.node_id.clone();

    let kinds: [(AutomationNodeKind, &str); 5] = [
        (AutomationNodeKind::AgentPrompt, "Agent"),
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
    let mut kind_chips = view().flex_row().flex_wrap().gap(px(5.0));
    for (k, lbl) in kinds {
        let active = cur_kind == k;
        kind_chips = kind_chips.child(secondary_btn(
            lbl,
            None,
            false,
            active,
            25.0,
            theme,
            move || edit_kind.set(k),
        ));
    }

    let mut form = view()
        .flex_col()
        .w_full()
        .p(px(14.0))
        .gap(px(13.0))
        // Quick topology action row: reorder, insert after, add parallel branch
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(5.0))
                .child(outline_action_btn(
                    locale.tr("Up", "上移", "上移"),
                    Some(icons::arrow_up()),
                    snap.mutating,
                    25.0,
                    theme,
                    move || {
                        up_bridge.send(WorkflowNshCommand::MoveStep {
                            node_id: node_id_up.clone(),
                            move_up: true,
                        })
                    },
                ))
                .child(outline_action_btn(
                    locale.tr("Down", "下移", "下移"),
                    Some(icons::arrow_down()),
                    snap.mutating,
                    25.0,
                    theme,
                    move || {
                        down_bridge.send(WorkflowNshCommand::MoveStep {
                            node_id: node_id_down.clone(),
                            move_up: false,
                        })
                    },
                ))
                .child(outline_action_btn(
                    locale.tr("Insert after", "后方插入", "後方插入"),
                    Some(icons::plus()),
                    snap.mutating,
                    25.0,
                    theme,
                    move || {
                        ins_bridge.send(WorkflowNshCommand::InsertStepAfter(node_id_ins.clone()))
                    },
                ))
                .child(outline_action_btn(
                    locale.tr("Parallel", "并行分支", "並行分支"),
                    Some(icons::layers()),
                    snap.mutating,
                    25.0,
                    theme,
                    move || {
                        par_bridge.send(WorkflowNshCommand::AddParallelBranch(node_id_par.clone()))
                    },
                )),
        )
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
        form = form.child(render_free_agent_selector(
            snap,
            theme,
            locale,
            edit_provider,
            edit_agent_id,
            edit_runtime_selection,
            edit_safety,
            open_dropdown,
            dropdown_search,
        ));
    }

    // Check condition controls for Terminal / Git / File checks
    if matches!(
        cur_kind,
        AutomationNodeKind::TerminalCheck
            | AutomationNodeKind::GitCheck
            | AutomationNodeKind::FileCheck
    ) {
        let presets: &[(&str, &str)] = match cur_kind {
            AutomationNodeKind::TerminalCheck => &[
                ("exit_code == 0", "Exit 0"),
                ("captured_failure", "Non-zero"),
            ],
            AutomationNodeKind::GitCheck => {
                &[("has_changes", "Has changes"), ("clean", "Clean tree")]
            }
            AutomationNodeKind::FileCheck => &[
                ("exists", "Exists"),
                ("non_empty", "Non-empty"),
                ("not_exists", "Missing"),
            ],
            _ => &[],
        };
        let cur_cond = edit_check_cond.get();
        let mut cond_chips = view().flex_row().flex_wrap().gap(px(5.0));
        for &(val, lbl) in presets {
            let active = cur_cond.eq_ignore_ascii_case(val);
            cond_chips = cond_chips.child(secondary_btn(
                lbl,
                None,
                false,
                active,
                24.0,
                theme,
                move || edit_check_cond.set(val.to_string()),
            ));
        }
        form = form.child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(
                        locale
                            .tr("Pass condition", "通过条件", "通過條件")
                            .to_string(),
                    )
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
                )
                .child(cond_chips)
                .child(text_field(
                    move || edit_check_cond.get(),
                    "exit_code == 0 / contains:ok / branch:main",
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| edit_check_cond.set(v),
                )),
        );
    }

    let body_label = match cur_kind {
        AutomationNodeKind::AgentPrompt => locale.tr(
            "Instructions (supports {{task}}, {{prev_output}}, {{feedback}})",
            "步骤指令（支持 {{task}}、{{prev_output}}、{{feedback}}）",
            "步驟指令（支援 {{task}}、{{prev_output}}、{{feedback}}）",
        ),
        AutomationNodeKind::ApprovalGate => {
            locale.tr("Approval criteria", "人工把关说明", "人工把關說明")
        }
        AutomationNodeKind::TerminalCheck => {
            locale.tr("Shell command", "终端校验命令", "終端校驗命令")
        }
        AutomationNodeKind::GitCheck => locale.tr(
            "Optional path filter",
            "可选路径过滤（留空查整个仓库）",
            "可選路徑過濾（留空查整個倉庫）",
        ),
        AutomationNodeKind::FileCheck => locale.tr(
            "File path or glob pattern",
            "文件路径或通配符",
            "檔案路徑或萬用字元",
        ),
    };

    form = form
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(body_label.to_string())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                )
                .child(multiline_field(
                    move || edit_body.get(),
                    locale.tr(
                        "Prompt, approval criteria, command, or path pattern",
                        "填写提示词、把关标准、终端命令或路径规则",
                        "填寫提示詞、把關標準、終端命令或路徑規則",
                    ),
                    false,
                    108.0,
                    true,
                    theme,
                    move |v| edit_body.set(v),
                )),
        )
        // Loopback retry target + retry cap selector
        .child(render_loopback_and_edges_section(
            snap,
            insp,
            theme,
            locale,
            bridge.clone(),
        ))
        // Canvas position nudge controls
        .child(render_position_nudge_section(
            snap.mutating,
            insp.node_id.clone(),
            theme,
            locale,
            bridge.clone(),
        ));

    if let Some(err) = insp.error_message.as_deref() {
        form = form.child(
            view()
                .w_full()
                .p(px(9.0))
                .rounded(px(8.0))
                .bg(with_alpha(theme.danger, 0.1))
                .border_1()
                .border_color(with_alpha(theme.danger, 0.25))
                .child(
                    text(err.to_string())
                        .text_size(px(11.0))
                        .text_color(theme.danger),
                ),
        );
    }

    if let Some(out) = insp.output_summary.as_deref() {
        form = form.child(
            view()
                .flex_col()
                .w_full()
                .gap(px(4.0))
                .p(px(9.0))
                .rounded(px(8.0))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(theme.tile_border)
                .child(
                    text(
                        locale
                            .tr("Latest step output", "最近一步产出摘要", "最近一步產出摘要")
                            .to_string(),
                    )
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
                )
                .child(
                    text(out.chars().take(360).collect::<String>())
                        .text_size(px(11.0))
                        .line_height(px(16.0))
                        .text_color(theme.fg_secondary),
                ),
        );
    }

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
                            runtime_selection: edit_runtime_selection.get_untracked(),
                            safety_preset: edit_safety.get_untracked(),
                            body: edit_body.get_untracked(),
                            check_condition: edit_check_cond.get_untracked(),
                        });
                    },
                )),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_free_agent_selector(
    snap: &WorkflowNshSnapshot,
    theme: NshTheme,
    locale: NshLocale,
    edit_provider: Signal<ProviderKind>,
    edit_agent_id: Signal<String>,
    edit_runtime_selection: Signal<Option<SessionRuntimeSelection>>,
    edit_safety: Signal<WorkflowSafetyPreset>,
    open_dropdown: Signal<Option<String>>,
    dropdown_search: Signal<String>,
) -> AnyElement {
    let cur_agent = edit_agent_id.get();
    let cur_sel = edit_runtime_selection.get();
    let cur_safety = edit_safety.get();

    // 1. Agent selector: show all registered agents from live runtime catalog, or fallback to Claude/Codex/ACP.
    let agent_choices: Vec<(String, String)> = if snap.runtime_agents.is_empty() {
        vec![
            ("claude".to_string(), "Claude".to_string()),
            ("codex".to_string(), "Codex".to_string()),
            ("acp".to_string(), "ACP".to_string()),
        ]
    } else {
        snap.runtime_agents
            .iter()
            .map(|a| (a.agent_id.clone(), a.label.clone()))
            .collect()
    };

    let mut agent_row = view().flex_row().flex_wrap().gap(px(5.0));
    for (slug, lbl) in agent_choices {
        let active = cur_agent.eq_ignore_ascii_case(&slug);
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
        let first_opt_for_agent = snap
            .runtime_options
            .iter()
            .find(|o| o.agent_id.eq_ignore_ascii_case(&slug))
            .map(|o| o.selection.clone());
        let slug_click = slug.clone();
        agent_row = agent_row.child(
            button()
                .on_press(move || {
                    edit_agent_id.set(slug_click.clone());
                    let lower = slug_click.to_ascii_lowercase();
                    if lower.contains("claude") {
                        edit_provider.set(ProviderKind::Claude);
                    } else if lower.contains("codex") {
                        edit_provider.set(ProviderKind::Codex);
                    } else {
                        edit_provider.set(ProviderKind::Acp);
                    }
                    edit_runtime_selection.set(first_opt_for_agent.clone());
                })
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .bg(bg)
                .border_1()
                .border_color(border)
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(icons::agent_brand_logo(
                    &slug,
                    false,
                    13.0,
                    theme.fg,
                    theme.primary,
                ))
                .child(
                    text(lbl)
                        .text_size(px(11.0))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active { theme.primary } else { theme.fg }),
                ),
        );
    }

    // 2. Model / Auth Source / Route dropdown filtered by selected agent.
    let matching_opts: Vec<WorkflowRuntimeOptionItem> = snap
        .runtime_options
        .iter()
        .filter(|o| cur_agent.is_empty() || o.agent_id.eq_ignore_ascii_case(&cur_agent))
        .cloned()
        .collect();
    let active_opt = cur_sel.as_ref().and_then(|sel| {
        matching_opts.iter().find(|o| {
            o.selection.agent_id == sel.agent_id
                && o.selection.auth_source == sel.auth_source
                && o.selection.model == sel.model
        })
    });

    let mut container = view().flex_col().w_full().gap(px(10.0)).child(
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
            .child(agent_row),
    );

    if !matching_opts.is_empty() {
        let mut dd_opts = vec![DropdownOption::new(
            "auto",
            locale.tr("Agent default", "默认配置", "預設設定"),
        )];
        for opt in &matching_opts {
            dd_opts.push(
                DropdownOption::new(opt.key.clone(), opt.model_label.clone())
                    .with_detail(opt.auth_source_label.clone()),
            );
        }
        let selected_key = active_opt
            .map(|o| o.key.clone())
            .unwrap_or_else(|| "auto".to_string());
        let selected_label = active_opt
            .map(|o| format!("{} · {}", o.model_label, o.auth_source_label))
            .unwrap_or_else(|| {
                locale
                    .tr("Agent default", "默认模型与账号", "預設模型與帳號")
                    .to_string()
            });
        let opts_lookup = matching_opts.clone();
        container = container.child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(
                        locale
                            .tr(
                                "Model & Auth / Route",
                                "模型与来源 / 路由组",
                                "模型與來源 / 路由組",
                            )
                            .to_string(),
                    )
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
                )
                .child(select_dropdown(
                    "wf_step_model_select",
                    selected_label,
                    &selected_key,
                    dd_opts,
                    true,
                    false,
                    312.0,
                    open_dropdown,
                    dropdown_search,
                    locale,
                    theme,
                    move |val| {
                        if val == "auto" {
                            edit_runtime_selection.set(None);
                        } else if let Some(found) = opts_lookup.iter().find(|o| o.key == val) {
                            let mut next = found.selection.clone();
                            if let Some(prev) = edit_runtime_selection.get_untracked() {
                                if next.reasoning_effort.is_none() {
                                    next.reasoning_effort = prev.reasoning_effort;
                                }
                                if next.mode_id.is_none() {
                                    next.mode_id = prev.mode_id;
                                }
                            }
                            edit_runtime_selection.set(Some(next));
                        }
                    },
                )),
        );
    }

    // 3. Reasoning Effort & Agent Mode pills (when advertised by the selected option)
    if let Some(opt) = active_opt {
        if !opt.reasoning_efforts.is_empty() {
            let cur_eff = cur_sel
                .as_ref()
                .and_then(|s| s.reasoning_effort.as_deref())
                .unwrap_or("");
            let mut eff_row = view().flex_row().flex_wrap().gap(px(4.0));
            for (eff_id, eff_label) in &opt.reasoning_efforts {
                let active = cur_eff == eff_id;
                let eff_id_click = eff_id.clone();
                eff_row = eff_row.child(secondary_btn(
                    eff_label.as_str(),
                    None,
                    false,
                    active,
                    24.0,
                    theme,
                    move || {
                        if let Some(mut sel) = edit_runtime_selection.get_untracked() {
                            sel.reasoning_effort = Some(eff_id_click.clone());
                            edit_runtime_selection.set(Some(sel));
                        }
                    },
                ));
            }
            container = container.child(
                view()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(
                            locale
                                .tr("Reasoning effort", "思考深度", "思考深度")
                                .to_string(),
                        )
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                    )
                    .child(eff_row),
            );
        }

        if !opt.modes.is_empty() {
            let cur_mode = cur_sel
                .as_ref()
                .and_then(|s| s.mode_id.as_deref())
                .unwrap_or("");
            let mut mode_row = view().flex_row().flex_wrap().gap(px(4.0));
            for (mode_id, mode_label) in &opt.modes {
                let active = cur_mode == mode_id;
                let mode_id_click = mode_id.clone();
                mode_row = mode_row.child(secondary_btn(
                    mode_label.as_str(),
                    None,
                    false,
                    active,
                    24.0,
                    theme,
                    move || {
                        if let Some(mut sel) = edit_runtime_selection.get_untracked() {
                            sel.mode_id = Some(mode_id_click.clone());
                            if vibex_core::is_full_access_mode(&mode_id_click)
                                || vibex_core::is_auto_approval_mode(&mode_id_click)
                            {
                                edit_safety.set(WorkflowSafetyPreset::YoloBypassAll);
                            }
                            edit_runtime_selection.set(Some(sel));
                        }
                    },
                ));
            }
            container = container.child(
                view()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(
                            locale
                                .tr("Agent mode", "Agent 运行模式", "Agent 執行模式")
                                .to_string(),
                        )
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                    )
                    .child(mode_row),
            );
        }
    }

    // 4. User-controlled Safety / Permission posture (including YOLO / BypassAll!)
    let mut safety_row = view().flex_row().flex_wrap().gap(px(5.0));
    for preset in WorkflowSafetyPreset::ALL {
        let active = cur_safety == preset;
        safety_row = safety_row.child(secondary_btn(
            preset.label(locale),
            None,
            false,
            active,
            25.0,
            theme,
            move || edit_safety.set(preset),
        ));
    }

    container = container.child(
        view()
            .flex_col()
            .gap(px(5.0))
            .child(
                text(
                    locale
                        .tr(
                            "Permission posture",
                            "权限控制（可自选全自动 YOLO）",
                            "權限控制（可自選全自動 YOLO）",
                        )
                        .to_string(),
                )
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
            )
            .child(safety_row),
    );

    container.into_element()
}

fn render_loopback_and_edges_section(
    snap: &WorkflowNshSnapshot,
    insp: &WorkflowInspectorSnapshot,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
) -> AnyElement {
    let mut box_view = view()
        .flex_col()
        .w_full()
        .gap(px(8.0))
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.tile_border);

    // Retry loopback target chips + retry cap
    let mut loop_targets = view().flex_row().flex_wrap().gap(px(4.0));
    let off_bridge = bridge.clone();
    let off_node = insp.node_id.clone();
    loop_targets = loop_targets.child(secondary_btn(
        locale.tr("Off", "关闭", "關閉"),
        None,
        snap.mutating,
        !insp.has_retry_loop,
        24.0,
        theme,
        move || {
            off_bridge.send(WorkflowNshCommand::SetRetryLoop {
                node_id: off_node.clone(),
                target_id: None,
                max_retries: 3,
            })
        },
    ));
    for (tid, tname) in &insp.node_choices {
        let active = insp.retry_target_id.as_ref() == Some(tid);
        let b = bridge.clone();
        let src = insp.node_id.clone();
        let tgt = tid.clone();
        let cap = insp.retry_max_retries;
        loop_targets = loop_targets.child(secondary_btn(
            tname.as_str(),
            None,
            snap.mutating,
            active,
            24.0,
            theme,
            move || {
                b.send(WorkflowNshCommand::SetRetryLoop {
                    node_id: src.clone(),
                    target_id: Some(tgt.clone()),
                    max_retries: cap,
                })
            },
        ));
    }

    box_view = box_view
        .child(
            text(
                locale
                    .tr(
                        "Failure loopback target",
                        "失败打回目标节点",
                        "失敗退回目標節點",
                    )
                    .to_string(),
            )
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg),
        )
        .child(loop_targets);

    if let Some(target_id) = insp.retry_target_id.clone() {
        let mut cap_row = view().flex_row().items_center().gap(px(4.0)).child(
            text(locale.tr("Max retries", "最多重试", "最多重試").to_string())
                .text_size(px(10.5))
                .text_color(theme.fg_muted),
        );
        for cap in 1..=5u8 {
            let b = bridge.clone();
            let src = insp.node_id.clone();
            let tgt = target_id.clone();
            cap_row = cap_row.child(secondary_btn(
                cap.to_string(),
                None,
                snap.mutating,
                insp.retry_max_retries == cap,
                22.0,
                theme,
                move || {
                    b.send(WorkflowNshCommand::SetRetryLoop {
                        node_id: src.clone(),
                        target_id: Some(tgt.clone()),
                        max_retries: cap,
                    })
                },
            ));
        }
        box_view = box_view.child(cap_row);
    }

    // Forward outgoing edge toggles for custom branching & merging
    if !insp.node_choices.is_empty() {
        let mut fwd_row = view().flex_row().flex_wrap().gap(px(4.0));
        for (tid, tname) in &insp.node_choices {
            let linked = insp.forward_targets.contains(tid);
            let b = bridge.clone();
            let src = insp.node_id.clone();
            let tgt = tid.clone();
            fwd_row = fwd_row.child(secondary_btn(
                tname.as_str(),
                None,
                snap.mutating,
                linked,
                23.0,
                theme,
                move || {
                    b.send(WorkflowNshCommand::ToggleForwardEdge {
                        source_id: src.clone(),
                        target_id: tgt.clone(),
                    })
                },
            ));
        }
        box_view = box_view
            .child(
                text(
                    locale
                        .tr(
                            "Next step links (branch / merge)",
                            "下游连线（支持分支 / 汇聚）",
                            "下游連線（支援分支 / 匯聚）",
                        )
                        .to_string(),
                )
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
            )
            .child(fwd_row);
    }

    box_view.into_element()
}

fn render_position_nudge_section(
    mutating: bool,
    node_id: AutomationNodeId,
    theme: NshTheme,
    locale: NshLocale,
    bridge: Arc<WorkflowNshBridge>,
) -> AnyElement {
    let b_left = bridge.clone();
    let b_right = bridge.clone();
    let b_up = bridge.clone();
    let b_down = bridge.clone();
    let b_reset = bridge;
    let id1 = node_id.clone();
    let id2 = node_id.clone();
    let id3 = node_id.clone();
    let id4 = node_id;

    view()
        .flex_row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            text(
                locale
                    .tr("Canvas position", "画布微调", "畫布微調")
                    .to_string(),
            )
            .text_size(px(11.0))
            .text_color(theme.fg_muted),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(icon_btn(
                    icons::chevron_left(),
                    24.0,
                    12.0,
                    theme.fg_secondary,
                    mutating,
                    theme,
                    move || {
                        b_left.send(WorkflowNshCommand::NudgeNodePosition {
                            node_id: id1.clone(),
                            dx: -36,
                            dy: 0,
                        })
                    },
                ))
                .child(icon_btn(
                    icons::chevron_up(),
                    24.0,
                    12.0,
                    theme.fg_secondary,
                    mutating,
                    theme,
                    move || {
                        b_up.send(WorkflowNshCommand::NudgeNodePosition {
                            node_id: id2.clone(),
                            dx: 0,
                            dy: -28,
                        })
                    },
                ))
                .child(icon_btn(
                    icons::chevron_down(),
                    24.0,
                    12.0,
                    theme.fg_secondary,
                    mutating,
                    theme,
                    move || {
                        b_down.send(WorkflowNshCommand::NudgeNodePosition {
                            node_id: id3.clone(),
                            dx: 0,
                            dy: 28,
                        })
                    },
                ))
                .child(icon_btn(
                    icons::chevron_right(),
                    24.0,
                    12.0,
                    theme.fg_secondary,
                    mutating,
                    theme,
                    move || {
                        b_right.send(WorkflowNshCommand::NudgeNodePosition {
                            node_id: id4.clone(),
                            dx: 36,
                            dy: 0,
                        })
                    },
                ))
                .child(ghost_btn(
                    locale.tr("Auto", "自动", "自動"),
                    None,
                    false,
                    mutating,
                    24.0,
                    theme,
                    move || b_reset.send(WorkflowNshCommand::ResetAutoLayout),
                )),
        )
        .into_element()
}

fn localized_node_subtitle(node: &FlowchartNodeLayout, locale: NshLocale) -> String {
    match node.kind {
        AutomationNodeKind::ApprovalGate => locale
            .tr(
                "Human gate · Approval required",
                "人工把关节点 · 等你确认",
                "人工把關節點 · 等你確認",
            )
            .to_string(),
        AutomationNodeKind::TerminalCheck => locale
            .tr("Terminal check", "终端命令校验", "終端命令校驗")
            .to_string(),
        AutomationNodeKind::GitCheck => locale
            .tr("Git policy check", "Git 状态校验", "Git 狀態校驗")
            .to_string(),
        AutomationNodeKind::FileCheck => locale
            .tr("Workspace file check", "文件规则校验", "檔案規則校驗")
            .to_string(),
        AutomationNodeKind::AgentPrompt => {
            let agent = match node.agent_id.as_deref() {
                Some("claude") => "Claude Code".to_string(),
                Some("codex") => "Codex".to_string(),
                Some(other) => other.to_string(),
                None => locale
                    .tr("Auto-assigned agent", "自动分配 Agent", "自動分配 Agent")
                    .to_string(),
            };
            if let Some(model) = node.model_label.as_deref() {
                format!("{agent} · {model}")
            } else {
                agent
            }
        }
    }
}

fn localized_run_status(
    status: AutomationRunStatus,
    theme: NshTheme,
    locale: NshLocale,
) -> (&'static str, Hsla) {
    match status {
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
        AutomationRunStatus::Failed => (locale.tr("Failed", "失败", "失敗"), theme.danger),
        AutomationRunStatus::Canceled => {
            (locale.tr("Canceled", "已取消", "已取消"), theme.fg_muted)
        }
        AutomationRunStatus::Recovered => (locale.tr("Recovered", "已恢复", "已恢復"), theme.info),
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
    } else if let Some(rest) = raw.split("up to ").nth(1) {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return match locale {
                NshLocale::ZhCn => format!("需修改 · 最多 {digits} 次"),
                NshLocale::ZhTw => format!("需修改 · 最多 {digits} 次"),
                _ => raw.to_string(),
            };
        }
        raw.to_string()
    } else {
        raw.to_string()
    }
}
