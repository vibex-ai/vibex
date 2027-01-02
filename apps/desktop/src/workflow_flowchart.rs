//! Desktop Native Shell (`nsh`) host for Visual Heterogeneous Multi-Agent
//! Workflows (`WorkflowFlowchartView`).
//!
//! Mounts [`crate::workflow_nsh::WorkflowNshRoot`] via
//! [`crate::nsh_host::mount_nsh_view`], pushing dirty-gated
//! [`WorkflowNshSnapshot`] updates over [`WorkflowNshBridge`] and executing
//! [`WorkflowNshCommand`] mutations against [`BackendFacade`] with live run
//! polling, full runtime catalog selection, user-controlled safety/YOLO
//! posture, and 6-second optimistic Undo toasts.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use gpui::{
    App, AppContext as _, ClipboardItem, Context, EventEmitter, IntoElement, ParentElement as _,
    Render, Styled as _, Task, Window, div,
};
use vibex_backend::{BackendFacade, MutationRequest, WorkspaceSummary};
use vibex_core::{
    AgentSessionSafety, ApprovalResponder, AutomationAgentPromptConfig,
    AutomationApprovalGateConfig, AutomationEdgeCondition, AutomationEdgeConditionKind,
    AutomationEdgeCreateRequest, AutomationFileCheckConfig, AutomationGitCheckConfig,
    AutomationGraph, AutomationGraphDefinitionUpdateRequest, AutomationGraphId,
    AutomationGraphListRequest, AutomationGraphScheduledTaskTrigger, AutomationGraphStatus,
    AutomationGraphTrigger, AutomationGraphUpdateRequest, AutomationNode, AutomationNodeConfig,
    AutomationNodeCreateRequest, AutomationNodeId, AutomationNodeKind, AutomationRun,
    AutomationRunCancelRequest, AutomationRunId, AutomationRunListRequest,
    AutomationRunResumeRequest, AutomationRunStartRequest, AutomationRunStatus, AutomationRunStep,
    AutomationRunStepListRequest, AutomationRunStepStatus, AutomationRunTrigger,
    AutomationTerminalCheckConfig, PermissionMode, PermissionResolution, PermissionResponseKind,
    PermissionRiskCategory, ProjectId, ProviderKind, RequestId, ResolvePermissionRequest,
    ScheduledTask, ScheduledTaskCreateRequest, ScheduledTaskDailySchedule,
    ScheduledTaskIntervalSchedule, ScheduledTaskListRequest, ScheduledTaskSchedule,
    SessionRuntimeOptionCatalog, SessionRuntimeSelection, VibexSessionId, WorkspaceId,
    WorkspaceMode, unix_timestamp_ms,
};
use vibex_ui::{
    WorkflowTemplateKind, add_parallel_branch_node, append_workflow_followup_note,
    build_blank_workflow_request, build_workflow_template_request, duplicate_workflow_request,
    effective_node_agent_id, effective_node_provider, export_workflow_json,
    generate_workflow_from_brief, import_workflow_json, insert_step_after_node,
    layout_workflow_flowchart, nudge_node_position, reorder_step_with_neighbor, reset_auto_layout,
    set_step_loopback_edge, toggle_forward_edge,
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
        WorkflowNshSnapshot, WorkflowNshViewMode, WorkflowRailItem, WorkflowRunHistoryItem,
        WorkflowRuntimeAgentItem, WorkflowRuntimeOptionItem, WorkflowSafetyPreset,
        WorkflowSchedulePreset, WorkflowWorkspaceOption,
    },
};

const MIN_ZOOM: f32 = 0.65;
const MAX_ZOOM: f32 = 1.45;
const LIVE_POLL_INTERVAL_MS: u64 = 1_500;

struct WorkflowUndoNotification;

struct WorkflowRefreshPayload {
    graphs: Vec<AutomationGraph>,
    selected_id: Option<AutomationGraphId>,
    runs: Vec<AutomationRun>,
    selected_run_id: Option<AutomationRunId>,
    steps: Vec<AutomationRunStep>,
    catalog: Option<SessionRuntimeOptionCatalog>,
    workspaces: Option<Vec<WorkspaceSummary>>,
    scheduled: Option<Vec<ScheduledTask>>,
}

/// Runs a cancellable workflow read off the GPUI foreground thread on Tokio so
/// SQLite/remote calls never stall painting or panic for lack of a reactor.
fn run_workflow_read<T, F>(cx: &App, future: F) -> Task<Option<T>>
where
    T: Send + 'static,
    F: std::future::Future<Output = T> + Send + 'static,
{
    if gpui_tokio::Tokio::initialized(cx) {
        let runner = gpui_tokio::Tokio::spawn(cx, future);
        cx.background_spawn(async move { runner.await.ok() })
    } else {
        cx.background_spawn(async move { Some(future.await) })
    }
}

