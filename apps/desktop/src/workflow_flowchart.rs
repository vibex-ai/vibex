//! Visual Heterogeneous Multi-Agent Workflow Flowchart view (`WorkflowFlowchartView`).
//!
//! Renders persisted [`AutomationGraph`] workflows as an interactive 2D DAG
//! flowchart (and chronological Timeline view) with heterogeneous Agent badges
//! (`Claude`, `Codex`, `ACP` cross-review handoffs), dashed loopback retry
//! channels, per-step session deep-links, an inline Step Inspector / graph
//! editor, curated templates, optimistic Undo toasts, and a bottom global
//! follow-up composer that appends guidance to active and downstream steps
//! without advancing the flow.

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, PathBuilder, Pixels, Point, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, canvas,
    div, fill, point, prelude::FluentBuilder as _, px, size,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, ElementExt as _, Icon, IconName, Selectable as _,
    Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    progress::ProgressCircle,
    scroll::ScrollbarAxis,
    v_flex,
};
use vibex_backend::{BackendFacade, MutationRequest};
use vibex_core::{
    AutomationAgentPromptConfig, AutomationApprovalGateConfig, AutomationEdgeCondition,
    AutomationEdgeConditionKind, AutomationEdgeCreateRequest, AutomationFileCheckConfig,
    AutomationGitCheckConfig, AutomationGraph, AutomationGraphDefinitionUpdateRequest,
    AutomationGraphId, AutomationGraphListRequest, AutomationGraphStatus, AutomationNode,
    AutomationNodeConfig, AutomationNodeCreateRequest, AutomationNodeId, AutomationNodeKind,
    AutomationRun, AutomationRunCancelRequest, AutomationRunListRequest,
    AutomationRunResumeRequest, AutomationRunStartRequest, AutomationRunStatus, AutomationRunStep,
    AutomationRunStepListRequest, AutomationRunStepStatus, AutomationRunTrigger,
    AutomationTerminalCheckConfig, PermissionResponseKind, PermissionRiskCategory, ProjectId,
    ProviderKind, VibexSessionId, WorkspaceId, WorkspaceMode, unix_timestamp_ms,
};
use vibex_ui::{
    FlowchartLayout, FlowchartNodeLayout, WorkflowEdgeVisualKind, WorkflowNodeStatus,
    WorkflowTemplateKind, append_workflow_followup_note, build_workflow_template_request,
    effective_node_provider, format_workflow_progress_fraction, layout_workflow_flowchart,
};

use crate::{glide_fill, gpui_ext::PinnedScrollbar as _, locale, undo_toast};

const WORKFLOW_RAIL_HOVER_TRACK: &str = "workflow-flowchart-rail-hover";
const WORKFLOW_TIMELINE_HOVER_TRACK: &str = "workflow-flowchart-timeline-hover";
const MIN_ZOOM: f32 = 0.65;
const MAX_ZOOM: f32 = 1.45;
const ZOOM_STEP: f32 = 0.15;

struct WorkflowUndoNotification;

/// Display mode of the main workflow canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlowchartViewMode {
    #[default]
    Flowchart,
    Timeline,
}

/// Outbound events emitted by [`WorkflowFlowchartView`] to [`crate::app::VibexWorkbench`].
#[derive(Debug, Clone)]
pub enum WorkflowFlowchartEvent {
    OpenStepSession(VibexSessionId),
    InjectStepFollowup {
        session_id: VibexSessionId,
        note: String,
    },
    RunningSummaryChanged {
        running_count: usize,
        total_count: usize,
    },
}

/// Lightweight live summary exposed to the sidebar badge and Bento tray panel.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowLiveSummary {
    pub total_workflows: usize,
    pub running_workflows: usize,
    pub waiting_approval: usize,
    pub active_title: Option<String>,
    pub active_completed_steps: usize,
    pub active_total_steps: usize,
}

pub struct WorkflowFlowchartView {
    backend: Option<BackendFacade>,
    workspace_root: String,
    workspace_mode: WorkspaceMode,
    project_id: Option<ProjectId>,
    workspace_id: Option<WorkspaceId>,
    branch_label: Option<String>,

    graphs: Vec<AutomationGraph>,
    selected_graph_id: Option<AutomationGraphId>,
    runs: Vec<AutomationRun>,
    steps: Vec<AutomationRunStep>,

    view_mode: FlowchartViewMode,
    selected_node_id: Option<AutomationNodeId>,
    inspector_open: bool,
    zoom: f32,

    loading: bool,
    mutating: bool,
    error: Option<String>,
    generation: u64,
    refresh_task: Option<Task<()>>,

    rail_scroll: ScrollHandle,
    canvas_scroll: ScrollHandle,
    inspector_scroll: ScrollHandle,

    followup_input: Entity<TextareaState>,
    node_title_input: Entity<InputState>,
    node_prompt_input: Entity<TextareaState>,
    editing_node_kind: AutomationNodeKind,
    editing_node_provider: ProviderKind,
    synced_inspector_node_id: Option<AutomationNodeId>,
}

impl EventEmitter<WorkflowFlowchartEvent> for WorkflowFlowchartView {}

