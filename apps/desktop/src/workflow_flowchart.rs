//! Desktop Native Shell (`nsh`) host for Visual Heterogeneous Multi-Agent
//! Workflows (`WorkflowFlowchartView`).
//!
//! Mounts [`crate::workflow_nsh::WorkflowNshRoot`] via
//! [`crate::nsh_host::mount_nsh_view`], pushing dirty-gated
//! [`WorkflowNshSnapshot`] updates over [`WorkflowNshBridge`] and executing
//! [`WorkflowNshCommand`] mutations against [`BackendFacade::management()`]
//! with 6-second optimistic Undo toasts.

use futures_util::StreamExt as _;
use gpui::{
    Context, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Task, Window, div,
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
    WorkflowTemplateKind, append_workflow_followup_note, build_workflow_template_request,
    effective_node_provider, layout_workflow_flowchart,
};

use crate::{
    locale,
    nsh_host::{
        NshSurfaceHost, build_nsh_theme_palette, current_nsh_appearance, current_nsh_locale,
        mount_nsh_view,
    },
    undo_toast,
    workflow_nsh::{
        WorkflowInspectorSnapshot, WorkflowNshBridge, WorkflowNshCommand, WorkflowNshRoot,
        WorkflowNshSnapshot, WorkflowNshViewMode, WorkflowRailItem,
    },
};

const MIN_ZOOM: f32 = 0.65;
const MAX_ZOOM: f32 = 1.45;

struct WorkflowUndoNotification;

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

    view_mode: WorkflowNshViewMode,
    selected_node_id: Option<AutomationNodeId>,
    inspector_open: bool,
    zoom: f32,

    loading: bool,
    mutating: bool,
    error: Option<String>,
    generation: u64,
    refresh_task: Option<Task<()>>,

    nsh_host: Option<NshSurfaceHost<WorkflowNshSnapshot, WorkflowNshCommand>>,
    snapshot_dirty: bool,
}

impl EventEmitter<WorkflowFlowchartEvent> for WorkflowFlowchartView {}