/// Runs a workflow mutation on Tokio and detaches the Tokio task so dropping
/// the GPUI task never aborts an in-flight backend write.
fn run_workflow_mutation<T, F>(cx: &App, future: F) -> Task<Option<T>>
where
    T: Send + 'static,
    F: std::future::Future<Output = T> + Send + 'static,
{
    if gpui_tokio::Tokio::initialized(cx) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        gpui_tokio::Tokio::spawn(cx, async move {
            let _ = tx.send(future.await);
        })
        .detach();
        cx.background_spawn(async move { rx.await.ok() })
    } else {
        cx.background_spawn(async move { Some(future.await) })
    }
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
    selected_run_id: Option<AutomationRunId>,
    steps: Vec<AutomationRunStep>,

    runtime_catalog: Option<SessionRuntimeOptionCatalog>,
    workspaces: Vec<WorkspaceSummary>,
    scheduled_tasks: Vec<ScheduledTask>,

    view_mode: WorkflowNshViewMode,
    selected_node_id: Option<AutomationNodeId>,
    inspector_open: bool,
    zoom: f32,

    loading: bool,
    mutating: bool,
    error: Option<String>,
    status_notice: Option<String>,
    generation: u64,
    refresh_task: Option<Task<()>>,
    poll_task: Option<Task<()>>,

    nsh_host: Option<NshSurfaceHost<Arc<WorkflowNshSnapshot>, WorkflowNshCommand>>,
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
            selected_run_id: None,
            steps: Vec::new(),
            runtime_catalog: None,
            workspaces: Vec::new(),
            scheduled_tasks: Vec::new(),
            view_mode: WorkflowNshViewMode::Flowchart,
            selected_node_id: None,
            inspector_open: false,
            zoom: 1.0,
            loading: false,
            mutating: false,
            error: None,
            status_notice: None,
            generation: 0,
            refresh_task: None,
            poll_task: None,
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
            self.workspaces.clear();
            self.scheduled_tasks.clear();
            self.runtime_catalog = None;
            self.selected_graph_id = None;
            self.selected_run_id = None;
            self.selected_node_id = None;
            self.loading = false;
            self.error = None;
            self.status_notice = None;
            self.poll_task = None;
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

    /// Tears down the window-bound embedded NSH host (for example when closing
    /// the main window to the system tray) without clearing workflow state or
    /// stopping background polling.
    pub(crate) fn stop_nsh_host(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.nsh_host.take() {
            host.stop(cx);
        }
        self.snapshot_dirty = true;
    }

    #[cfg(test)]
    pub(crate) fn nsh_host_window_id(&self) -> Option<gpui::WindowId> {
        self.nsh_host.as_ref().and_then(|host| host.env.window_id)
    }

    #[cfg(test)]
    pub(crate) fn send_test_nsh_command(&self, cmd: WorkflowNshCommand) -> bool {
        let Some(host) = self.nsh_host.as_ref() else {
            return false;
        };
        host.bridge.send(cmd);
        true
    }

    #[cfg(test)]
    pub(crate) fn zoom_for_test(&self) -> f32 {
        self.zoom
    }

    /// Stops background polling and tears down the embedded NSH host when the
    /// experimental Workflows feature is disabled.
    pub fn deactivate(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.refresh_task = None;
        self.poll_task = None;
        self.loading = false;
        self.mutating = false;
        if let Some(host) = self.nsh_host.take() {
            host.stop(cx);
        }
        self.snapshot_dirty = true;
        cx.emit(WorkflowFlowchartEvent::RunningSummaryChanged {
            running_count: 0,
            total_count: 0,
        });
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_inner(true, cx);
    }

    fn refresh_silent(&mut self, cx: &mut Context<Self>) {
        self.refresh_inner(false, cx);
    }

    fn refresh_inner(&mut self, show_loading: bool, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        if show_loading {
            self.loading = true;
            self.error = None;
            self.snapshot_dirty = true;
            cx.notify();
        }
        let preferred_graph_id = self.selected_graph_id.clone();
        let preferred_run_id = self.selected_run_id.clone();
        let fetch_catalog = show_loading || self.runtime_catalog.is_none();

        let task = run_workflow_read(cx, async move {
            let graphs = backend
                .management()
                .automation_graphs(AutomationGraphListRequest {
                    workspace_id: None,
                    status: None,
                    include_deleted: false,
                    limit: Some(100),
                })
                .await?;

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

            let selected_run_id = preferred_run_id
                .filter(|rid| runs.iter().any(|r| r.id == *rid))
                .or_else(|| runs.first().map(|r| r.id.clone()));

            let steps = match selected_run_id.clone() {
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

            let catalog = if fetch_catalog {
                backend.agent().list_runtime_options().await.ok()
            } else {
                None
            };
            let workspaces = if fetch_catalog {
                backend.workspace().list_workspaces().await.ok()
            } else {
                None
            };
            let scheduled = if fetch_catalog {
                backend
                    .management()
                    .scheduled_tasks(ScheduledTaskListRequest {
                        workspace_id: None,
                        status: None,
                        include_deleted: false,
                        limit: Some(100),
                    })
                    .await
                    .ok()
            } else {
                None
            };

            Ok::<WorkflowRefreshPayload, vibex_backend::BackendError>(WorkflowRefreshPayload {
                graphs,
                selected_id,
                runs,
                selected_run_id,
                steps,
                catalog,
                workspaces,
                scheduled,
            })
        });

        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let Some(outcome) = task.await else {
                let _ = this.update(cx, |this, cx| {
                    if this.generation != generation {
                        return;
                    }
                    this.loading = false;
                    this.snapshot_dirty = true;
                    cx.notify();
                });
                return;
            };
            let payload = match outcome {
                Ok(payload) => payload,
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

            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                this.graphs = payload.graphs;
                this.selected_graph_id = payload.selected_id;
                this.runs = payload.runs;
                this.selected_run_id = payload.selected_run_id;
                this.steps = payload.steps;
                if let Some(catalog) = payload.catalog {
                    this.runtime_catalog = Some(catalog);
                }
                if let Some(workspaces) = payload.workspaces {
                    this.workspaces = workspaces;
                }
                if let Some(scheduled) = payload.scheduled {
                    this.scheduled_tasks = scheduled;
                }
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
                this.ensure_live_polling(cx);
                this.snapshot_dirty = true;
                this.emit_summary(cx);
                cx.notify();
            });
        }));
    }

    fn ensure_live_polling(&mut self, cx: &mut Context<Self>) {
        let should_poll = self.runs.first().is_some_and(|run| {
            matches!(
                run.status,
                AutomationRunStatus::Queued
                    | AutomationRunStatus::Running
                    | AutomationRunStatus::WaitingForApproval
            )
        });
        if !should_poll {
            self.poll_task = None;
            return;
        }
        if self.poll_task.is_some() {
            return;
        }
        self.poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(LIVE_POLL_INTERVAL_MS))
                    .await;
                let keep_going = this.update(cx, |this, cx| {
                    let active = this.runs.first().is_some_and(|run| {
                        matches!(
                            run.status,
                            AutomationRunStatus::Queued
                                | AutomationRunStatus::Running
                                | AutomationRunStatus::WaitingForApproval
                        )
                    });
                    if active {
                        this.refresh_silent(cx);
                        true
                    } else {
                        this.poll_task = None;
                        false
                    }
                });
                match keep_going {
                    Ok(true) => {}
                    _ => break,
                }
            }
        }));
    }

    fn selected_graph(&self) -> Option<&AutomationGraph> {
        let id = self.selected_graph_id.as_ref()?;
        self.graphs.iter().find(|g| &g.id == id)
    }

    fn selected_run(&self) -> Option<&AutomationRun> {
        if let Some(id) = self.selected_run_id.as_ref()
            && let Some(found) = self.runs.iter().find(|r| &r.id == id)
        {
            return Some(found);
        }
        self.runs.first()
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

    fn resolve_schedule_preset(&self, graph: &AutomationGraph) -> WorkflowSchedulePreset {
        let AutomationGraphTrigger::ScheduledTask(trigger) = &graph.trigger else {
            return WorkflowSchedulePreset::Manual;
        };
        let Some(task) = self.scheduled_tasks.iter().find(|t| {
            t.id == trigger.scheduled_task_id
                && t.status != vibex_core::ScheduledTaskStatus::Deleted
        }) else {
            return WorkflowSchedulePreset::Manual;
        };
        match &task.schedule {
            ScheduledTaskSchedule::Interval(iv) if iv.every_seconds <= 3_600 => {
                WorkflowSchedulePreset::EveryHour
            }
            ScheduledTaskSchedule::Interval(_) => WorkflowSchedulePreset::Every6Hours,
            ScheduledTaskSchedule::Daily(_) => WorkflowSchedulePreset::Daily9Am,
            ScheduledTaskSchedule::OneShot(_) => WorkflowSchedulePreset::Manual,
        }
    }

    fn build_snapshot(&self, revision: u64, cx: &mut Context<Self>) -> WorkflowNshSnapshot {
        let reduced_motion = crate::motion::reduced_motion(cx);
        let locale = current_nsh_locale();
        let palette = build_nsh_theme_palette(cx);
        let appearance = current_nsh_appearance(reduced_motion, cx);

        let selected_graph = self.selected_graph();
        let latest_run = self.latest_run();
        let viewing_run = self.selected_run();

        let graphs = self
            .graphs
            .iter()
            .map(|graph| {
                let is_selected = self.selected_graph_id.as_ref() == Some(&graph.id);
                let agents: std::collections::HashSet<String> = graph
                    .nodes
                    .iter()
                    .filter_map(|n| effective_node_agent_id(n, graph.provider_kind))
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
                let has_schedule =
                    matches!(graph.trigger, AutomationGraphTrigger::ScheduledTask(_));
                WorkflowRailItem {
                    id: graph.id.clone(),
                    title: graph.title.clone(),
                    step_count: graph.nodes.len(),
                    has_cross_agent: agents.len() > 1,
                    running,
                    waiting_approval,
                    has_schedule,
                }
            })
            .collect();

        let layout = selected_graph
            .map(|graph| layout_workflow_flowchart(graph, &self.steps, unix_timestamp_ms()));

        let runtime_agents: Vec<WorkflowRuntimeAgentItem> = self
            .runtime_catalog
            .as_ref()
            .map(|cat| {
                cat.agents
                    .iter()
                    .map(|a| WorkflowRuntimeAgentItem {
                        agent_id: a.agent_id.as_str().to_string(),
                        label: a.label.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();

        let runtime_options: Vec<WorkflowRuntimeOptionItem> = self
            .runtime_catalog
            .as_ref()
            .map(|cat| {
                cat.options
                    .iter()
                    .enumerate()
                    .map(|(idx, opt)| WorkflowRuntimeOptionItem {
                        key: format!("opt_{idx}"),
                        agent_id: opt.selection.agent_id.as_str().to_string(),
                        agent_label: opt.agent_label.clone(),
                        auth_source_label: opt.auth_source_label.clone(),
                        model_label: opt.model_label.clone(),
                        selection: opt.selection.clone(),
                        reasoning_efforts: opt
                            .reasoning_efforts
                            .iter()
                            .map(|v| {
                                (
                                    v.value.clone(),
                                    v.label.clone().unwrap_or_else(|| v.value.clone()),
                                )
                            })
                            .collect(),
                        modes: opt
                            .modes
                            .iter()
                            .map(|v| {
                                (
                                    v.value.clone(),
                                    v.label.clone().unwrap_or_else(|| v.value.clone()),
                                )
                            })
                            .collect(),
                    })
                    .collect()
            })
            .unwrap_or_default();

        let workspaces: Vec<WorkflowWorkspaceOption> = self
            .workspaces
            .iter()
            .map(|ws| WorkflowWorkspaceOption {
                project_id: ws.project.id.clone(),
                workspace_id: ws.workspace.id.clone(),
                label: if ws.project.name.trim().is_empty() {
                    ws.workspace.root_path.clone()
                } else {
                    ws.project.name.clone()
                },
                root_path: ws.workspace.root_path.clone(),
                mode: ws.workspace.mode,
            })
            .collect();

        let runs_history: Vec<WorkflowRunHistoryItem> = self
            .runs
            .iter()
            .map(|run| WorkflowRunHistoryItem {
                run_id: run.id.clone(),
                status: run.status,
                trigger: run.trigger,
                input_preview: run.input.clone(),
                error_message: run.error_message.clone(),
                started_at_ms: run.started_at_ms.unwrap_or(run.created_at_ms),
                ended_at_ms: run.ended_at_ms,
                is_selected: viewing_run.is_some_and(|v| v.id == run.id),
            })
            .collect();

        let inspector = selected_graph.and_then(|graph| {
            let node_id = self.selected_node_id.as_ref()?;
            let node = graph.nodes.iter().find(|n| &n.id == node_id)?;
            let provider =
                effective_node_provider(node, graph.provider_kind).unwrap_or(ProviderKind::Claude);
            let (prompt_body, check_condition, runtime_selection, safety_preset) =
                match &node.config {
                    AutomationNodeConfig::AgentPrompt(cfg) => (
                        cfg.prompt_template.clone(),
                        String::new(),
                        cfg.runtime_selection.clone(),
                        WorkflowSafetyPreset::from_safety(cfg.safety.as_ref()),
                    ),
                    AutomationNodeConfig::ApprovalGate(cfg) => (
                        cfg.details.clone(),
                        String::new(),
                        None,
                        WorkflowSafetyPreset::WorkspaceWrite,
                    ),
                    AutomationNodeConfig::FileCheck(cfg) => (
                        cfg.path_pattern.clone(),
                        cfg.condition.clone(),
                        None,
                        WorkflowSafetyPreset::WorkspaceWrite,
                    ),
                    AutomationNodeConfig::GitCheck(cfg) => (
                        cfg.path_pattern.clone().unwrap_or_default(),
                        cfg.condition.clone(),
                        None,
                        WorkflowSafetyPreset::WorkspaceWrite,
                    ),
                    AutomationNodeConfig::TerminalCheck(cfg) => (
                        cfg.command_preview.clone(),
                        cfg.condition.clone(),
                        None,
                        WorkflowSafetyPreset::WorkspaceWrite,
                    ),
                };
            let retry_edge = graph.edges.iter().find(|e| {
                e.source_node_id == node.id
                    && e.condition.kind == AutomationEdgeConditionKind::OnFailure
            });
            let forward_targets: Vec<AutomationNodeId> = graph
                .edges
                .iter()
                .filter(|e| {
                    e.source_node_id == node.id
                        && e.condition.kind != AutomationEdgeConditionKind::OnFailure
                })
                .map(|e| e.target_node_id.clone())
                .collect();
            let latest_step = self
                .steps
                .iter()
                .filter(|s| s.node_id == node.id)
                .max_by_key(|s| (s.attempt, s.created_at_ms));
            let node_choices: Vec<(AutomationNodeId, String)> = layout
                .as_ref()
                .map(|l| {
                    l.nodes
                        .iter()
                        .filter(|n| n.node_id != node.id)
                        .map(|n| (n.node_id.clone(), n.title.clone()))
                        .collect()
                })
                .unwrap_or_default();

            Some(WorkflowInspectorSnapshot {
                node_id: node.id.clone(),
                title: node.title.clone(),
                kind: node.kind,
                provider,
                runtime_selection,
                safety_preset,
                prompt_body,
                check_condition,
                has_retry_loop: retry_edge.is_some(),
                retry_target_id: retry_edge.map(|e| e.target_node_id.clone()),
                retry_max_retries: retry_edge
                    .map(|e| e.condition.effective_max_retries())
                    .unwrap_or(3),
                forward_targets,
                node_choices,
                session_id: latest_step.and_then(|s| s.session_id.clone()),
                output_summary: latest_step.and_then(|s| s.output_summary.clone()),
                error_message: latest_step.and_then(|s| s.error_message.clone()),
                can_delete: graph.nodes.len() > 1,
            })
        });

        let workspace_label = selected_graph
            .map(|g| g.workspace_root.clone())
            .or_else(|| self.branch_label.clone())
            .unwrap_or_else(|| self.workspace_root.clone());

        WorkflowNshSnapshot {
            revision,
            locale,
            palette,
            appearance,
            loading: self.loading,
            mutating: self.mutating,
            error: self.error.clone(),
            status_notice: self.status_notice.clone(),
            graphs,
            selected_graph_id: self.selected_graph_id.clone(),
            selected_graph_title: selected_graph.map(|g| g.title.clone()),
            selected_graph_description: selected_graph.and_then(|g| g.description.clone()),
            selected_graph_workspace_root: selected_graph
                .map(|g| g.workspace_root.clone())
                .unwrap_or_else(|| self.workspace_root.clone()),
            selected_graph_workspace_mode: selected_graph
                .map(|g| g.workspace_mode)
                .unwrap_or(self.workspace_mode),
            selected_graph_schedule: selected_graph
                .map(|g| self.resolve_schedule_preset(g))
                .unwrap_or(WorkflowSchedulePreset::Manual),
            latest_run_status: viewing_run.map(|r| r.status),
            viewing_run_id: viewing_run.map(|r| r.id.clone()),
            viewing_run_input: viewing_run.and_then(|r| r.input.clone()),
            viewing_run_is_latest: viewing_run.map(|r| &r.id) == latest_run.map(|r| &r.id),
            runs_history,
            layout,
            view_mode: self.view_mode,
            selected_node_id: self.selected_node_id.clone(),
            inspector_open: self.inspector_open,
            inspector,
            runtime_agents,
            runtime_options,
            workspaces,
            zoom: self.zoom,
            workspace_label,
        }
    }

    pub(crate) fn ensure_nsh_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .nsh_host
            .as_ref()
            .is_some_and(|host| host.env.needs_host_reset(window, cx))
            && let Some(old) = self.nsh_host.take()
        {
            old.stop(cx);
        }

        let reduced_motion = crate::motion::reduced_motion(cx);
        if self.nsh_host.is_none() {
            let initial = Arc::new(self.build_snapshot(1, cx));
            let (bridge, mut command_rx) = WorkflowNshBridge::new(Arc::clone(&initial));
            bridge.set_reduced_motion(reduced_motion);
            let (view, env) = mount_nsh_view::<WorkflowNshRoot, _, _>(
                "ai.vibex.workflows",
                bridge.clone(),
                reduced_motion,
                false,
                window,
                cx,
            );
            let window_handle = window.window_handle();
            let command_task = cx.spawn(async move |this, cx| {
                while let Some(cmd) = command_rx.next().await {
                    let updated = window_handle.update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| {
                            this.handle_nsh_command(cmd, window, cx);
                        })
                    });
                    if updated.is_err() || matches!(updated, Ok(Err(_))) {
                        if this.upgrade().is_none() {
                            break;
                        }
                        tracing::warn!(
                            ?updated,
                            "workflow NSH command failed to dispatch onto its bound window"
                        );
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
            let next = Arc::new(self.build_snapshot(rev, cx));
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
        self.status_notice = None;
        match cmd {
            WorkflowNshCommand::SelectGraph(id) => {
                if self.selected_graph_id.as_ref() != Some(&id) {
                    self.selected_graph_id = Some(id);
                    self.selected_run_id = None;
                    self.selected_node_id = None;
                    self.inspector_open = false;
                    self.refresh(cx);
                }
            }
            WorkflowNshCommand::CreateBlankWorkflow { title, description } => {
                self.create_blank_workflow(title, description, cx);
            }
            WorkflowNshCommand::CreateTemplate(kind) => self.create_from_template(kind, cx),
            WorkflowNshCommand::DuplicateGraph(id) => self.duplicate_graph(id, cx),
            WorkflowNshCommand::GenerateFromBrief(brief) => self.generate_from_brief(brief, cx),
            WorkflowNshCommand::ImportJson(raw) => self.import_json(raw, cx),
            WorkflowNshCommand::ExportJson => self.export_current_json(cx),
            WorkflowNshCommand::UpdateGraphMeta {
                title,
                description,
                workspace_root,
                workspace_id,
                project_id,
                workspace_mode,
            } => self.update_graph_meta(
                title,
                description,
                workspace_root,
                workspace_id,
                project_id,
                workspace_mode,
                cx,
            ),
            WorkflowNshCommand::SetGraphSchedule(preset) => self.set_graph_schedule(preset, cx),
            WorkflowNshCommand::ArchiveGraph(id) => self.archive_graph_with_undo(id, window, cx),
            WorkflowNshCommand::SetViewMode(mode) => {
                if self.view_mode != mode {
                    self.view_mode = mode;
                    self.snapshot_dirty = true;
                    cx.notify();
                }
            }
            WorkflowNshCommand::SelectRun(run_id) => {
                self.selected_run_id = Some(run_id);
                self.refresh(cx);
            }
            WorkflowNshCommand::Refresh => self.refresh(cx),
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
            WorkflowNshCommand::InsertStepAfter(node_id) => self.insert_step_after(node_id, cx),
            WorkflowNshCommand::AddParallelBranch(node_id) => {
                self.add_parallel_branch(node_id, cx);
            }
            WorkflowNshCommand::MoveStep { node_id, move_up } => {
                self.move_step(node_id, move_up, cx);
            }
            WorkflowNshCommand::NudgeNodePosition { node_id, dx, dy } => {
                self.nudge_node(node_id, dx, dy, cx);
            }
            WorkflowNshCommand::ResetAutoLayout => self.reset_layout(cx),
            WorkflowNshCommand::ToggleForwardEdge {
                source_id,
                target_id,
            } => self.toggle_forward(source_id, target_id, cx),
            WorkflowNshCommand::StartRun { input } => self.start_run(input, None, cx),
            WorkflowNshCommand::RetryRunFromFailed { run_id } => {
                self.start_run(String::new(), Some(run_id), cx);
            }
            WorkflowNshCommand::ResumeRun { note } => self.resume_run(note, cx),
            WorkflowNshCommand::CancelRun => self.cancel_active_run(cx),
            WorkflowNshCommand::ApproveWaitingStep {
                session_id,
                permission_request_id,
                approve,
                note,
            } => self.resolve_waiting_step(session_id, permission_request_id, approve, note, cx),
            WorkflowNshCommand::OpenStepSession(sid) => {
                cx.emit(WorkflowFlowchartEvent::OpenStepSession(sid));
            }
            WorkflowNshCommand::SaveInspector {
                node_id,
                title,
                kind,
                provider,
                runtime_selection,
                safety_preset,
                body,
                check_condition,
            } => self.save_step(
                node_id,
                title,
                kind,
                provider,
                runtime_selection,
                safety_preset,
                body,
                check_condition,
                cx,
            ),
            WorkflowNshCommand::SetRetryLoop {
                node_id,
                target_id,
                max_retries,
            } => self.set_retry_loop(node_id, target_id, max_retries, cx),
            WorkflowNshCommand::DeleteStep(node_id) => {
                self.delete_step_with_undo(node_id, window, cx);
            }
            WorkflowNshCommand::SubmitFollowup(note) => {
                self.submit_followup_note(note, cx);
            }
        }
    }

    fn effective_creation_workspace(
        &self,
    ) -> (
        String,
        WorkspaceMode,
        Option<ProjectId>,
        Option<WorkspaceId>,
    ) {
        if self.workspace_root != "." {
            return (
                self.workspace_root.clone(),
                self.workspace_mode,
                self.project_id.clone(),
                self.workspace_id.clone(),
            );
        }
        if let Some(ws) = self.workspaces.first() {
            return (
                ws.workspace.root_path.clone(),
                ws.workspace.mode,
                Some(ws.project.id.clone()),
                Some(ws.workspace.id.clone()),
            );
        }
        (
            self.workspace_root.clone(),
            self.workspace_mode,
            self.project_id.clone(),
            self.workspace_id.clone(),
        )
    }

    fn create_graph_request(
        &mut self,
        req: vibex_core::AutomationGraphCreateRequest,
        open_inspector: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.mutating = true;
        self.error = None;
        self.snapshot_dirty = true;
        cx.notify();

        let task = run_workflow_mutation(cx, async move {
            backend
                .management()
                .create_automation_graph(MutationRequest::new(req))
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.mutating = false;
                match result {
                    Some(Ok(graph)) => {
                        this.selected_graph_id = Some(graph.id.clone());
                        this.selected_run_id = None;
                        this.selected_node_id = graph.nodes.first().map(|n| n.id.clone());
                        if open_inspector {
                            this.inspector_open = true;
                        }
                        this.refresh(cx);
                    }
                    Some(Err(error)) => {
                        this.error = Some(error.message);
                        this.snapshot_dirty = true;
                        cx.notify();
                    }
                    None => {
                        this.snapshot_dirty = true;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn create_blank_workflow(
        &mut self,
        title: String,
        description: String,
        cx: &mut Context<Self>,
    ) {
        let (root, mode, pid, wid) = self.effective_creation_workspace();
        let req = build_blank_workflow_request(title, Some(description), root, mode, pid, wid);
        self.create_graph_request(req, true, cx);
    }

    fn create_from_template(&mut self, kind: WorkflowTemplateKind, cx: &mut Context<Self>) {
        let (root, mode, pid, wid) = self.effective_creation_workspace();
        let req = build_workflow_template_request(kind, root, mode, pid, wid);
        self.create_graph_request(req, false, cx);
    }

    fn duplicate_graph(&mut self, graph_id: AutomationGraphId, cx: &mut Context<Self>) {
        let Some(source) = self.graphs.iter().find(|g| g.id == graph_id).cloned() else {
            return;
        };
        let copy_title = match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!("{}（副本）", source.title),
            locale::ResolvedLocale::ZhTw => format!("{}（副本）", source.title),
            _ => format!("{} (Copy)", source.title),
        };
        let req = duplicate_workflow_request(&source, copy_title);
        self.create_graph_request(req, false, cx);
    }

    fn generate_from_brief(&mut self, brief: String, cx: &mut Context<Self>) {
        let trimmed = brief.trim();
        if trimmed.is_empty() {
            return;
        }
        let (root, mode, pid, wid) = self.effective_creation_workspace();
        let req = generate_workflow_from_brief(trimmed, root, mode, pid, wid);
        self.create_graph_request(req, false, cx);
    }

    fn import_json(&mut self, raw: String, cx: &mut Context<Self>) {
        let (root, mode, pid, wid) = self.effective_creation_workspace();
        match import_workflow_json(&raw, root, mode, pid, wid) {
            Ok(req) => self.create_graph_request(req, false, cx),
            Err(err) => {
                self.error = Some(err);
                self.snapshot_dirty = true;
                cx.notify();
            }
        }
    }

    fn export_current_json(&mut self, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph() else {
            return;
        };
        match export_workflow_json(graph) {
            Ok(json) => {
                cx.write_to_clipboard(ClipboardItem::new_string(json));
                self.status_notice = Some(
                    locale::text(
                        "Workflow JSON copied to clipboard",
                        "已复制工作流 JSON 到剪贴板",
                        "已複製工作流 JSON 到剪貼簿",
                    )
                    .to_string(),
                );
            }
            Err(err) => {
                self.error = Some(err);
            }
        }
        self.snapshot_dirty = true;
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn update_graph_meta(
        &mut self,
        title: String,
        description: String,
        workspace_root: Option<String>,
        workspace_id: Option<WorkspaceId>,
        project_id: Option<ProjectId>,
        workspace_mode: Option<WorkspaceMode>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let trimmed_title = title.trim().to_string();
        let trimmed_desc = description.trim().to_string();
        let req = AutomationGraphUpdateRequest {
            id: graph.id,
            title: (!trimmed_title.is_empty()).then_some(trimmed_title),
            description: (!trimmed_desc.is_empty()).then_some(trimmed_desc.clone()),
            clear_description: trimmed_desc.is_empty(),
            project_id,
            clear_project_id: false,
            workspace_id,
            clear_workspace_id: false,
            workspace_root,
            workspace_mode,
            provider_kind: None,
            clear_provider_kind: false,
            provider_profile_id: None,
            clear_provider_profile_id: false,
            trigger: None,
            status: None,
        };
        self.mutating = true;
        self.error = None;
        self.snapshot_dirty = true;
        cx.notify();

        let task = run_workflow_mutation(cx, async move {
            backend
                .management()
                .update_automation_graph(MutationRequest::new(req))
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.mutating = false;
                match result {
                    Some(Err(err)) => {
                        this.error = Some(err.message);
                    }
                    Some(Ok(_)) => {
                        this.status_notice = Some(
                            locale::text(
                                "Workflow settings saved",
                                "工作流设置已保存",
                                "工作流設定已儲存",
                            )
                            .to_string(),
                        );
                    }
                    None => {}
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn set_graph_schedule(&mut self, preset: WorkflowSchedulePreset, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let existing_task_id = match &graph.trigger {
            AutomationGraphTrigger::ScheduledTask(t) => Some(t.scheduled_task_id.clone()),
            AutomationGraphTrigger::Manual => None,
        };

        self.mutating = true;
        self.error = None;
        self.snapshot_dirty = true;
        cx.notify();

        let task = run_workflow_mutation(cx, async move {
            if let Some(old_id) = existing_task_id {
                let _ = backend.management().delete_scheduled_task(old_id).await;
            }
            let now = unix_timestamp_ms();
            let new_trigger = match preset {
                WorkflowSchedulePreset::Manual => AutomationGraphTrigger::Manual,
                WorkflowSchedulePreset::EveryHour
                | WorkflowSchedulePreset::Every6Hours
                | WorkflowSchedulePreset::Daily9Am => {
                    let (schedule, next_run_at_ms) = match preset {
                        WorkflowSchedulePreset::EveryHour => (
                            ScheduledTaskSchedule::Interval(ScheduledTaskIntervalSchedule {
                                every_seconds: 3_600,
                                start_at_ms: now,
                                end_at_ms: None,
                            }),
                            Some(now + 3_600_000),
                        ),
                        WorkflowSchedulePreset::Every6Hours => (
                            ScheduledTaskSchedule::Interval(ScheduledTaskIntervalSchedule {
                                every_seconds: 21_600,
                                start_at_ms: now,
                                end_at_ms: None,
                            }),
                            Some(now + 21_600_000),
                        ),
                        WorkflowSchedulePreset::Daily9Am => (
                            ScheduledTaskSchedule::Daily(ScheduledTaskDailySchedule {
                                local_time_minutes: 9 * 60,
                                timezone: "UTC".to_string(),
                                start_at_ms: now,
                                end_at_ms: None,
                            }),
                            Some(now + 86_400_000),
                        ),
                        WorkflowSchedulePreset::Manual => unreachable!(),
                    };
                    let created = backend
                        .management()
                        .create_scheduled_task(MutationRequest::new(ScheduledTaskCreateRequest {
                            title: format!("Workflow: {}", graph.title),
                            prompt: graph.description.clone().unwrap_or_default(),
                            project_id: graph.project_id.clone(),
                            workspace_id: graph.workspace_id.clone(),
                            workspace_root: graph.workspace_root.clone(),
                            workspace_mode: graph.workspace_mode,
                            provider_kind: graph.provider_kind.unwrap_or(ProviderKind::Claude),
                            provider_profile_id: graph.provider_profile_id.clone(),
                            schedule,
                            safety: None,
                            next_run_at_ms,
                        }))
                        .await
                        .map_err(|e| e.message)?;
                    AutomationGraphTrigger::ScheduledTask(AutomationGraphScheduledTaskTrigger {
                        scheduled_task_id: created.id,
                    })
                }
            };
            backend
                .management()
                .update_automation_graph(MutationRequest::new(AutomationGraphUpdateRequest {
                    id: graph.id,
                    title: None,
                    description: None,
                    clear_description: false,
                    project_id: None,
                    clear_project_id: false,
                    workspace_id: None,
                    clear_workspace_id: false,
                    workspace_root: None,
                    workspace_mode: None,
                    provider_kind: None,
                    clear_provider_kind: false,
                    provider_profile_id: None,
                    clear_provider_profile_id: false,
                    trigger: Some(new_trigger),
                    status: None,
                }))
                .await
                .map_err(|e| e.message)?;
            Ok::<(), String>(())
        });

        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.mutating = false;
                match result {
                    Some(Err(err)) => {
                        this.error = Some(err);
                    }
                    Some(Ok(())) => {
                        this.status_notice = Some(
                            locale::text(
                                "Workflow trigger updated",
                                "工作流触发计划已更新",
                                "工作流觸發計畫已更新",
                            )
                            .to_string(),
                        );
                    }
                    None => {}
                }
                this.refresh(cx);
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
            self.selected_run_id = None;
            self.selected_node_id = None;
            self.inspector_open = false;
        }
        self.snapshot_dirty = true;
        self.emit_summary(cx);
        cx.notify();

        let archive_backend = backend.clone();
        let archive_id = graph_id.clone();
        let view_weak = cx.weak_entity();
        let archive_task = run_workflow_mutation(cx, async move {
            archive_backend
                .management()
                .archive_automation_graph(archive_id)
                .await
        });
        cx.spawn(async move |_, cx| {
            if let Some(Err(error)) = archive_task.await {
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
                    let restore_task = run_workflow_mutation(cx, async move {
                        let _ = restore_backend
                            .management()
                            .set_automation_graph_status(restore_id, AutomationGraphStatus::Active)
                            .await;
                    });
                    cx.spawn(async move |this, cx| {
                        let _ = restore_task.await;
                        let _ = this.update(cx, |this, cx| this.refresh(cx));
                    })
                    .detach();
                });
            },
            cx,
        );
    }

    fn start_run(
        &mut self,
        input: String,
        retry_from_run_id: Option<AutomationRunId>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let trimmed_input = input.trim().to_string();
        self.error = None;
        self.snapshot_dirty = true;
        cx.notify();

        let task = run_workflow_mutation(cx, async move {
            backend
                .management()
                .start_automation_run(MutationRequest::new(AutomationRunStartRequest {
                    graph_id: graph.id.clone(),
                    trigger: AutomationRunTrigger::Manual,
                    scheduled_task_id: None,
                    input: (!trimmed_input.is_empty()).then_some(trimmed_input),
                    retry_from_run_id,
                    from_node_id: None,
                    now_ms: Some(unix_timestamp_ms()),
                }))
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Some(Ok(run)) => {
                        this.selected_run_id = Some(run.id);
                        this.view_mode = WorkflowNshViewMode::Flowchart;
                    }
                    Some(Err(error)) => {
                        this.error = Some(error.message);
                    }
                    None => {}
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn resume_run(&mut self, note: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(run) = self.latest_run().cloned() else {
            return;
        };
        let trimmed_note = note.trim().to_string();
        self.error = None;
        self.snapshot_dirty = true;
        cx.notify();

        let task = run_workflow_mutation(cx, async move {
            backend
                .management()
                .resume_automation_run(MutationRequest::new(AutomationRunResumeRequest {
                    run_id: run.id,
                    note: (!trimmed_note.is_empty()).then_some(trimmed_note),
                    now_ms: Some(unix_timestamp_ms()),
                }))
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(Err(error)) = result {
                    this.error = Some(error.message);
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn resolve_waiting_step(
        &mut self,
        session_id: VibexSessionId,
        permission_request_id: RequestId,
        approve: bool,
        note: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(run_id) = self.latest_run().map(|r| r.id.clone()) else {
            return;
        };
        let trimmed_note = note.trim().to_string();
        self.error = None;
        self.snapshot_dirty = true;
        cx.notify();

        let task = run_workflow_mutation(cx, async move {
            let resolve_res = backend
                .agent()
                .resolve_permission(MutationRequest::new(ResolvePermissionRequest {
                    session_id: session_id.clone(),
                    request_id: permission_request_id.clone(),
                    resolution: PermissionResolution {
                        request_id: permission_request_id,
                        session_id,
                        response: if approve {
                            PermissionResponseKind::Approve
                        } else {
                            PermissionResponseKind::Deny
                        },
                        responder_device_id: None,
                        provider_resolution_id: None,
                        note: (!trimmed_note.is_empty()).then_some(trimmed_note.clone()),
                        resolved_at_ms: unix_timestamp_ms(),
                        responder: Some(ApprovalResponder::Human),
                    },
                }))
                .await;

            match resolve_res {
                Ok(_) => match backend
                    .management()
                    .resume_automation_run(MutationRequest::new(AutomationRunResumeRequest {
                        run_id,
                        note: (!trimmed_note.is_empty()).then_some(trimmed_note),
                        now_ms: Some(unix_timestamp_ms()),
                    }))
                    .await
                {
                    Ok(_) => Ok(()),
                    // Permission resolution already triggers automatic background resume.
                    Err(err)
                        if err.code == "automation_run_not_waiting_for_approval"
                            || err.code == "mutation_in_progress" =>
                    {
                        Ok(())
                    }
                    Err(err) => Err(err),
                },
                Err(err) => Err(err),
            }
        });
        cx.spawn(async move |this, cx| {
            let resume_res = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(Err(err)) = resume_res {
                    this.error = Some(err.message);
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
        self.error = None;
        self.snapshot_dirty = true;
        cx.notify();

        let task = run_workflow_mutation(cx, async move {
            backend
                .management()
                .cancel_automation_run(MutationRequest::new(AutomationRunCancelRequest {
                    run_id: run.id,
                    now_ms: Some(unix_timestamp_ms()),
                    reason: Some("Canceled from Workflow Flowchart".to_string()),
                }))
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(Err(error)) = result {
                    this.error = Some(error.message);
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn build_new_agent_step(
        &self,
        graph: &AutomationGraph,
        title: String,
        anchor_node: Option<&AutomationNode>,
    ) -> AutomationNodeCreateRequest {
        let next_provider = anchor_node
            .and_then(|n| effective_node_provider(n, graph.provider_kind))
            .map(|p| match p {
                ProviderKind::Claude => ProviderKind::Codex,
                ProviderKind::Codex | ProviderKind::Acp => ProviderKind::Claude,
            })
            .unwrap_or(ProviderKind::Claude);
        AutomationNodeCreateRequest {
            id: Some(AutomationNodeId::new()),
            kind: AutomationNodeKind::AgentPrompt,
            title,
            config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                prompt_template: "Review upstream output and complete this step.".to_string(),
                provider_kind: Some(next_provider),
                provider_profile_id: None,
                runtime_selection: None,
                safety: None,
                workspace_root: None,
                workspace_mode: None,
            }),
            position: None,
        }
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

        let next_idx = graph.nodes.len() + 1;
        let new_step =
            self.build_new_agent_step(&graph, format!("Step {next_idx}"), last_node.as_ref());
        let new_id = new_step.id.clone().expect("new step id");

        let mut nodes: Vec<AutomationNodeCreateRequest> =
            graph.nodes.iter().map(node_to_create_request).collect();
        nodes.push(new_step);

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
                    max_retries: None,
                },
            });
        }

        self.selected_node_id = Some(new_id);
        self.inspector_open = true;
        self.persist_graph_definition(&graph, nodes, edges, cx);
    }

    fn insert_step_after(&mut self, after_node_id: AutomationNodeId, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let anchor = graph.nodes.iter().find(|n| n.id == after_node_id);
        let new_step =
            self.build_new_agent_step(&graph, format!("Step {}", graph.nodes.len() + 1), anchor);
        let new_id = new_step.id.clone().expect("new step id");
        let (nodes, edges) = insert_step_after_node(&graph, &after_node_id, new_step);
        self.selected_node_id = Some(new_id);
        self.inspector_open = true;
        self.persist_graph_definition(&graph, nodes, edges, cx);
    }

    fn add_parallel_branch(&mut self, anchor_node_id: AutomationNodeId, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let anchor = graph.nodes.iter().find(|n| n.id == anchor_node_id);
        let new_step = self.build_new_agent_step(
            &graph,
            format!("Parallel {}", graph.nodes.len() + 1),
            anchor,
        );
        let new_id = new_step.id.clone().expect("new step id");
        let (nodes, edges) = add_parallel_branch_node(&graph, &anchor_node_id, new_step);
        self.selected_node_id = Some(new_id);
        self.inspector_open = true;
        self.persist_graph_definition(&graph, nodes, edges, cx);
    }

    fn move_step(&mut self, node_id: AutomationNodeId, move_up: bool, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        if let Some((nodes, edges)) = reorder_step_with_neighbor(&graph, &node_id, move_up) {
            self.persist_graph_definition(&graph, nodes, edges, cx);
        }
    }

    fn nudge_node(&mut self, node_id: AutomationNodeId, dx: i32, dy: i32, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let (nodes, edges) = nudge_node_position(&graph, &node_id, dx, dy);
        self.persist_graph_definition(&graph, nodes, edges, cx);
    }

    fn reset_layout(&mut self, cx: &mut Context<Self>) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let (nodes, edges) = reset_auto_layout(&graph);
        self.persist_graph_definition(&graph, nodes, edges, cx);
    }

    fn toggle_forward(
        &mut self,
        source_id: AutomationNodeId,
        target_id: AutomationNodeId,
        cx: &mut Context<Self>,
    ) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let (nodes, edges) = toggle_forward_edge(&graph, &source_id, &target_id);
        self.persist_graph_definition(&graph, nodes, edges, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn save_step(
        &mut self,
        node_id: AutomationNodeId,
        title: String,
        kind: AutomationNodeKind,
        provider: ProviderKind,
        runtime_selection: Option<SessionRuntimeSelection>,
        safety_preset: WorkflowSafetyPreset,
        body: String,
        check_condition: String,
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
                        let derived_provider = runtime_selection
                            .as_ref()
                            .map(|sel| {
                                let slug = sel.agent_id.as_str().to_ascii_lowercase();
                                if slug.contains("claude") {
                                    ProviderKind::Claude
                                } else if slug.contains("codex") {
                                    ProviderKind::Codex
                                } else {
                                    ProviderKind::Acp
                                }
                            })
                            .unwrap_or(provider);
                        let derived_profile = runtime_selection
                            .as_ref()
                            .and_then(|sel| sel.provider_profile_id().cloned());
                        AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                            prompt_template: body.clone(),
                            provider_kind: Some(derived_provider),
                            provider_profile_id: derived_profile,
                            runtime_selection: runtime_selection.clone(),
                            safety: Some(safety_preset.to_safety()),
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
                            condition: if check_condition.trim().is_empty() {
                                "exists".to_string()
                            } else {
                                check_condition.trim().to_string()
                            },
                        })
                    }
                    AutomationNodeKind::GitCheck => {
                        AutomationNodeConfig::GitCheck(AutomationGitCheckConfig {
                            condition: if check_condition.trim().is_empty() {
                                "has_changes".to_string()
                            } else {
                                check_condition.trim().to_string()
                            },
                            path_pattern: (!body.trim().is_empty())
                                .then(|| body.trim().to_string()),
                        })
                    }
                    AutomationNodeKind::TerminalCheck => {
                        AutomationNodeConfig::TerminalCheck(AutomationTerminalCheckConfig {
                            command_preview: body.clone(),
                            condition: if check_condition.trim().is_empty() {
                                "exit_code == 0".to_string()
                            } else {
                                check_condition.trim().to_string()
                            },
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

    fn set_retry_loop(
        &mut self,
        node_id: AutomationNodeId,
        target_id: Option<AutomationNodeId>,
        max_retries: u8,
        cx: &mut Context<Self>,
    ) {
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let (nodes, edges) = set_step_loopback_edge(&graph, &node_id, target_id, max_retries);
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
                            max_retries: None,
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

        let task = run_workflow_mutation(cx, async move {
            backend
                .management()
                .replace_automation_definition(MutationRequest::new(req))
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.mutating = false;
                if let Some(Err(error)) = result {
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
            .map(|host| {
                host.view
                    .clone()
                    .cached(gpui::StyleRefinement::default().size_full())
                    .into_any_element()
            })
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

#[allow(dead_code)]
fn _safety_preset_check() -> AgentSessionSafety {
    AgentSessionSafety {
        permission_mode: PermissionMode::BypassAll,
        ask_on_risk: false,
        bypass_all_permissions: true,
    }
}