impl WorkflowFlowchartView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let followup_input = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(locale::text(
                "Add to the task for the running step and every step after it",
                "给正在运行的步骤以及后续所有步骤补充要求",
                "為正在執行的步驟與後續所有步驟補充要求",
            ))
        });
        let node_title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale::text(
                "Step title",
                "步骤名称",
                "步驟名稱",
            ))
        });
        let node_prompt_input = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(locale::text(
                "Instructions, check rule, or approval note for this step",
                "填写这一步的提示词、检查规则或把关说明",
                "填寫這一步的提示詞、檢查規則或把關說明",
            ))
        });

        Self {
            backend: None,
            workspace_root: ".".to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            project_id: None,
            workspace_id: None,
            branch_label: None,
            graphs: Vec::new(),
            selected_graph_id: None,
            runs: Vec::new(),
            steps: Vec::new(),
            view_mode: FlowchartViewMode::Flowchart,
            selected_node_id: None,
            inspector_open: true,
            zoom: 1.0,
            loading: false,
            mutating: false,
            error: None,
            generation: 0,
            refresh_task: None,
            rail_scroll: ScrollHandle::new(),
            canvas_scroll: ScrollHandle::new(),
            inspector_scroll: ScrollHandle::new(),
            followup_input,
            node_title_input,
            node_prompt_input,
            editing_node_kind: AutomationNodeKind::AgentPrompt,
            editing_node_provider: ProviderKind::Claude,
            synced_inspector_node_id: None,
        }
    }

    pub fn set_backend(&mut self, backend: Option<BackendFacade>, cx: &mut Context<Self>) {
        self.backend = backend;
        if self.backend.is_none() {
            self.graphs.clear();
            self.runs.clear();
            self.steps.clear();
            self.selected_graph_id = None;
            self.selected_node_id = None;
            self.loading = false;
            self.error = None;
            self.emit_summary(cx);
            cx.notify();
        }
    }

    pub fn set_workspace_context(
        &mut self,
        workspace_root: String,
        workspace_mode: WorkspaceMode,
        project_id: Option<ProjectId>,
        workspace_id: Option<WorkspaceId>,
        branch_label: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.workspace_root = if workspace_root.trim().is_empty() {
            ".".to_string()
        } else {
            workspace_root
        };
        self.workspace_mode = workspace_mode;
        self.project_id = project_id;
        self.workspace_id = workspace_id;
        self.branch_label = branch_label;
        cx.notify();
    }

    pub fn is_loading(&self) -> bool {
        self.loading || self.mutating
    }

    pub fn live_summary(&self) -> WorkflowLiveSummary {
        let running_workflows = self
            .runs
            .iter()
            .filter(|run| {
                matches!(
                    run.status,
                    AutomationRunStatus::Running | AutomationRunStatus::Queued
                )
            })
            .count();
        let waiting_approval = self
            .runs
            .iter()
            .filter(|run| run.status == AutomationRunStatus::WaitingForApproval)
            .count();
        let active_graph = self.selected_graph().or_else(|| self.graphs.first());
        let (active_title, active_completed_steps, active_total_steps) = match active_graph {
            Some(graph) => {
                let layout = layout_workflow_flowchart(graph, &self.steps, unix_timestamp_ms());
                (
                    Some(graph.title.clone()),
                    layout.completed_steps,
                    layout.total_steps,
                )
            }
            None => (None, 0, 0),
        };
        WorkflowLiveSummary {
            total_workflows: self.graphs.len(),
            running_workflows,
            waiting_approval,
            active_title,
            active_completed_steps,
            active_total_steps,
        }
    }

    pub fn activate(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.loading = true;
        self.error = None;
        let preferred_graph_id = self.selected_graph_id.clone();
        cx.notify();

        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let graphs_res = backend
                .management()
                .automation_graphs(AutomationGraphListRequest {
                    workspace_id: None,
                    status: None,
                    include_deleted: false,
                    limit: Some(100),
                })
                .await;

            let graphs = match graphs_res {
                Ok(graphs) => graphs,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.generation != generation {
                            return;
                        }
                        this.loading = false;
                        this.error = Some(error.message);
                        cx.notify();
                    });
                    return;
                }
            };

            let selected_id = preferred_graph_id
                .filter(|id| graphs.iter().any(|g| g.id == *id))
                .or_else(|| graphs.first().map(|g| g.id.clone()));

            let runs = match selected_id.clone() {
                Some(graph_id) => backend
                    .management()
                    .automation_runs(AutomationRunListRequest {
                        graph_id: Some(graph_id),
                        status: None,
                        limit: Some(20),
                    })
                    .await
                    .unwrap_or_default(),
                None => Vec::new(),
            };

            let steps = match runs.first() {
                Some(latest_run) => backend
                    .management()
                    .automation_run_steps(AutomationRunStepListRequest {
                        run_id: Some(latest_run.id.clone()),
                        node_id: None,
                        status: None,
                        limit: Some(120),
                    })
                    .await
                    .unwrap_or_default(),
                None => Vec::new(),
            };

            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.graphs = graphs;
                this.selected_graph_id = selected_id;
                this.runs = runs;
                this.steps = steps;
                this.loading = false;
                if let Some(graph) = this.selected_graph() {
                    let valid_node = this
                        .selected_node_id
                        .as_ref()
                        .is_some_and(|id| graph.nodes.iter().any(|n| n.id == *id));
                    if !valid_node {
                        this.selected_node_id = graph.nodes.first().map(|n| n.id.clone());
                        this.synced_inspector_node_id = None;
                    }
                } else {
                    this.selected_node_id = None;
                    this.synced_inspector_node_id = None;
                }
                this.emit_summary(cx);
                cx.notify();
            });
        }));
    }

    fn emit_summary(&self, cx: &mut Context<Self>) {
        let summary = self.live_summary();
        cx.emit(WorkflowFlowchartEvent::RunningSummaryChanged {
            running_count: summary.running_workflows + summary.waiting_approval,
            total_count: summary.total_workflows,
        });
    }

    fn selected_graph(&self) -> Option<&AutomationGraph> {
        let id = self.selected_graph_id.as_ref()?;
        self.graphs.iter().find(|g| g.id == *id)
    }

    fn latest_run(&self) -> Option<&AutomationRun> {
        self.runs.first()
    }

    fn select_graph(&mut self, graph_id: AutomationGraphId, cx: &mut Context<Self>) {
        if self.selected_graph_id.as_ref() == Some(&graph_id) {
            return;
        }
        self.selected_graph_id = Some(graph_id);
        self.selected_node_id = None;
        self.synced_inspector_node_id = None;
        self.refresh(cx);
    }

    fn select_node(
        &mut self,
        node_id: AutomationNodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_node_id = Some(node_id.clone());
        self.inspector_open = true;
        self.sync_inspector_fields(window, cx);
        cx.notify();
    }

    fn sync_inspector_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node_id) = self.selected_node_id.clone() else {
            return;
        };
        if self.synced_inspector_node_id.as_ref() == Some(&node_id) {
            return;
        }
        let Some(graph) = self.selected_graph() else {
            return;
        };
        let graph_provider = graph.provider_kind;
        let Some(node) = graph.nodes.iter().find(|n| n.id == node_id).cloned() else {
            return;
        };
        self.editing_node_kind = node.kind;
        self.editing_node_provider =
            effective_node_provider(&node, graph_provider).unwrap_or(ProviderKind::Claude);
        let body = match &node.config {
            AutomationNodeConfig::AgentPrompt(cfg) => cfg.prompt_template.clone(),
            AutomationNodeConfig::ApprovalGate(cfg) => cfg.details.clone(),
            AutomationNodeConfig::FileCheck(cfg) => cfg.path_pattern.clone(),
            AutomationNodeConfig::GitCheck(cfg) => cfg.condition.clone(),
            AutomationNodeConfig::TerminalCheck(cfg) => cfg.command_preview.clone(),
        };
        self.node_title_input.update(cx, |state, cx| {
            state.set_value(node.title.clone(), window, cx)
        });
        self.node_prompt_input
            .update(cx, |state, cx| state.set_value(body, window, cx));
        self.synced_inspector_node_id = Some(node_id);
    }

    fn create_from_template(&mut self, kind: WorkflowTemplateKind, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let payload = build_workflow_template_request(
            kind,
            self.workspace_root.clone(),
            self.workspace_mode,
            self.project_id.clone(),
            self.workspace_id.clone(),
        );
        self.mutating = true;
        self.error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = backend
                .management()
                .create_automation_graph(MutationRequest::new(payload))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.mutating = false;
                match result {
                    Ok(created) => {
                        let id = created.id.clone();
                        this.graphs.insert(0, created);
                        this.selected_graph_id = Some(id);
                        this.selected_node_id = None;
                        this.synced_inspector_node_id = None;
                        this.runs.clear();
                        this.steps.clear();
                        this.emit_summary(cx);
                    }
                    Err(error) => {
                        this.error = Some(error.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn archive_graph_with_undo(
        &mut self,
        graph_id: AutomationGraphId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(idx) = self.graphs.iter().position(|g| g.id == graph_id) else {
            return;
        };
        let removed = self.graphs.remove(idx);
        if self.selected_graph_id.as_ref() == Some(&graph_id) {
            self.selected_graph_id = self.graphs.first().map(|g| g.id.clone());
            self.selected_node_id = None;
            self.synced_inspector_node_id = None;
        }
        self.emit_summary(cx);
        cx.notify();

        let archive_backend = backend.clone();
        let archive_id = graph_id.clone();
        let view_weak = cx.weak_entity();
        cx.spawn(async move |_, cx| {
            if let Err(error) = archive_backend
                .management()
                .archive_automation_graph(archive_id)
                .await
            {
                let _ = view_weak.update(cx, |this, cx| {
                    this.error = Some(error.message);
                    this.refresh(cx);
                });
            }
        })
        .detach();

        let title = removed.title.clone();
        let message = match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!("已归档工作流「{title}」"),
            locale::ResolvedLocale::ZhTw => format!("已封存工作流「{title}」"),
            _ => format!("Archived workflow \"{title}\""),
        };
        let restore_view = cx.weak_entity();
        undo_toast::push_undo_toast::<WorkflowUndoNotification>(
            window,
            message,
            move |_window, cx| {
                let restore_backend = backend.clone();
                let restore_id = graph_id.clone();
                let restore_graph = removed.clone();
                let view = restore_view.clone();
                let _ = view.update(cx, |this, cx| {
                    let insert_at = idx.min(this.graphs.len());
                    this.graphs.insert(insert_at, restore_graph);
                    this.selected_graph_id = Some(restore_id.clone());
                    this.emit_summary(cx);
                    cx.notify();
                    cx.spawn(async move |this, cx| {
                        let _ = restore_backend
                            .management()
                            .set_automation_graph_status(restore_id, AutomationGraphStatus::Active)
                            .await;
                        let _ = this.update(cx, |this, cx| this.refresh(cx));
                    })
                    .detach();
                });
            },
            cx,
        );
    }

    fn start_or_resume_run(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let resume_id = self.latest_run().and_then(|run| {
            matches!(run.status, AutomationRunStatus::WaitingForApproval).then(|| run.id.clone())
        });
        self.mutating = true;
        self.error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = if let Some(run_id) = resume_id {
                backend
                    .management()
                    .resume_automation_run(MutationRequest::new(AutomationRunResumeRequest {
                        run_id,
                        now_ms: Some(unix_timestamp_ms()),
                    }))
                    .await
            } else {
                backend
                    .management()
                    .start_automation_run(MutationRequest::new(AutomationRunStartRequest {
                        graph_id: graph.id.clone(),
                        trigger: AutomationRunTrigger::Manual,
                        scheduled_task_id: None,
                        now_ms: Some(unix_timestamp_ms()),
                    }))
                    .await
            };
            let _ = this.update(cx, |this, cx| {
                this.mutating = false;
                if let Err(error) = result {
                    this.error = Some(error.message);
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn cancel_active_run(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(run) = self.latest_run().cloned() else {
            return;
        };
        self.mutating = true;
        self.error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = backend
                .management()
                .cancel_automation_run(MutationRequest::new(AutomationRunCancelRequest {
                    run_id: run.id,
                    now_ms: Some(unix_timestamp_ms()),
                    reason: Some("Canceled from Workflow Flowchart".to_string()),
                }))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.mutating = false;
                if let Err(error) = result {
                    this.error = Some(error.message);
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn add_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let new_id = AutomationNodeId::new();
        let next_idx = graph.nodes.len() + 1;
        let last_node = graph.nodes.last().cloned();
        let next_provider = last_node
            .as_ref()
            .and_then(|n| effective_node_provider(n, graph.provider_kind))
            .map(|p| match p {
                ProviderKind::Claude => ProviderKind::Codex,
                ProviderKind::Codex | ProviderKind::Acp => ProviderKind::Claude,
            })
            .unwrap_or(ProviderKind::Claude);

        let mut nodes: Vec<AutomationNodeCreateRequest> =
            graph.nodes.iter().map(node_to_create_request).collect();
        nodes.push(AutomationNodeCreateRequest {
            id: Some(new_id.clone()),
            kind: AutomationNodeKind::AgentPrompt,
            title: format!("Step {next_idx}"),
            config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                prompt_template: "Review upstream output and complete this step.".to_string(),
                provider_kind: Some(next_provider),
                provider_profile_id: None,
                safety: None,
                workspace_root: None,
                workspace_mode: None,
            }),
            position: None,
        });

        let mut edges: Vec<AutomationEdgeCreateRequest> = graph
            .edges
            .iter()
            .map(|e| AutomationEdgeCreateRequest {
                source_node_id: e.source_node_id.clone(),
                target_node_id: e.target_node_id.clone(),
                condition: e.condition.clone(),
            })
            .collect();
        if let Some(prev) = last_node {
            edges.push(AutomationEdgeCreateRequest {
                source_node_id: prev.id,
                target_node_id: new_id.clone(),
                condition: AutomationEdgeCondition {
                    kind: AutomationEdgeConditionKind::OnSuccess,
                    expression: None,
                },
            });
        }

        self.selected_node_id = Some(new_id);
        self.synced_inspector_node_id = None;
        self.inspector_open = true;
        self.persist_graph_definition(&graph, nodes, edges, Some(window), cx);
    }

    fn save_selected_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let Some(selected_id) = self.selected_node_id.clone() else {
            return;
        };
        let title = self.node_title_input.read(cx).value().trim().to_string();
        let body = self.node_prompt_input.read(cx).value().to_string();
        let kind = self.editing_node_kind;
        let provider = self.editing_node_provider;

        let nodes: Vec<AutomationNodeCreateRequest> = graph
            .nodes
            .iter()
            .map(|node| {
                if node.id != selected_id {
                    return node_to_create_request(node);
                }
                let next_title = if title.is_empty() {
                    node.title.clone()
                } else {
                    title.clone()
                };
                let config = match kind {
                    AutomationNodeKind::AgentPrompt => {
                        AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                            prompt_template: body.clone(),
                            provider_kind: Some(provider),
                            provider_profile_id: None,
                            safety: None,
                            workspace_root: None,
                            workspace_mode: None,
                        })
                    }
                    AutomationNodeKind::ApprovalGate => {
                        AutomationNodeConfig::ApprovalGate(AutomationApprovalGateConfig {
                            title: next_title.clone(),
                            details: body.clone(),
                            risk_category: PermissionRiskCategory::FileWrite,
                            allowed_responses: vec![
                                PermissionResponseKind::Approve,
                                PermissionResponseKind::Deny,
                            ],
                        })
                    }
                    AutomationNodeKind::FileCheck => {
                        AutomationNodeConfig::FileCheck(AutomationFileCheckConfig {
                            path_pattern: body.clone(),
                            condition: "exists".to_string(),
                        })
                    }
                    AutomationNodeKind::GitCheck => {
                        AutomationNodeConfig::GitCheck(AutomationGitCheckConfig {
                            condition: body.clone(),
                            path_pattern: None,
                        })
                    }
                    AutomationNodeKind::TerminalCheck => {
                        AutomationNodeConfig::TerminalCheck(AutomationTerminalCheckConfig {
                            command_preview: body.clone(),
                            condition: "exit_code == 0".to_string(),
                        })
                    }
                };
                AutomationNodeCreateRequest {
                    id: Some(node.id.clone()),
                    kind,
                    title: next_title,
                    config,
                    position: node.position.clone(),
                }
            })
            .collect();

        let edges: Vec<AutomationEdgeCreateRequest> = graph
            .edges
            .iter()
            .map(|e| AutomationEdgeCreateRequest {
                source_node_id: e.source_node_id.clone(),
                target_node_id: e.target_node_id.clone(),
                condition: e.condition.clone(),
            })
            .collect();

        self.persist_graph_definition(&graph, nodes, edges, Some(window), cx);
    }

    fn toggle_retry_loop_for_selected_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let Some(selected_id) = self.selected_node_id.clone() else {
            return;
        };
        let Some(idx) = graph.nodes.iter().position(|n| n.id == selected_id) else {
            return;
        };
        if idx == 0 {
            return;
        }
        let target_prev_id = graph.nodes[idx - 1].id.clone();

        let nodes: Vec<AutomationNodeCreateRequest> =
            graph.nodes.iter().map(node_to_create_request).collect();
        let has_loop = graph.edges.iter().any(|e| {
            e.source_node_id == selected_id
                && e.target_node_id == target_prev_id
                && e.condition.kind == AutomationEdgeConditionKind::OnFailure
        });

        let mut edges: Vec<AutomationEdgeCreateRequest> = graph
            .edges
            .iter()
            .filter(|e| {
                !(has_loop
                    && e.source_node_id == selected_id
                    && e.target_node_id == target_prev_id
                    && e.condition.kind == AutomationEdgeConditionKind::OnFailure)
            })
            .map(|e| AutomationEdgeCreateRequest {
                source_node_id: e.source_node_id.clone(),
                target_node_id: e.target_node_id.clone(),
                condition: e.condition.clone(),
            })
            .collect();

        if !has_loop {
            edges.push(AutomationEdgeCreateRequest {
                source_node_id: selected_id,
                target_node_id: target_prev_id,
                condition: AutomationEdgeCondition {
                    kind: AutomationEdgeConditionKind::OnFailure,
                    expression: Some("Changes needed · up to 3".to_string()),
                },
            });
        }
        self.persist_graph_definition(&graph, nodes, edges, Some(window), cx);
    }

    fn delete_selected_step_with_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let Some(selected_id) = self.selected_node_id.clone() else {
            return;
        };
        if graph.nodes.len() <= 1 {
            return;
        }
        let prev_nodes: Vec<AutomationNodeCreateRequest> =
            graph.nodes.iter().map(node_to_create_request).collect();
        let prev_edges: Vec<AutomationEdgeCreateRequest> = graph
            .edges
            .iter()
            .map(|e| AutomationEdgeCreateRequest {
                source_node_id: e.source_node_id.clone(),
                target_node_id: e.target_node_id.clone(),
                condition: e.condition.clone(),
            })
            .collect();
        let removed_title = graph
            .nodes
            .iter()
            .find(|n| n.id == selected_id)
            .map(|n| n.title.clone())
            .unwrap_or_else(|| "Step".to_string());

        let next_nodes: Vec<AutomationNodeCreateRequest> = graph
            .nodes
            .iter()
            .filter(|n| n.id != selected_id)
            .map(node_to_create_request)
            .collect();
        let next_edges: Vec<AutomationEdgeCreateRequest> = graph
            .edges
            .iter()
            .filter(|e| e.source_node_id != selected_id && e.target_node_id != selected_id)
            .map(|e| AutomationEdgeCreateRequest {
                source_node_id: e.source_node_id.clone(),
                target_node_id: e.target_node_id.clone(),
                condition: e.condition.clone(),
            })
            .collect();

        self.selected_node_id = next_nodes.first().and_then(|n| n.id.clone());
        self.synced_inspector_node_id = None;
        self.persist_graph_definition(&graph, next_nodes, next_edges, Some(window), cx);

        let message = match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!("已移除步骤「{removed_title}」"),
            locale::ResolvedLocale::ZhTw => format!("已移除步驟「{removed_title}」"),
            _ => format!("Removed step \"{removed_title}\""),
        };
        let undo_view = cx.weak_entity();
        undo_toast::push_undo_toast::<WorkflowUndoNotification>(
            window,
            message,
            move |window, cx| {
                let _ = undo_view.update(cx, |this, cx| {
                    if let Some(current_graph) = this.selected_graph().cloned() {
                        this.persist_graph_definition(
                            &current_graph,
                            prev_nodes.clone(),
                            prev_edges.clone(),
                            Some(window),
                            cx,
                        );
                    }
                });
            },
            cx,
        );
    }

    fn submit_followup_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let note = self.followup_input.read(cx).value().trim().to_string();
        if note.is_empty() {
            return;
        }
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };

        // 1. If a step currently has a live running session, forward directly into it.
        if let Some(live_session_id) = self
            .steps
            .iter()
            .find(|s| {
                matches!(
                    s.status,
                    AutomationRunStepStatus::Running | AutomationRunStepStatus::WaitingForApproval
                )
            })
            .and_then(|s| s.session_id.clone())
        {
            cx.emit(WorkflowFlowchartEvent::InjectStepFollowup {
                session_id: live_session_id,
                note: note.clone(),
            });
        }

        // 2. Append to running and downstream unstarted step templates without advancing the flow.
        let updated_nodes = append_workflow_followup_note(&graph, &self.steps, &note);
        let edges: Vec<AutomationEdgeCreateRequest> = graph
            .edges
            .iter()
            .map(|e| AutomationEdgeCreateRequest {
                source_node_id: e.source_node_id.clone(),
                target_node_id: e.target_node_id.clone(),
                condition: e.condition.clone(),
            })
            .collect();
        self.followup_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.synced_inspector_node_id = None;
        self.persist_graph_definition(&graph, updated_nodes, edges, Some(window), cx);
    }

    fn persist_graph_definition(
        &mut self,
        graph: &AutomationGraph,
        nodes: Vec<AutomationNodeCreateRequest>,
        edges: Vec<AutomationEdgeCreateRequest>,
        _window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let request = AutomationGraphDefinitionUpdateRequest {
            graph_id: graph.id.clone(),
            nodes,
            edges,
            expected_version: Some(graph.version),
        };
        self.mutating = true;
        self.error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = backend
                .management()
                .replace_automation_definition(MutationRequest::new(request))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.mutating = false;
                match result {
                    Ok(updated) => {
                        if let Some(slot) = this.graphs.iter_mut().find(|g| g.id == updated.id) {
                            *slot = updated;
                        }
                        this.synced_inspector_node_id = None;
                        this.emit_summary(cx);
                    }
                    Err(error) => {
                        this.error = Some(error.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_left_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let owner = cx.entity_id();
        let glide_color = glide_fill::glide_surface_color(cx);
        let selected_id = self.selected_graph_id.as_ref();

        let mut list = v_flex()
            .id("workflow-rail-list")
            .relative()
            .flex_1()
            .min_h_0()
            .gap_1()
            .px_2()
            .py_2()
            .track_scroll(&self.rail_scroll)
            .overflow_y_scroll()
            .pinned_scrollbar(&self.rail_scroll, ScrollbarAxis::Vertical)
            .on_hover(glide_fill::glide_container_listener(
                owner,
                WORKFLOW_RAIL_HOVER_TRACK,
            ))
            .child(glide_fill::glide_backdrop(
                WORKFLOW_RAIL_HOVER_TRACK,
                glide_color,
                false,
            ));

        if self.graphs.is_empty() {
            list = list.child(
                div()
                    .w_full()
                    .min_w_0()
                    .px_2()
                    .py_3()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale::text(
                        "Pick a multi-agent template below to create your first visual workflow.",
                        "选择下方多 Agent 模板，立即创建你的第一条可视化工作流。",
                        "選擇下方多 Agent 範本，立即建立你的第一條視覺化工作流。",
                    )),
            );
        }

        for graph in &self.graphs {
            let is_selected = selected_id == Some(&graph.id);
            let gid = graph.id.clone();
            let archive_id = graph.id.clone();
            let row_key = SharedString::from(format!("wf-rail-{}", graph.id.as_str()));
            let step_count = graph.nodes.len();
            let has_cross_agent = graph.nodes.iter().any(|n| {
                effective_node_provider(n, graph.provider_kind)
                    .is_some_and(|p| graph.provider_kind.is_some_and(|d| p != d))
            });

            list = list.child(
                h_flex()
                    .id(row_key.clone())
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .px_2p5()
                    .py_2()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .on_hover(glide_fill::glide_row_listener(
                        owner,
                        WORKFLOW_RAIL_HOVER_TRACK,
                        row_key.clone(),
                        is_selected,
                    ))
                    .on_prepaint(glide_fill::glide_row_prepaint(
                        WORKFLOW_RAIL_HOVER_TRACK,
                        row_key,
                        glide_fill::GLIDE_ROW_RADIUS_MD,
                        is_selected,
                    ))
                    .when(is_selected, |this| {
                        this.bg(cx.theme().accent)
                            .border_1()
                            .border_color(cx.theme().border)
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.select_graph(gid.clone(), cx);
                    }))
                    .child(
                        Icon::default()
                            .path("icons/vibex/workflow.svg")
                            .size(px(15.0))
                            .flex_none()
                            .text_color(if is_selected {
                                cx.theme().primary
                            } else {
                                cx.theme().muted_foreground
                            }),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(graph.title.clone()),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "{step_count} {}",
                                        locale::text("steps", "步", "步")
                                    ))
                                    .when(has_cross_agent, |this| {
                                        this.child("·").child(locale::text(
                                            "Multi-agent",
                                            "异构协同",
                                            "異構協同",
                                        ))
                                    }),
                            ),
                    )
                    .child(
                        Button::new(format!("archive-wf-{}", archive_id.as_str()))
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(24.0))
                            .icon(Icon::default().path("icons/vibex/archive.svg"))
                            .tooltip(locale::text("Archive workflow", "归档工作流", "封存工作流"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.archive_graph_with_undo(archive_id.clone(), window, cx);
                            })),
                    ),
            );
        }

        let mut templates = v_flex()
            .flex_none()
            .border_t_1()
            .border_color(cx.theme().border.opacity(0.75))
            .p_2p5()
            .gap_1p5()
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .font_medium()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale::text(
                        "Quick templates",
                        "快速创建模板",
                        "快速建立範本",
                    )),
            );

        for template in WorkflowTemplateKind::ALL {
            let (id, label, icon_path) = match template {
                WorkflowTemplateKind::FeatureDevelopment => (
                    "wf-tpl-feature",
                    locale::text(
                        "Feature dev (Claude + Codex)",
                        "功能开发（Claude + Codex 交叉审查）",
                        "功能開發（Claude + Codex 交叉審查）",
                    ),
                    "icons/vibex/rocket.svg",
                ),
                WorkflowTemplateKind::BugInvestigation => (
                    "wf-tpl-bug",
                    locale::text(
                        "Bug fix & cross-verify",
                        "缺陷排查与独立复核",
                        "缺陷排查與獨立複核",
                    ),
                    "icons/vibex/wrench.svg",
                ),
                WorkflowTemplateKind::SecurityAudit => (
                    "wf-tpl-security",
                    locale::text(
                        "Security audit gate",
                        "安全审计与人工把关",
                        "安全審計與人工把關",
                    ),
                    "icons/vibex/shield-alert.svg",
                ),
            };
            templates = templates.child(
                Button::new(id)
                    .xsmall()
                    .outline()
                    .w_full()
                    .justify_start()
                    .disabled(self.mutating)
                    .icon(Icon::default().path(icon_path).size(px(14.0)))
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.create_from_template(template, cx);
                    })),
            );
        }

        v_flex()
            .w(px(248.0))
            .flex_none()
            .h_full()
            .min_h_0()
            .border_r_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar.opacity(0.65))
            .child(
                h_flex()
                    .flex_none()
                    .h(px(44.0))
                    .items_center()
                    .justify_between()
                    .px_3()
                    .border_b_1()
                    .border_color(cx.theme().border.opacity(0.75))
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(locale::text(
                                "Workflows",
                                "多 Agent 工作流",
                                "多 Agent 工作流",
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{}", self.graphs.len())),
                    ),
            )
            .child(list)
            .child(templates)
            .into_any_element()
    }

    fn render_flowchart_canvas(
        &self,
        layout: &FlowchartLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let zoom = self.zoom;
        let canvas_w = (layout.canvas_width * zoom).max(520.0);
        let canvas_h = (layout.canvas_height * zoom).max(420.0);
        let edges_for_paint = Arc::new(layout.edges.clone());
        let dot_color = cx.theme().border.opacity(0.45);
        let edge_forward_color = cx.theme().primary.opacity(0.72);
        let edge_loop_color = cx.theme().muted_foreground.opacity(0.78);
        let edge_branch_color = cx.theme().warning.opacity(0.78);

        let vector_layer = canvas(
            |_bounds, _window, _cx| {},
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _cx: &mut App| {
                // 1. Subtle engineering dot grid background.
                let spacing = (22.0 * zoom).max(14.0);
                let dot_sz = px(1.5);
                let ox = f32::from(bounds.origin.x);
                let oy = f32::from(bounds.origin.y);
                let bw = f32::from(bounds.size.width);
                let bh = f32::from(bounds.size.height);
                let mut y = 12.0;
                while y < bh {
                    let mut x = 12.0;
                    while x < bw {
                        window.paint_quad(
                            fill(
                                Bounds::new(point(px(ox + x), px(oy + y)), size(dot_sz, dot_sz)),
                                dot_color,
                            )
                            .corner_radii(px(1.0)),
                        );
                        x += spacing;
                    }
                    y += spacing;
                }

                // 2. Vector edges (solid forward connectors + dashed right-gutter retry loops).
                for edge in edges_for_paint.iter() {
                    let sx = ox + edge.source_x * zoom;
                    let sy = oy + edge.source_y * zoom;
                    let tx = ox + edge.target_x * zoom;
                    let ty = oy + edge.target_y * zoom;
                    match edge.kind {
                        WorkflowEdgeVisualKind::Forward | WorkflowEdgeVisualKind::Branch => {
                            let stroke_color =
                                if matches!(edge.kind, WorkflowEdgeVisualKind::Branch) {
                                    edge_branch_color
                                } else {
                                    edge_forward_color
                                };
                            let mid_y = (sy + ty) * 0.5;
                            let mut path = PathBuilder::stroke(px(1.75));
                            path.move_to(point(px(sx), px(sy)));
                            path.cubic_bezier_to(
                                point(px(tx), px(ty - 4.0)),
                                point(px(sx), px(mid_y)),
                                point(px(tx), px(mid_y)),
                            );
                            if let Ok(built) = path.build() {
                                window.paint_path(built, stroke_color);
                            }
                            paint_arrow_head(
                                window,
                                point(px(tx), px(ty)),
                                ArrowDir::Down,
                                stroke_color,
                            );
                        }
                        WorkflowEdgeVisualKind::Loopback { .. } => {
                            let gx = ox + edge.gutter_x.unwrap_or(edge.source_x + 48.0) * zoom;
                            paint_dashed_segment(
                                window,
                                (sx, sy),
                                (gx, sy),
                                edge_loop_color,
                                5.0,
                                4.0,
                            );
                            paint_dashed_segment(
                                window,
                                (gx, sy),
                                (gx, ty),
                                edge_loop_color,
                                5.0,
                                4.0,
                            );
                            paint_dashed_segment(
                                window,
                                (gx, ty),
                                (tx + 5.0, ty),
                                edge_loop_color,
                                5.0,
                                4.0,
                            );
                            paint_arrow_head(
                                window,
                                point(px(tx), px(ty)),
                                ArrowDir::Left,
                                edge_loop_color,
                            );
                        }
                    }
                }
            },
        )
        .absolute()
        .inset_0();

        let mut stage = div()
            .relative()
            .w(px(canvas_w))
            .h(px(canvas_h))
            .child(vector_layer);

        // Edge labels (especially loopback retry captions like "Changes needed · up to 3").
        for edge in &layout.edges {
            if let Some(label) = &edge.label {
                let (lx, ly) = match edge.kind {
                    WorkflowEdgeVisualKind::Loopback { .. } => (
                        edge.gutter_x.unwrap_or(edge.source_x + 48.0) * zoom + 8.0,
                        ((edge.source_y + edge.target_y) * 0.5) * zoom - 10.0,
                    ),
                    _ => (
                        ((edge.source_x + edge.target_x) * 0.5) * zoom + 8.0,
                        ((edge.source_y + edge.target_y) * 0.5) * zoom - 10.0,
                    ),
                };
                stage = stage.child(
                    div()
                        .absolute()
                        .left(px(lx))
                        .top(px(ly))
                        .px_2()
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .bg(cx.theme().background.opacity(0.92))
                        .border_1()
                        .border_color(cx.theme().border.opacity(0.7))
                        .text_size(px(11.0))
                        .text_color(cx.theme().muted_foreground)
                        .child(label.clone()),
                );
            }
        }

        // Interactive node cards.
        for node in &layout.nodes {
            stage = stage.child(self.render_node_card(node, zoom, cx));
        }

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded(px(12.0))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx
                .theme()
                .secondary
                .opacity(if cx.theme().is_dark() { 0.35 } else { 0.45 }))
            .overflow_hidden()
            .child(
                div()
                    .id("workflow-flowchart-scroll")
                    .size_full()
                    .track_scroll(&self.canvas_scroll)
                    .overflow_scroll()
                    .child(stage),
            )
            // Floating zoom controls at bottom-left of canvas (matching Kettu).
            .child(
                h_flex()
                    .absolute()
                    .left_3()
                    .bottom_3()
                    .items_center()
                    .gap_1()
                    .p_1()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background.opacity(0.94))
                    .child(
                        Button::new("wf-zoom-out")
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(24.0))
                            .icon(IconName::Minus)
                            .tooltip(locale::text("Zoom out", "缩小", "縮小"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom = (this.zoom - ZOOM_STEP).clamp(MIN_ZOOM, MAX_ZOOM);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{}%", (self.zoom * 100.0).round() as i32)),
                    )
                    .child(
                        Button::new("wf-zoom-in")
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(24.0))
                            .icon(IconName::Plus)
                            .tooltip(locale::text("Zoom in", "放大", "放大"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom = (this.zoom + ZOOM_STEP).clamp(MIN_ZOOM, MAX_ZOOM);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("wf-zoom-fit")
                            .xsmall()
                            .ghost()
                            .compact()
                            .h(px(24.0))
                            .px_1p5()
                            .label(locale::text("Reset", "重置", "重設"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom = 1.0;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_node_card(
        &self,
        node: &FlowchartNodeLayout,
        zoom: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_selected = self.selected_node_id.as_ref() == Some(&node.node_id);
        let node_id = node.node_id.clone();
        let (status_color, status_text) = node_status_presentation(node, cx);
        let provider_subtitle = node_provider_subtitle(node);
        let icon_path = node_icon_path(node);

        let border_color = if is_selected || node.status == WorkflowNodeStatus::Running {
            cx.theme().primary
        } else if node.status == WorkflowNodeStatus::WaitingForApproval {
            cx.theme().warning
        } else if node.status == WorkflowNodeStatus::Failed {
            cx.theme().danger
        } else {
            cx.theme().border
        };

        v_flex()
            .id(SharedString::from(format!(
                "wf-node-{}",
                node.node_id.as_str()
            )))
            .absolute()
            .left(px(node.x * zoom))
            .top(px(node.y * zoom))
            .w(px(node.width * zoom))
            .min_h(px(node.height * zoom))
            .p_3()
            .gap_1p5()
            .rounded(px(10.0))
            .border_1()
            .when(is_selected || node.status.is_active(), |this| {
                this.border_2()
            })
            .border_color(border_color)
            .bg(cx.theme().background)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.select_node(node_id.clone(), window, cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::default()
                            .path(icon_path)
                            .size(px(15.0))
                            .flex_none()
                            .text_color(if node.status.is_active() {
                                cx.theme().primary
                            } else {
                                cx.theme().foreground.opacity(0.85)
                            }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(node.title.clone()),
                    )
                    .when(node.cross_agent_handoff, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .px_1p5()
                                .py(px(1.0))
                                .rounded(px(5.0))
                                .bg(cx.theme().primary.opacity(0.14))
                                .text_size(px(10.0))
                                .font_medium()
                                .text_color(cx.theme().primary)
                                .child(locale::text("Another agent", "异构交叉", "異構交叉")),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(provider_subtitle),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .px_1p5()
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(status_color.opacity(0.12))
                            .text_size(px(11.0))
                            .font_medium()
                            .text_color(status_color)
                            .child(status_text),
                    )
                    .when_some(node.session_id.clone(), |this, sid| {
                        this.child(
                            Button::new(format!("wf-open-session-{}", node.node_id.as_str()))
                                .xsmall()
                                .ghost()
                                .compact()
                                .h(px(20.0))
                                .px_1p5()
                                .label(locale::text("Session", "会话", "會話"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(WorkflowFlowchartEvent::OpenStepSession(sid.clone()));
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_timeline_mode(&self, layout: &FlowchartLayout, cx: &mut Context<Self>) -> AnyElement {
        let owner = cx.entity_id();
        let glide_color = glide_fill::glide_popover_color(cx);

        let mut list = v_flex()
            .id("workflow-timeline-list")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .gap_1p5()
            .p_3()
            .rounded(px(12.0))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .overflow_y_scroll()
            .on_hover(glide_fill::glide_container_listener(
                owner,
                WORKFLOW_TIMELINE_HOVER_TRACK,
            ))
            .child(glide_fill::glide_backdrop(
                WORKFLOW_TIMELINE_HOVER_TRACK,
                glide_color,
                false,
            ));

        for (ix, node) in layout.nodes.iter().enumerate() {
            let is_selected = self.selected_node_id.as_ref() == Some(&node.node_id);
            let node_id = node.node_id.clone();
            let row_key = SharedString::from(format!("wf-tl-{}", node.node_id.as_str()));
            let (status_color, status_text) = node_status_presentation(node, cx);

            list = list.child(
                h_flex()
                    .id(row_key.clone())
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2p5()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .on_hover(glide_fill::glide_row_listener(
                        owner,
                        WORKFLOW_TIMELINE_HOVER_TRACK,
                        row_key.clone(),
                        is_selected,
                    ))
                    .on_prepaint(glide_fill::glide_row_prepaint(
                        WORKFLOW_TIMELINE_HOVER_TRACK,
                        row_key,
                        glide_fill::GLIDE_ROW_RADIUS_MD,
                        is_selected,
                    ))
                    .when(is_selected, |this| {
                        this.bg(cx.theme().accent)
                            .border_1()
                            .border_color(cx.theme().border)
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.select_node(node_id.clone(), window, cx);
                    }))
                    .child(
                        div()
                            .flex_none()
                            .size(px(22.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(status_color.opacity(0.15))
                            .text_xs()
                            .font_semibold()
                            .text_color(status_color)
                            .child(format!("{}", ix + 1)),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap(px(2.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child(node.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(node_provider_subtitle(node)),
                                    ),
                            )
                            .when(!node.prompt_excerpt.is_empty(), |this| {
                                this.child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(node.prompt_excerpt.clone()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_2()
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .bg(status_color.opacity(0.12))
                            .text_xs()
                            .font_medium()
                            .text_color(status_color)
                            .child(status_text),
                    )
                    .when_some(node.session_id.clone(), |this, sid| {
                        this.child(
                            Button::new(format!("wf-tl-open-{}", node.node_id.as_str()))
                                .xsmall()
                                .secondary()
                                .label(locale::text("Open session", "打开会话", "開啟會話"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(WorkflowFlowchartEvent::OpenStepSession(sid.clone()));
                                })),
                        )
                    }),
            );
        }

        list.into_any_element()
    }

    fn render_step_inspector(&self, graph: &AutomationGraph, cx: &mut Context<Self>) -> AnyElement {
        let Some(selected_id) = self.selected_node_id.as_ref() else {
            return div().into_any_element();
        };
        let Some(node_idx) = graph.nodes.iter().position(|n| n.id == *selected_id) else {
            return div().into_any_element();
        };
        let node = &graph.nodes[node_idx];
        let step_session_id = self
            .steps
            .iter()
            .find(|s| s.node_id == node.id)
            .and_then(|s| s.session_id.clone());
        let has_retry_loop = node_idx > 0
            && graph.edges.iter().any(|e| {
                e.source_node_id == node.id
                    && e.target_node_id == graph.nodes[node_idx - 1].id
                    && e.condition.kind == AutomationEdgeConditionKind::OnFailure
            });

        let kind_options = [
            (
                AutomationNodeKind::AgentPrompt,
                locale::text("Agent", "Agent", "Agent"),
            ),
            (
                AutomationNodeKind::ApprovalGate,
                locale::text("Gate", "人工把关", "人工把關"),
            ),
            (
                AutomationNodeKind::TerminalCheck,
                locale::text("Check", "检查", "檢查"),
            ),
            (AutomationNodeKind::GitCheck, "Git"),
            (
                AutomationNodeKind::FileCheck,
                locale::text("File", "文件", "檔案"),
            ),
        ];
        let provider_options = [
            (ProviderKind::Claude, "Claude"),
            (ProviderKind::Codex, "Codex"),
            (ProviderKind::Acp, "ACP"),
        ];

        v_flex()
            .w(px(312.0))
            .flex_none()
            .h_full()
            .min_h_0()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .flex_none()
                    .h(px(44.0))
                    .items_center()
                    .justify_between()
                    .px_3()
                    .border_b_1()
                    .border_color(cx.theme().border.opacity(0.75))
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(locale::text("Step inspector", "步骤配置", "步驟設定")),
                    )
                    .child(
                        Button::new("wf-close-inspector")
                            .xsmall()
                            .ghost()
                            .compact()
                            .size(px(24.0))
                            .icon(IconName::Close)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("workflow-inspector-body")
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .gap_3()
                    .track_scroll(&self.inspector_scroll)
                    .overflow_y_scroll()
                    .pinned_scrollbar(&self.inspector_scroll, ScrollbarAxis::Vertical)
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(locale::text("Title", "步骤名称", "步驟名稱")),
                            )
                            .child(Input::new(&self.node_title_input).small()),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(locale::text("Step type", "节点类型", "節點類型")),
                            )
                            .child(h_flex().flex_wrap().gap_1().children(
                                kind_options.into_iter().map(|(kind, label)| {
                                    let active = self.editing_node_kind == kind;
                                    Button::new(format!("wf-kind-{kind:?}"))
                                        .xsmall()
                                        .selected(active)
                                        .map(|b| if active { b.primary() } else { b.outline() })
                                        .label(label)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.editing_node_kind = kind;
                                            cx.notify();
                                        }))
                                }),
                            )),
                    )
                    .when(
                        self.editing_node_kind == AutomationNodeKind::AgentPrompt,
                        |this| {
                            this.child(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(locale::text(
                                                "Assigned Agent",
                                                "执行 Agent（支持异构交叉审查）",
                                                "執行 Agent（支援異構交叉審查）",
                                            )),
                                    )
                                    .child(h_flex().gap_1p5().children(
                                        provider_options.into_iter().map(|(provider, label)| {
                                            let active = self.editing_node_provider == provider;
                                            Button::new(format!("wf-provider-{provider}"))
                                                .xsmall()
                                                .selected(active)
                                                .map(
                                                    |b| {
                                                        if active {
                                                            b.primary()
                                                        } else {
                                                            b.outline()
                                                        }
                                                    },
                                                )
                                                .label(label)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.editing_node_provider = provider;
                                                    cx.notify();
                                                }))
                                        }),
                                    )),
                            )
                        },
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(locale::text(
                                        "Prompt / Rule",
                                        "提示词 / 规则说明",
                                        "提示詞 / 規則說明",
                                    )),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_h(px(108.0))
                                    .rounded(px(8.0))
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .p_2()
                                    .child(
                                        Textarea::new(&self.node_prompt_input).appearance(false),
                                    ),
                            ),
                    )
                    .when(node_idx > 0, |this| {
                        this.child(
                            Button::new("wf-toggle-loopback")
                                .small()
                                .outline()
                                .w_full()
                                .justify_start()
                                .icon(
                                    Icon::default()
                                        .path("icons/vibex/rotate-ccw.svg")
                                        .size(px(14.0)),
                                )
                                .label(if has_retry_loop {
                                    locale::text(
                                        "Remove retry loop to previous step",
                                        "移除打回上一步循环",
                                        "移除退回上一步迴圈",
                                    )
                                } else {
                                    locale::text(
                                        "Add failure retry loop to previous step",
                                        "添加不通过打回上一步循环（最多 3 次）",
                                        "新增未通過退回上一步迴圈（最多 3 次）",
                                    )
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_retry_loop_for_selected_step(window, cx);
                                })),
                        )
                    })
                    .when_some(step_session_id, |this, sid| {
                        this.child(
                            Button::new("wf-inspector-open-session")
                                .small()
                                .secondary()
                                .w_full()
                                .icon(
                                    Icon::default()
                                        .path("icons/vibex/message-square.svg")
                                        .size(px(14.0)),
                                )
                                .label(locale::text(
                                    "Open step session",
                                    "进入该步骤会话",
                                    "進入該步驟會話",
                                ))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(WorkflowFlowchartEvent::OpenStepSession(sid.clone()));
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(cx.theme().border.opacity(0.75))
                    .child(
                        Button::new("wf-delete-step")
                            .small()
                            .ghost()
                            .disabled(self.mutating || graph.nodes.len() <= 1)
                            .icon(
                                Icon::default()
                                    .path("icons/vibex/trash-2.svg")
                                    .size(px(14.0)),
                            )
                            .label(locale::text("Remove", "移除", "移除"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.delete_selected_step_with_undo(window, cx);
                            })),
                    )
                    .child(
                        Button::new("wf-save-step")
                            .small()
                            .primary()
                            .disabled(self.mutating)
                            .icon(IconName::Check)
                            .label(locale::text("Save step", "保存步骤", "儲存步驟"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_selected_step(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}

impl Render for WorkflowFlowchartView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_inspector_fields(window, cx);
        let selected_graph = self.selected_graph().cloned();
        let latest_run = self.latest_run().cloned();

        let main_stage: AnyElement = if let Some(graph) = selected_graph.as_ref() {
            let layout = layout_workflow_flowchart(graph, &self.steps, unix_timestamp_ms());
            let progress_pct = if layout.total_steps == 0 {
                0.0
            } else {
                (layout.completed_steps as f32 / layout.total_steps as f32) * 100.0
            };
            let is_running = latest_run.as_ref().is_some_and(|r| {
                matches!(
                    r.status,
                    AutomationRunStatus::Running | AutomationRunStatus::Queued
                )
            });
            let is_waiting = latest_run
                .as_ref()
                .is_some_and(|r| r.status == AutomationRunStatus::WaitingForApproval);
            let branch_text = self
                .branch_label
                .clone()
                .unwrap_or_else(|| self.workspace_root.clone());

            h_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .min_h_0()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .min_h_0()
                        .p_4()
                        .gap_3()
                        // Top bar with progress ring, title, Flowchart|Timeline switcher & Run action.
                        .child(
                            h_flex()
                                .flex_none()
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .flex_1()
                                        .items_center()
                                        .gap_2p5()
                                        .child(
                                            ProgressCircle::new("wf-header-progress")
                                                .value(progress_pct)
                                                .color(if is_waiting {
                                                    cx.theme().warning
                                                } else if layout.completed_steps
                                                    == layout.total_steps
                                                    && layout.total_steps > 0
                                                {
                                                    cx.theme().success
                                                } else {
                                                    cx.theme().primary
                                                })
                                                .size(px(22.0)),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_base()
                                                .font_semibold()
                                                .text_color(cx.theme().foreground)
                                                .child(graph.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(px(6.0))
                                                .bg(cx.theme().muted.opacity(0.65))
                                                .text_xs()
                                                .font_medium()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(format_workflow_progress_fraction(
                                                    layout.completed_steps,
                                                    layout.total_steps,
                                                )),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .flex_none()
                                        .items_center()
                                        .gap_2()
                                        // Segmented Flowchart | Timeline switcher
                                        .child(
                                            h_flex()
                                                .p(px(2.0))
                                                .gap(px(2.0))
                                                .rounded(px(8.0))
                                                .bg(cx.theme().muted.opacity(0.6))
                                                .child(
                                                    Button::new("wf-mode-flowchart")
                                                        .xsmall()
                                                        .map(|b| {
                                                            if self.view_mode
                                                                == FlowchartViewMode::Flowchart
                                                            {
                                                                b.secondary()
                                                            } else {
                                                                b.ghost()
                                                            }
                                                        })
                                                        .label(locale::text(
                                                            "Flowchart",
                                                            "流程图",
                                                            "流程圖",
                                                        ))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.view_mode =
                                                                FlowchartViewMode::Flowchart;
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    Button::new("wf-mode-timeline")
                                                        .xsmall()
                                                        .map(|b| {
                                                            if self.view_mode
                                                                == FlowchartViewMode::Timeline
                                                            {
                                                                b.secondary()
                                                            } else {
                                                                b.ghost()
                                                            }
                                                        })
                                                        .label(locale::text(
                                                            "Timeline",
                                                            "时间线",
                                                            "時間軸",
                                                        ))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.view_mode =
                                                                FlowchartViewMode::Timeline;
                                                            cx.notify();
                                                        })),
                                                ),
                                        )
                                        .child(
                                            Button::new("wf-add-step")
                                                .small()
                                                .outline()
                                                .disabled(self.mutating)
                                                .icon(IconName::Plus)
                                                .label(locale::text(
                                                    "Add step",
                                                    "添加步骤",
                                                    "新增步驟",
                                                ))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.add_step(window, cx);
                                                })),
                                        )
                                        .when(is_running, |this| {
                                            this.child(
                                                Button::new("wf-cancel-run")
                                                    .small()
                                                    .danger()
                                                    .disabled(self.mutating)
                                                    .icon(
                                                        Icon::default()
                                                            .path("icons/vibex/pause.svg")
                                                            .size(px(14.0)),
                                                    )
                                                    .label(locale::text("Stop", "停止", "停止"))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.cancel_active_run(cx);
                                                    })),
                                            )
                                        })
                                        .when(!is_running, |this| {
                                            this.child(
                                                Button::new("wf-run-flow")
                                                    .small()
                                                    .primary()
                                                    .disabled(self.mutating)
                                                    .icon(IconName::Play)
                                                    .label(if is_waiting {
                                                        locale::text(
                                                            "Resume",
                                                            "继续执行",
                                                            "繼續執行",
                                                        )
                                                    } else {
                                                        locale::text("Run", "运行", "執行")
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.start_or_resume_run(cx);
                                                    })),
                                            )
                                        })
                                        .child(
                                            Button::new("wf-toggle-inspector")
                                                .small()
                                                .ghost()
                                                .compact()
                                                .size(px(28.0))
                                                .icon(
                                                    Icon::default()
                                                        .path("icons/vibex/sidebar-right.svg")
                                                        .size(px(15.0)),
                                                )
                                                .tooltip(locale::text(
                                                    "Toggle step inspector",
                                                    "切换步骤配置栏",
                                                    "切換步驟設定欄",
                                                ))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.inspector_open = !this.inspector_open;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                        .when_some(self.error.clone(), |this, err| {
                            this.child(
                                h_flex()
                                    .flex_none()
                                    .w_full()
                                    .items_center()
                                    .gap_2()
                                    .px_3()
                                    .py_2()
                                    .rounded(px(8.0))
                                    .border_1()
                                    .border_color(cx.theme().danger.opacity(0.4))
                                    .bg(cx.theme().danger.opacity(0.08))
                                    .text_xs()
                                    .text_color(cx.theme().danger)
                                    .child(err),
                            )
                        })
                        // Canvas or Timeline body
                        .child(match self.view_mode {
                            FlowchartViewMode::Flowchart => {
                                self.render_flowchart_canvas(&layout, cx)
                            }
                            FlowchartViewMode::Timeline => self.render_timeline_mode(&layout, cx),
                        })
                        // Bottom global follow-up composer ("Add to task for running step and every step after it")
                        .child(
                            v_flex()
                                .flex_none()
                                .w_full()
                                .rounded(px(12.0))
                                .border_1()
                                .border_color(cx.theme().border)
                                .bg(cx.theme().background)
                                .p_2p5()
                                .gap_2()
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_end()
                                        .gap_2()
                                        .child(div().flex_1().min_w_0().max_h(px(72.0)).child(
                                            Textarea::new(&self.followup_input).appearance(false),
                                        ))
                                        .child(
                                            Button::new("wf-submit-followup")
                                                .small()
                                                .primary()
                                                .compact()
                                                .size(px(30.0))
                                                .disabled(self.mutating)
                                                .icon(
                                                    Icon::default()
                                                        .path("icons/vibex/send.svg")
                                                        .size(px(14.0)),
                                                )
                                                .tooltip(locale::text(
                                                    "Add note to active and upcoming steps",
                                                    "向当前及后续步骤追加要求",
                                                    "向目前及後續步驟追加要求",
                                                ))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.submit_followup_note(window, cx);
                                                })),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .pt_1()
                                        .border_t_1()
                                        .border_color(cx.theme().border.opacity(0.6))
                                        .child(
                                            h_flex()
                                                .min_w_0()
                                                .items_center()
                                                .gap_1p5()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(
                                                    Icon::default()
                                                        .path("icons/vibex/git-branch.svg")
                                                        .size(px(12.0)),
                                                )
                                                .child(div().truncate().child(branch_text)),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(locale::text(
                                                    "Adding doesn't advance the flow",
                                                    "追加要求不会打断或提前推进流程",
                                                    "追加要求不會中斷或提前推進流程",
                                                )),
                                        ),
                                ),
                        ),
                )
                .when(
                    self.inspector_open && self.selected_node_id.is_some(),
                    |this| this.child(self.render_step_inspector(graph, cx)),
                )
                .into_any_element()
        } else {
            v_flex()
                .flex_1()
                .size_full()
                .items_center()
                .justify_center()
                .p_6()
                .gap_3()
                .child(
                    Icon::default()
                        .path("icons/vibex/workflow.svg")
                        .size(px(36.0))
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .text_base()
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(locale::text(
                            "Visual Multi-Agent Workflows",
                            "可视化异构多 Agent 工作流",
                            "視覺化異構多 Agent 工作流",
                        )),
                )
                .child(
                    div()
                        .max_w(px(460.0))
                        .text_center()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "Orchestrate Claude, Codex, and human approval gates in one live flowchart with automatic review loops and mid-flight follow-up guidance.",
                            "在一张实时流程图里编排 Claude、Codex 与人工把关节点，支持交叉审查自动打回循环和运行中不中断补充要求。",
                            "在一張即時流程圖裡編排 Claude、Codex 與人工把關節點，支援交叉審查自動退回迴圈與執行中不中斷補充要求。",
                        )),
                )
                .child(
                    Button::new("wf-empty-create-feature")
                        .primary()
                        .disabled(self.mutating)
                        .icon(Icon::default().path("icons/vibex/rocket.svg").size(px(15.0)))
                        .label(locale::text(
                            "Create Feature Development Workflow",
                            "创建「功能开发 + 交叉审查」工作流",
                            "建立「功能開發 + 交叉審查」工作流",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.create_from_template(WorkflowTemplateKind::FeatureDevelopment, cx);
                        })),
                )
                .into_any_element()
        };

        h_flex()
            .id("workflow-flowchart-root")
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .child(self.render_left_rail(cx))
            .child(main_stage)
    }
}