impl WorkflowFlowchartView {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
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
            view_mode: WorkflowNshViewMode::Flowchart,
            selected_node_id: None,
            inspector_open: false,
            zoom: 1.0,
            loading: false,
            mutating: false,
            error: None,
            generation: 0,
            refresh_task: None,
            nsh_host: None,
            snapshot_dirty: true,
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
            self.snapshot_dirty = true;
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
        self.snapshot_dirty = true;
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
        self.snapshot_dirty = true;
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
                        this.snapshot_dirty = true;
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
                        limit: Some(25),
                    })
                    .await
                    .unwrap_or_default(),
                None => Vec::new(),
            };

            let steps = match runs.first().map(|r| r.id.clone()) {
                Some(run_id) => backend
                    .management()
                    .automation_run_steps(AutomationRunStepListRequest {
                        run_id: Some(run_id),
                        node_id: None,
                        status: None,
                        limit: Some(200),
                    })
                    .await
                    .unwrap_or_default(),
                None => Vec::new(),
            };

            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                this.graphs = graphs;
                this.selected_graph_id = selected_id;
                this.runs = runs;
                this.steps = steps;
                if let Some(graph) = this.selected_graph() {
                    let still_valid = this
                        .selected_node_id
                        .as_ref()
                        .is_some_and(|nid| graph.nodes.iter().any(|n| n.id == *nid));
                    if !still_valid {
                        this.selected_node_id = graph.nodes.first().map(|n| n.id.clone());
                    }
                } else {
                    this.selected_node_id = None;
                }
                this.snapshot_dirty = true;
                this.emit_summary(cx);
                cx.notify();
            });
        }));
    }

    fn selected_graph(&self) -> Option<&AutomationGraph> {
        let id = self.selected_graph_id.as_ref()?;
        self.graphs.iter().find(|g| &g.id == id)
    }

    fn latest_run(&self) -> Option<&AutomationRun> {
        self.runs.first()
    }

    fn emit_summary(&self, cx: &mut Context<Self>) {
        let summary = self.live_summary();
        cx.emit(WorkflowFlowchartEvent::RunningSummaryChanged {
            running_count: summary.running_workflows + summary.waiting_approval,
            total_count: summary.total_workflows,
        });
    }

    fn build_snapshot(&self, revision: u64, cx: &mut Context<Self>) -> WorkflowNshSnapshot {
        let reduced_motion = crate::motion::reduced_motion(cx);
        let locale = current_nsh_locale();
        let palette = build_nsh_theme_palette(cx);
        let appearance = current_nsh_appearance(reduced_motion, cx);

        let selected_graph = self.selected_graph();
        let latest_run = self.latest_run();

        let graphs = self
            .graphs
            .iter()
            .map(|graph| {
                let is_selected = self.selected_graph_id.as_ref() == Some(&graph.id);
                let providers: std::collections::HashSet<ProviderKind> = graph
                    .nodes
                    .iter()
                    .filter_map(|n| effective_node_provider(n, graph.provider_kind))
                    .collect();
                let running = is_selected
                    && latest_run.is_some_and(|r| {
                        matches!(
                            r.status,
                            AutomationRunStatus::Running | AutomationRunStatus::Queued
                        )
                    });
                let waiting_approval = is_selected
                    && latest_run
                        .is_some_and(|r| r.status == AutomationRunStatus::WaitingForApproval);
                WorkflowRailItem {
                    id: graph.id.clone(),
                    title: graph.title.clone(),
                    step_count: graph.nodes.len(),
                    has_cross_agent: providers.len() > 1,
                    running,
                    waiting_approval,
                }
            })
            .collect();

        let layout = selected_graph
            .map(|graph| layout_workflow_flowchart(graph, &self.steps, unix_timestamp_ms()));

        let inspector = selected_graph.and_then(|graph| {
            let node_id = self.selected_node_id.as_ref()?;
            let node = graph.nodes.iter().find(|n| &n.id == node_id)?;
            let provider =
                effective_node_provider(node, graph.provider_kind).unwrap_or(ProviderKind::Claude);
            let prompt_body = match &node.config {
                AutomationNodeConfig::AgentPrompt(cfg) => cfg.prompt_template.clone(),
                AutomationNodeConfig::ApprovalGate(cfg) => cfg.details.clone(),
                AutomationNodeConfig::FileCheck(cfg) => cfg.path_pattern.clone(),
                AutomationNodeConfig::GitCheck(cfg) => cfg.condition.clone(),
                AutomationNodeConfig::TerminalCheck(cfg) => cfg.command_preview.clone(),
            };
            let has_retry_loop = graph.edges.iter().any(|e| {
                e.source_node_id == node.id
                    && e.condition.kind == AutomationEdgeConditionKind::OnFailure
            });
            let session_id = self
                .steps
                .iter()
                .find(|s| s.node_id == node.id)
                .and_then(|s| s.session_id.clone());

            Some(WorkflowInspectorSnapshot {
                node_id: node.id.clone(),
                title: node.title.clone(),
                kind: node.kind,
                provider,
                prompt_body,
                has_retry_loop,
                session_id,
                can_delete: graph.nodes.len() > 1,
            })
        });

        let workspace_label = self
            .branch_label
            .clone()
            .unwrap_or_else(|| self.workspace_root.clone());

        WorkflowNshSnapshot {
            revision,
            locale,
            palette,
            appearance,
            loading: self.loading,
            mutating: self.mutating,
            error: self.error.clone(),
            graphs,
            selected_graph_id: self.selected_graph_id.clone(),
            selected_graph_title: selected_graph.map(|g| g.title.clone()),
            selected_graph_description: selected_graph.and_then(|g| g.description.clone()),
            latest_run_status: latest_run.map(|r| r.status),
            layout,
            view_mode: self.view_mode,
            selected_node_id: self.selected_node_id.clone(),
            inspector_open: self.inspector_open,
            inspector,
            zoom: self.zoom,
            workspace_label,
            followup_draft: String::new(),
        }
    }

    fn ensure_nsh_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .nsh_host
            .as_ref()
            .is_some_and(|host| host.env.needs_font_table_reset(cx))
            && let Some(old) = self.nsh_host.take()
        {
            old.stop(cx);
        }

        let reduced_motion = crate::motion::reduced_motion(cx);
        if self.nsh_host.is_none() {
            let initial = self.build_snapshot(1, cx);
            let (bridge, mut command_rx) = WorkflowNshBridge::new(initial.clone());
            bridge.set_reduced_motion(reduced_motion);
            let (view, env) = mount_nsh_view::<WorkflowNshRoot, _, _>(
                "ai.vibex.workflows",
                bridge.clone(),
                reduced_motion,
                false,
                window,
                cx,
            );
            let command_task = cx.spawn_in(window, async move |this, cx| {
                while let Some(cmd) = command_rx.next().await {
                    let alive = this.update_in(cx, |this, window, cx| {
                        this.handle_nsh_command(cmd, window, cx);
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            });
            self.nsh_host = Some(NshSurfaceHost {
                view,
                bridge,
                env,
                last_snapshot: initial,
                _command_task: command_task,
            });
            self.snapshot_dirty = false;
            return;
        }

        let env_changed = self
            .nsh_host
            .as_mut()
            .is_some_and(|host| host.sync_env(reduced_motion, cx));
        if env_changed || self.snapshot_dirty {
            let rev = self
                .nsh_host
                .as_mut()
                .map(|host| host.env.next_revision())
                .unwrap_or(1);
            let next = self.build_snapshot(rev, cx);
            if let Some(host) = self.nsh_host.as_mut() {
                host.push_if_changed(next, env_changed);
            }
            self.snapshot_dirty = false;
        }
    }

    fn handle_nsh_command(
        &mut self,
        cmd: WorkflowNshCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            WorkflowNshCommand::SelectGraph(id) => {
                if self.selected_graph_id.as_ref() != Some(&id) {
                    self.selected_graph_id = Some(id);
                    self.selected_node_id = None;
                    self.inspector_open = false;
                    self.refresh(cx);
                }
            }
            WorkflowNshCommand::CreateTemplate(kind) => self.create_from_template(kind, cx),
            WorkflowNshCommand::ArchiveGraph(id) => self.archive_graph_with_undo(id, window, cx),
            WorkflowNshCommand::SetViewMode(mode) => {
                if self.view_mode != mode {
                    self.view_mode = mode;
                    self.snapshot_dirty = true;
                    cx.notify();
                }
            }
            WorkflowNshCommand::SelectNode(node_id) => {
                self.selected_node_id = Some(node_id);
                self.inspector_open = true;
                self.snapshot_dirty = true;
                cx.notify();
            }
            WorkflowNshCommand::ToggleInspector(open) => {
                self.inspector_open = open;
                if open && self.selected_node_id.is_none() {
                    self.selected_node_id = self
                        .selected_graph()
                        .and_then(|g| g.nodes.first())
                        .map(|n| n.id.clone());
                }
                self.snapshot_dirty = true;
                cx.notify();
            }
            WorkflowNshCommand::ZoomDelta(delta) => {
                self.zoom = (self.zoom + delta).clamp(MIN_ZOOM, MAX_ZOOM);
                self.snapshot_dirty = true;
                cx.notify();
            }
            WorkflowNshCommand::ZoomReset => {
                self.zoom = 1.0;
                self.snapshot_dirty = true;
                cx.notify();
            }
            WorkflowNshCommand::AddStep => self.add_step(cx),
            WorkflowNshCommand::StartOrResumeRun => self.start_or_resume_run(cx),
            WorkflowNshCommand::CancelRun => self.cancel_active_run(cx),
            WorkflowNshCommand::OpenStepSession(sid) => {
                cx.emit(WorkflowFlowchartEvent::OpenStepSession(sid));
            }
            WorkflowNshCommand::SaveInspector {
                node_id,
                title,
                kind,
                provider,
                body,
            } => self.save_step(node_id, title, kind, provider, body, cx),
            WorkflowNshCommand::ToggleRetryLoop(node_id) => {
                self.toggle_retry_loop(node_id, cx);
            }
            WorkflowNshCommand::DeleteStep(node_id) => {
                self.delete_step_with_undo(node_id, window, cx);
            }
            WorkflowNshCommand::SubmitFollowup(note) => {
                self.submit_followup_note(note, cx);
            }
        }
    }

    fn create_from_template(&mut self, kind: WorkflowTemplateKind, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let req = build_workflow_template_request(
            kind,
            self.workspace_root.clone(),
            self.workspace_mode,
            self.project_id.clone(),
            self.workspace_id.clone(),
        );
        self.mutating = true;
        self.error = None;
        self.snapshot_dirty = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = backend
                .management()
                .create_automation_graph(MutationRequest::new(req))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.mutating = false;
                match result {
                    Ok(graph) => {
                        this.selected_graph_id = Some(graph.id.clone());
                        this.selected_node_id = graph.nodes.first().map(|n| n.id.clone());
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.error = Some(error.message);
                        this.snapshot_dirty = true;
                        cx.notify();
                    }
                }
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
            self.inspector_open = false;
        }
        self.snapshot_dirty = true;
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
                    this.snapshot_dirty = true;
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
        self.snapshot_dirty = true;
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
        self.snapshot_dirty = true;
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

    fn add_step(&mut self, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let layout = layout_workflow_flowchart(&graph, &self.steps, unix_timestamp_ms());
        let last_node_id = layout.nodes.last().map(|n| n.node_id.clone());
        let last_node = last_node_id
            .as_ref()
            .and_then(|id| graph.nodes.iter().find(|n| &n.id == id))
            .or_else(|| graph.nodes.last())
            .cloned();

        let new_id = AutomationNodeId::new();
        let next_idx = graph.nodes.len() + 1;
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
        self.inspector_open = true;
        self.persist_graph_definition(&graph, nodes, edges, cx);
    }

    fn save_step(
        &mut self,
        node_id: AutomationNodeId,
        title: String,
        kind: AutomationNodeKind,
        provider: ProviderKind,
        body: String,
        cx: &mut Context<Self>,
    ) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let nodes: Vec<AutomationNodeCreateRequest> = graph
            .nodes
            .iter()
            .map(|node| {
                if node.id != node_id {
                    return node_to_create_request(node);
                }
                let next_title = if title.trim().is_empty() {
                    node.title.clone()
                } else {
                    title.trim().to_string()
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

        self.persist_graph_definition(&graph, nodes, edges, cx);
    }

    fn toggle_retry_loop(&mut self, node_id: AutomationNodeId, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let mut edges: Vec<AutomationEdgeCreateRequest> = graph
            .edges
            .iter()
            .map(|e| AutomationEdgeCreateRequest {
                source_node_id: e.source_node_id.clone(),
                target_node_id: e.target_node_id.clone(),
                condition: e.condition.clone(),
            })
            .collect();

        let existing = edges.iter().position(|e| {
            e.source_node_id == node_id
                && e.condition.kind == AutomationEdgeConditionKind::OnFailure
        });
        if let Some(pos) = existing {
            edges.remove(pos);
        } else {
            let target = graph
                .edges
                .iter()
                .find(|e| {
                    e.target_node_id == node_id
                        && e.condition.kind != AutomationEdgeConditionKind::OnFailure
                })
                .map(|e| e.source_node_id.clone());
            if let Some(target_id) = target {
                edges.push(AutomationEdgeCreateRequest {
                    source_node_id: node_id,
                    target_node_id: target_id,
                    condition: AutomationEdgeCondition {
                        kind: AutomationEdgeConditionKind::OnFailure,
                        expression: Some("Changes needed · up to 3".to_string()),
                    },
                });
            }
        }

        let nodes: Vec<AutomationNodeCreateRequest> =
            graph.nodes.iter().map(node_to_create_request).collect();
        self.persist_graph_definition(&graph, nodes, edges, cx);
    }

    fn delete_step_with_undo(
        &mut self,
        node_id: AutomationNodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(graph) = self.selected_graph().cloned() else {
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
            .find(|n| n.id == node_id)
            .map(|n| n.title.clone())
            .unwrap_or_else(|| "Step".to_string());

        let incoming: Vec<AutomationNodeId> = graph
            .edges
            .iter()
            .filter(|e| {
                e.target_node_id == node_id
                    && e.condition.kind != AutomationEdgeConditionKind::OnFailure
            })
            .map(|e| e.source_node_id.clone())
            .collect();
        let outgoing: Vec<AutomationNodeId> = graph
            .edges
            .iter()
            .filter(|e| {
                e.source_node_id == node_id
                    && e.condition.kind != AutomationEdgeConditionKind::OnFailure
            })
            .map(|e| e.target_node_id.clone())
            .collect();

        let next_nodes: Vec<AutomationNodeCreateRequest> = graph
            .nodes
            .iter()
            .filter(|n| n.id != node_id)
            .map(node_to_create_request)
            .collect();
        let mut next_edges: Vec<AutomationEdgeCreateRequest> = graph
            .edges
            .iter()
            .filter(|e| e.source_node_id != node_id && e.target_node_id != node_id)
            .map(|e| AutomationEdgeCreateRequest {
                source_node_id: e.source_node_id.clone(),
                target_node_id: e.target_node_id.clone(),
                condition: e.condition.clone(),
            })
            .collect();
        for src in &incoming {
            for dst in &outgoing {
                if src != dst {
                    next_edges.push(AutomationEdgeCreateRequest {
                        source_node_id: src.clone(),
                        target_node_id: dst.clone(),
                        condition: AutomationEdgeCondition {
                            kind: AutomationEdgeConditionKind::OnSuccess,
                            expression: None,
                        },
                    });
                }
            }
        }

        self.selected_node_id = next_nodes.first().and_then(|n| n.id.clone());
        self.persist_graph_definition(&graph, next_nodes, next_edges, cx);

        let message = match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!("已移除步骤「{removed_title}」"),
            locale::ResolvedLocale::ZhTw => format!("已移除步驟「{removed_title}」"),
            _ => format!("Removed step \"{removed_title}\""),
        };
        let undo_view = cx.weak_entity();
        undo_toast::push_undo_toast::<WorkflowUndoNotification>(
            window,
            message,
            move |_window, cx| {
                let _ = undo_view.update(cx, |this, cx| {
                    if let Some(current_graph) = this.selected_graph().cloned() {
                        this.persist_graph_definition(
                            &current_graph,
                            prev_nodes.clone(),
                            prev_edges.clone(),
                            cx,
                        );
                    }
                });
            },
            cx,
        );
    }

    fn submit_followup_note(&mut self, note: String, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let trimmed = note.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let updated_nodes = append_workflow_followup_note(&graph, &self.steps, &trimmed);
        let edges: Vec<AutomationEdgeCreateRequest> = graph
            .edges
            .iter()
            .map(|e| AutomationEdgeCreateRequest {
                source_node_id: e.source_node_id.clone(),
                target_node_id: e.target_node_id.clone(),
                condition: e.condition.clone(),
            })
            .collect();

        if let Some(active_session) = self.steps.iter().find_map(|s| {
            matches!(
                s.status,
                AutomationRunStepStatus::Running | AutomationRunStepStatus::WaitingForApproval
            )
            .then(|| s.session_id.clone())
            .flatten()
        }) {
            cx.emit(WorkflowFlowchartEvent::InjectStepFollowup {
                session_id: active_session,
                note: trimmed,
            });
        }

        self.persist_graph_definition(&graph, updated_nodes, edges, cx);
    }

    fn persist_graph_definition(
        &mut self,
        graph: &AutomationGraph,
        nodes: Vec<AutomationNodeCreateRequest>,
        edges: Vec<AutomationEdgeCreateRequest>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let req = AutomationGraphDefinitionUpdateRequest {
            graph_id: graph.id.clone(),
            nodes,
            edges,
            expected_version: Some(graph.version),
        };
        self.mutating = true;
        self.error = None;
        self.snapshot_dirty = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = backend
                .management()
                .replace_automation_definition(MutationRequest::new(req))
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
}

impl Render for WorkflowFlowchartView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_nsh_host(window, cx);
        let content = self
            .nsh_host
            .as_ref()
            .map(|host| host.view.clone().into_any_element())
            .unwrap_or_else(|| div().size_full().into_any_element());
        div().size_full().min_w_0().min_h_0().child(content)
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