fn node_to_create_request(node: &AutomationNode) -> AutomationNodeCreateRequest {
    AutomationNodeCreateRequest {
        id: Some(node.id.clone()),
        kind: node.kind,
        title: node.title.clone(),
        config: node.config.clone(),
        position: node.position.clone(),
    }
}

fn node_icon_path(node: &FlowchartNodeLayout) -> &'static str {
    match node.kind {
        AutomationNodeKind::ApprovalGate => "icons/vibex/shield-alert.svg",
        AutomationNodeKind::FileCheck => "icons/vibex/file-code.svg",
        AutomationNodeKind::GitCheck => "icons/vibex/git-branch.svg",
        AutomationNodeKind::TerminalCheck => "icons/vibex/terminal.svg",
        AutomationNodeKind::AgentPrompt => match node.provider_kind {
            Some(ProviderKind::Claude) => "icons/vibex/claude.svg",
            Some(ProviderKind::Codex) => "icons/vibex/openai.svg",
            Some(ProviderKind::Acp) | None => "icons/vibex/sparkles.svg",
        },
    }
}

fn node_provider_subtitle(node: &FlowchartNodeLayout) -> String {
    match node.kind {
        AutomationNodeKind::ApprovalGate => locale::text(
            "Human approval gate · You see it",
            "人工把关节点 · 等你确认",
            "人工把關節點 · 等你確認",
        )
        .to_string(),
        AutomationNodeKind::TerminalCheck => {
            locale::text("Verification check", "命令校验步骤", "命令校驗步驟").to_string()
        }
        AutomationNodeKind::GitCheck => {
            locale::text("Git policy check", "Git 状态校验", "Git 狀態校驗").to_string()
        }
        AutomationNodeKind::FileCheck => {
            locale::text("Workspace file check", "文件规则校验", "檔案規則校驗").to_string()
        }
        AutomationNodeKind::AgentPrompt => match node.provider_kind {
            Some(ProviderKind::Claude) => "Claude Code".to_string(),
            Some(ProviderKind::Codex) => "Codex".to_string(),
            Some(ProviderKind::Acp) => "ACP Agent".to_string(),
            None => locale::text("Picked when it starts", "启动时自动分配", "啟動時自動分配")
                .to_string(),
        },
    }
}

fn node_status_presentation(node: &FlowchartNodeLayout, cx: &App) -> (gpui::Hsla, String) {
    let dur = node
        .duration_label
        .as_deref()
        .map(|d| format!(" · {d}"))
        .unwrap_or_default();
    match node.status {
        WorkflowNodeStatus::Succeeded => (
            cx.theme().success,
            format!("{}{dur}", locale::text("Done", "已完成", "已完成")),
        ),
        WorkflowNodeStatus::Running => (
            cx.theme().primary,
            format!("{}{dur}", locale::text("Running", "运行中", "執行中")),
        ),
        WorkflowNodeStatus::WaitingForApproval => (
            cx.theme().warning,
            locale::text("Waiting for you", "等你把关", "等你把關").to_string(),
        ),
        WorkflowNodeStatus::Failed => (
            cx.theme().danger,
            locale::text("Failed", "失败", "失敗").to_string(),
        ),
        WorkflowNodeStatus::Queued => (
            cx.theme().info,
            locale::text("Queued", "排队中", "排隊中").to_string(),
        ),
        WorkflowNodeStatus::Skipped => (
            cx.theme().muted_foreground,
            locale::text("Skipped", "已跳过", "已略過").to_string(),
        ),
        WorkflowNodeStatus::Canceled => (
            cx.theme().muted_foreground,
            locale::text("Canceled", "已取消", "已取消").to_string(),
        ),
        WorkflowNodeStatus::NotStarted => (
            cx.theme().muted_foreground,
            locale::text("Not started", "未开始", "未開始").to_string(),
        ),
    }
}

enum ArrowDir {
    Down,
    Left,
}

fn paint_arrow_head(window: &mut Window, tip: Point<Pixels>, dir: ArrowDir, color: gpui::Hsla) {
    let mut path = PathBuilder::fill();
    let tx = f32::from(tip.x);
    let ty = f32::from(tip.y);
    match dir {
        ArrowDir::Down => {
            path.move_to(point(px(tx), px(ty)));
            path.line_to(point(px(tx - 4.5), px(ty - 7.0)));
            path.line_to(point(px(tx + 4.5), px(ty - 7.0)));
            path.close();
        }
        ArrowDir::Left => {
            path.move_to(point(px(tx), px(ty)));
            path.line_to(point(px(tx + 7.0), px(ty - 4.5)));
            path.line_to(point(px(tx + 7.0), px(ty + 4.5)));
            path.close();
        }
    }
    if let Ok(built) = path.build() {
        window.paint_path(built, color);
    }
}

fn paint_dashed_segment(
    window: &mut Window,
    start: (f32, f32),
    end: (f32, f32),
    color: gpui::Hsla,
    dash: f32,
    gap: f32,
) {
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    let len = (dx * dx + dy * dy).sqrt();
    if len <= 0.5 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let mut dist = 0.0;
    while dist < len {
        let seg_end = (dist + dash).min(len);
        let mut path = PathBuilder::stroke(px(1.5));
        path.move_to(point(px(start.0 + ux * dist), px(start.1 + uy * dist)));
        path.line_to(point(
            px(start.0 + ux * seg_end),
            px(start.1 + uy * seg_end),
        ));
        if let Ok(built) = path.build() {
            window.paint_path(built, color);
        }
        dist += dash + gap;
    }
}
