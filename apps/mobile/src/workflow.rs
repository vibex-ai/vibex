//! Mobile Workflows controller bridging `ManagementBackend` + `AgentBackend`
//! (over `WebRemoteBackend`) to `vibex_mobile_ui::screens::workflow`.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use chrono::{Local, TimeZone as _};
use nsh_core::prelude::*;
use vibex_backend::{AgentBackend, ManagementBackend, MutationRequest, WorkspaceSummary};
use vibex_core::{
    ApprovalResponder, AutomationGraph, AutomationGraphId, AutomationGraphListRequest,
    AutomationGraphTrigger, AutomationNodeConfig, AutomationNodeKind, AutomationRun,
    AutomationRunCancelRequest, AutomationRunId, AutomationRunListRequest,
    AutomationRunResumeRequest, AutomationRunStartRequest, AutomationRunStatus, AutomationRunStep,
    AutomationRunStepListRequest, AutomationRunStepStatus, AutomationRunTrigger,
    PermissionResolution, PermissionResponseKind, RequestId, ResolvePermissionRequest,
    VibexSessionId, WorkspaceMode, unix_timestamp_ms,
};
use vibex_mobile_ui::{
    copy,
    screens::workflow::{
        WorkflowHost, WorkflowItemView, WorkflowRunItemView, WorkflowStepItemView, WorkflowTone,
    },
};
use vibex_ui::{WorkflowTemplateKind, build_workflow_template_request, layout_workflow_flowchart};

use crate::session::detach;

const MOBILE_WORKFLOW_POLL_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Default)]
struct WorkflowCache {
    graphs: Vec<AutomationGraph>,
    selected_graph_id: Option<AutomationGraphId>,
    runs: Vec<AutomationRun>,
    selected_run_id: Option<AutomationRunId>,
    steps: Vec<AutomationRunStep>,
    generation: u64,
    polling: bool,
}

#[derive(Clone)]
pub(crate) struct WorkflowController {
    management: Arc<dyn ManagementBackend>,
    agent: Arc<dyn AgentBackend>,
    alive: Rc<Cell<bool>>,
    workspace_records: Signal<Vec<WorkspaceSummary>>,
    feature_enabled: Signal<bool>,
    open: Signal<bool>,
    loading: Signal<bool>,
    mutating: Signal<bool>,
    error: Signal<Option<SharedString>>,
    notice: Signal<Option<SharedString>>,
    runtime_label: Signal<Option<SharedString>>,
    attention_count: Signal<usize>,
    graphs: Signal<Vec<WorkflowItemView>>,
    selected_graph_id: Signal<Option<String>>,
    selected_graph_title: Signal<Option<SharedString>>,
    selected_graph_workspace: Signal<Option<SharedString>>,
    active_run_running: Signal<bool>,
    active_run_waiting: Signal<bool>,
    active_run_failed_id: Signal<Option<String>>,
    runs: Signal<Vec<WorkflowRunItemView>>,
    steps: Signal<Vec<WorkflowStepItemView>>,
    cache: Rc<RefCell<WorkflowCache>>,
}

impl WorkflowController {
    pub(crate) fn new(
        management: Arc<dyn ManagementBackend>,
        agent: Arc<dyn AgentBackend>,
        runtime_label: Signal<Option<SharedString>>,
        workspace_records: Signal<Vec<WorkspaceSummary>>,
        alive: Rc<Cell<bool>>,
    ) -> Self {
        Self {
            management,
            agent,
            alive,
            workspace_records,
            feature_enabled: signal(false),
            open: signal(false),
            loading: signal(false),
            mutating: signal(false),
            error: signal(None),
            notice: signal(None),
            runtime_label,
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
            cache: Rc::new(RefCell::new(WorkflowCache::default())),
        }
    }

    /// Returns whether the host currently has Workflows enabled.
    pub(crate) fn is_feature_enabled(&self) -> bool {
        self.feature_enabled.get_untracked()
    }

    /// Mirrors Desktop's `developer.workflows_beta` experimental toggle.
    /// When disabled, mobile Workflows surfaces stay hidden and any open view closes.
    pub(crate) fn set_feature_enabled(&self, enabled: bool) {
        let was_enabled = self.feature_enabled.get_untracked();
        if was_enabled == enabled {
            return;
        }
        self.feature_enabled.set(enabled);
        if !enabled {
            self.open.set(false);
            self.loading.set(false);
            self.mutating.set(false);
            self.error.set(None);
            self.notice.set(None);
            self.attention_count.set(0);
            self.graphs.set(Vec::new());
            self.selected_graph_id.set(None);
            self.selected_graph_title.set(None);
            self.selected_graph_workspace.set(None);
            self.active_run_running.set(false);
            self.active_run_waiting.set(false);
            self.active_run_failed_id.set(None);
            self.runs.set(Vec::new());
            self.steps.set(Vec::new());
            *self.cache.borrow_mut() = WorkflowCache::default();
        }
    }

    pub(crate) fn open_page(&self) {
        if !self.is_feature_enabled() {
            return;
        }
        self.error.set(None);
        self.notice.set(None);
        self.open.set(true);
        self.refresh(true);
    }

    pub(crate) fn close_page(&self) {
        self.open.set(false);
    }

    pub(crate) fn mark_stale(&self) {
        if self.is_feature_enabled() && self.open.get_untracked() {
            self.refresh(false);
        }
    }

    pub(crate) fn reset(&self) {
        self.feature_enabled.set(false);
        self.open.set(false);
        self.loading.set(false);
        self.mutating.set(false);
        self.error.set(None);
        self.notice.set(None);
        self.attention_count.set(0);
        self.graphs.set(Vec::new());
        self.selected_graph_id.set(None);
        self.selected_graph_title.set(None);
        self.selected_graph_workspace.set(None);
        self.active_run_running.set(false);
        self.active_run_waiting.set(false);
        self.active_run_failed_id.set(None);
        self.runs.set(Vec::new());
        self.steps.set(Vec::new());
        *self.cache.borrow_mut() = WorkflowCache::default();
    }

    pub(crate) fn host(&self, on_open_session: Rc<dyn Fn(String)>) -> WorkflowHost {
        WorkflowHost {
            feature_enabled: self.feature_enabled,
            open: self.open,
            loading: self.loading,
            mutating: self.mutating,
            error: self.error,
            notice: self.notice,
            runtime_label: self.runtime_label,
            attention_count: self.attention_count,
            graphs: self.graphs,
            selected_graph_id: self.selected_graph_id,
            selected_graph_title: self.selected_graph_title,
            selected_graph_workspace: self.selected_graph_workspace,
            active_run_running: self.active_run_running,
            active_run_waiting: self.active_run_waiting,
            active_run_failed_id: self.active_run_failed_id,
            runs: self.runs,
            steps: self.steps,
            on_open: {
                let this = self.clone();
                Rc::new(move || this.open_page())
            },
            on_close: {
                let this = self.clone();
                Rc::new(move || this.close_page())
            },
            on_refresh: {
                let this = self.clone();
                Rc::new(move || this.refresh(true))
            },
            on_clear_error: {
                let err = self.error;
                Rc::new(move || err.set(None))
            },
            on_clear_notice: {
                let notice = self.notice;
                Rc::new(move || notice.set(None))
            },
            on_select_graph: {
                let this = self.clone();
                Rc::new(move |id| this.select_graph(id))
            },
            on_select_run: {
                let this = self.clone();
                Rc::new(move |id| this.select_run(id))
            },
            on_start_run: {
                let this = self.clone();
                Rc::new(move |input| this.start_run(input, None))
            },
            on_retry_run: {
                let this = self.clone();
                Rc::new(move |run_id| {
                    if let Ok(parsed) = AutomationRunId::parse(run_id) {
                        this.start_run(String::new(), Some(parsed));
                    }
                })
            },
            on_cancel_run: {
                let this = self.clone();
                Rc::new(move || this.cancel_active_run())
            },
            on_resume_run: {
                let this = self.clone();
                Rc::new(move |note| this.resume_active_run(note))
            },
            on_decide_approval: {
                let this = self.clone();
                Rc::new(move |session_id, perm_id, approve, note| {
                    this.decide_approval(session_id, perm_id, approve, note);
                })
            },
            on_open_step_session: {
                let this = self.clone();
                Rc::new(move |session_id| {
                    this.close_page();
                    on_open_session(session_id);
                })
            },
            on_create_template: {
                let this = self.clone();
                Rc::new(move |template_key| this.create_template(template_key))
            },
        }
    }

    fn refresh(&self, show_loading: bool) {
        if !self.alive.get() || !self.is_feature_enabled() {
            return;
        }
        let (generation, preferred_graph, preferred_run) = {
            let mut cache = self.cache.borrow_mut();
            cache.generation = cache.generation.wrapping_add(1);
            (
                cache.generation,
                cache.selected_graph_id.clone(),
                cache.selected_run_id.clone(),
            )
        };
        if show_loading {
            self.loading.set(true);
            self.error.set(None);
        }
        let this = self.clone();
        detach(async move {
            let graphs_res = this
                .management
                .automation_graphs(AutomationGraphListRequest {
                    workspace_id: None,
                    status: None,
                    include_deleted: false,
                    limit: Some(100),
                })
                .await;

            if !this.alive.get()
                || !this.is_feature_enabled()
                || this.cache.borrow().generation != generation
            {
                return;
            }
            let graphs = match graphs_res {
                Ok(g) => g,
                Err(err) => {
                    this.loading.set(false);
                    this.error.set(Some(err.message.into()));
                    return;
                }
            };

            let selected_graph = preferred_graph
                .filter(|id| graphs.iter().any(|g| g.id == *id))
                .or_else(|| graphs.first().map(|g| g.id.clone()));

            let runs = match selected_graph.clone() {
                Some(gid) => this
                    .management
                    .automation_runs(AutomationRunListRequest {
                        graph_id: Some(gid),
                        status: None,
                        limit: Some(25),
                    })
                    .await
                    .unwrap_or_default(),
                None => Vec::new(),
            };

            let selected_run = preferred_run
                .filter(|rid| runs.iter().any(|r| r.id == *rid))
                .or_else(|| runs.first().map(|r| r.id.clone()));

            let steps = match selected_run.clone() {
                Some(rid) => this
                    .management
                    .automation_run_steps(AutomationRunStepListRequest {
                        run_id: Some(rid),
                        node_id: None,
                        status: None,
                        limit: Some(200),
                    })
                    .await
                    .unwrap_or_default(),
                None => Vec::new(),
            };

            if !this.alive.get()
                || !this.is_feature_enabled()
                || this.cache.borrow().generation != generation
            {
                return;
            }
            {
                let mut cache = this.cache.borrow_mut();
                cache.graphs = graphs;
                cache.selected_graph_id = selected_graph;
                cache.runs = runs;
                cache.selected_run_id = selected_run;
                cache.steps = steps;
            }
            this.loading.set(false);
            this.project();
            this.ensure_polling();
        });
    }

    fn ensure_polling(&self) {
        let should_poll = self.open.get_untracked()
            && self.cache.borrow().runs.first().is_some_and(|r| {
                matches!(
                    r.status,
                    AutomationRunStatus::Queued
                        | AutomationRunStatus::Running
                        | AutomationRunStatus::WaitingForApproval
                )
            });
        if !should_poll {
            return;
        }
        {
            let mut cache = self.cache.borrow_mut();
            if cache.polling {
                return;
            }
            cache.polling = true;
        }
        let this = self.clone();
        detach(async move {
            loop {
                timer(MOBILE_WORKFLOW_POLL_INTERVAL).await;
                if !this.alive.get() || !this.open.get_untracked() {
                    this.cache.borrow_mut().polling = false;
                    break;
                }
                let active = this.cache.borrow().runs.first().is_some_and(|r| {
                    matches!(
                        r.status,
                        AutomationRunStatus::Queued
                            | AutomationRunStatus::Running
                            | AutomationRunStatus::WaitingForApproval
                    )
                });
                if !active {
                    this.cache.borrow_mut().polling = false;
                    break;
                }
                this.refresh(false);
            }
        });
    }

    fn select_graph(&self, graph_id: String) {
        let Ok(parsed) = AutomationGraphId::parse(graph_id) else {
            return;
        };
        {
            let mut cache = self.cache.borrow_mut();
            cache.selected_graph_id = Some(parsed);
            cache.selected_run_id = None;
        }
        self.refresh(true);
    }

    fn select_run(&self, run_id: String) {
        let Ok(parsed) = AutomationRunId::parse(run_id) else {
            return;
        };
        {
            let mut cache = self.cache.borrow_mut();
            cache.selected_run_id = Some(parsed);
        }
        self.refresh(true);
    }

    fn start_run(&self, input: String, retry_from_run_id: Option<AutomationRunId>) {
        let Some(graph_id) = self.cache.borrow().selected_graph_id.clone() else {
            return;
        };
        let trimmed = input.trim().to_string();
        self.mutating.set(true);
        self.error.set(None);
        let this = self.clone();
        detach(async move {
            let res = this
                .management
                .start_automation_run(MutationRequest::new(AutomationRunStartRequest {
                    graph_id,
                    trigger: AutomationRunTrigger::Manual,
                    scheduled_task_id: None,
                    input: (!trimmed.is_empty()).then_some(trimmed),
                    retry_from_run_id,
                    from_node_id: None,
                    now_ms: Some(unix_timestamp_ms()),
                }))
                .await;
            if !this.alive.get() {
                return;
            }
            this.mutating.set(false);
            match res {
                Ok(run) => {
                    this.cache.borrow_mut().selected_run_id = Some(run.id);
                    this.notice.set(Some(
                        copy::text("Workflow started", "工作流已启动", "工作流已啟動").into(),
                    ));
                    this.refresh(false);
                }
                Err(err) => {
                    this.error.set(Some(err.message.into()));
                }
            }
        });
    }

    fn cancel_active_run(&self) {
        let Some(run_id) = self.cache.borrow().runs.first().map(|r| r.id.clone()) else {
            return;
        };
        self.mutating.set(true);
        self.error.set(None);
        let this = self.clone();
        detach(async move {
            let res = this
                .management
                .cancel_automation_run(MutationRequest::new(AutomationRunCancelRequest {
                    run_id,
                    now_ms: Some(unix_timestamp_ms()),
                    reason: Some("Canceled from Vibex Mobile".to_string()),
                }))
                .await;
            if !this.alive.get() {
                return;
            }
            this.mutating.set(false);
            if let Err(err) = res {
                this.error.set(Some(err.message.into()));
            }
            this.refresh(false);
        });
    }

    fn resume_active_run(&self, note: String) {
        let Some(run_id) = self.cache.borrow().runs.first().map(|r| r.id.clone()) else {
            return;
        };
        let trimmed = note.trim().to_string();
        self.mutating.set(true);
        self.error.set(None);
        let this = self.clone();
        detach(async move {
            let res = this
                .management
                .resume_automation_run(MutationRequest::new(AutomationRunResumeRequest {
                    run_id,
                    note: (!trimmed.is_empty()).then_some(trimmed),
                    now_ms: Some(unix_timestamp_ms()),
                }))
                .await;
            if !this.alive.get() {
                return;
            }
            this.mutating.set(false);
            if let Err(err) = res {
                this.error.set(Some(err.message.into()));
            }
            this.refresh(false);
        });
    }

    fn decide_approval(
        &self,
        session_id: String,
        permission_request_id: String,
        approve: bool,
        note: String,
    ) {
        let (Ok(sid), Ok(pid)) = (
            VibexSessionId::parse(session_id),
            RequestId::parse(permission_request_id),
        ) else {
            return;
        };
        let run_id = self.cache.borrow().runs.first().map(|r| r.id.clone());
        let trimmed = note.trim().to_string();
        self.mutating.set(true);
        self.error.set(None);
        let this = self.clone();
        detach(async move {
            let resolve_res = this
                .agent
                .resolve_permission(MutationRequest::new(ResolvePermissionRequest {
                    session_id: sid.clone(),
                    request_id: pid.clone(),
                    resolution: PermissionResolution {
                        request_id: pid,
                        session_id: sid,
                        response: if approve {
                            PermissionResponseKind::Approve
                        } else {
                            PermissionResponseKind::Deny
                        },
                        responder_device_id: None,
                        provider_resolution_id: None,
                        note: (!trimmed.is_empty()).then_some(trimmed.clone()),
                        resolved_at_ms: unix_timestamp_ms(),
                        responder: Some(ApprovalResponder::Human),
                    },
                }))
                .await;
            if !this.alive.get() {
                return;
            }
            let final_res = match resolve_res {
                Ok(_) => {
                    if let Some(rid) = run_id {
                        match this
                            .management
                            .resume_automation_run(MutationRequest::new(
                                AutomationRunResumeRequest {
                                    run_id: rid,
                                    note: (!trimmed.is_empty()).then_some(trimmed),
                                    now_ms: Some(unix_timestamp_ms()),
                                },
                            ))
                            .await
                        {
                            Ok(_) => Ok(()),
                            Err(err)
                                if err.code == "automation_run_not_waiting_for_approval"
                                    || err.code == "mutation_in_progress" =>
                            {
                                Ok(())
                            }
                            Err(err) => Err(err),
                        }
                    } else {
                        Ok(())
                    }
                }
                Err(err) => Err(err),
            };
            this.mutating.set(false);
            match final_res {
                Ok(()) => {
                    this.notice.set(Some(
                        if approve {
                            copy::text(
                                "Approved — workflow continuing",
                                "已批准，工作流继续执行",
                                "已核准，工作流繼續執行",
                            )
                        } else {
                            copy::text("Sent revision feedback", "已提交打回反馈", "已提交退回回饋")
                        }
                        .into(),
                    ));
                }
                Err(err) => this.error.set(Some(err.message.into())),
            }
            this.refresh(false);
        });
    }

    fn create_template(&self, key: String) {
        let kind = match key.as_str() {
            "bug_triage" => WorkflowTemplateKind::BugInvestigation,
            "security_audit" => WorkflowTemplateKind::SecurityAudit,
            _ => WorkflowTemplateKind::FeatureDevelopment,
        };
        let (workspace_root, workspace_mode, project_id, workspace_id) =
            self.workspace_records.with_untracked(|list| {
                list.iter()
                    .find(|w| !vibex_core::is_bot_home_root_path(&w.workspace.root_path, None))
                    .map(|w| {
                        (
                            w.workspace.root_path.clone(),
                            w.workspace.mode,
                            Some(w.project.id.clone()),
                            Some(w.workspace.id.clone()),
                        )
                    })
                    .unwrap_or_else(|| {
                        (".".to_string(), WorkspaceMode::CurrentCheckout, None, None)
                    })
            });
        let req = build_workflow_template_request(
            kind,
            workspace_root,
            workspace_mode,
            project_id,
            workspace_id,
        );
        self.mutating.set(true);
        self.error.set(None);
        let this = self.clone();
        detach(async move {
            let res = this
                .management
                .create_automation_graph(MutationRequest::new(req))
                .await;
            if !this.alive.get() {
                return;
            }
            this.mutating.set(false);
            match res {
                Ok(graph) => {
                    let mut cache = this.cache.borrow_mut();
                    cache.selected_graph_id = Some(graph.id);
                    cache.selected_run_id = None;
                    drop(cache);
                    this.refresh(true);
                }
                Err(err) => this.error.set(Some(err.message.into())),
            }
        });
    }

    fn project(&self) {
        let cache = self.cache.borrow();
        let latest_run = cache.runs.first();
        let viewing_run = cache
            .selected_run_id
            .as_ref()
            .and_then(|rid| cache.runs.iter().find(|r| &r.id == rid))
            .or(latest_run);
        let selected_graph = cache
            .selected_graph_id
            .as_ref()
            .and_then(|gid| cache.graphs.iter().find(|g| &g.id == gid))
            .or_else(|| cache.graphs.first());

        let is_running = latest_run.is_some_and(|r| {
            matches!(
                r.status,
                AutomationRunStatus::Queued | AutomationRunStatus::Running
            )
        });
        let is_waiting =
            latest_run.is_some_and(|r| r.status == AutomationRunStatus::WaitingForApproval);
        let failed_id = viewing_run
            .filter(|r| {
                matches!(
                    r.status,
                    AutomationRunStatus::Failed | AutomationRunStatus::Canceled
                )
            })
            .map(|r| r.id.as_str().to_string());

        let attention = usize::from(is_running || is_waiting);
        self.attention_count.set(attention);
        self.active_run_running.set(is_running);
        self.active_run_waiting.set(is_waiting);
        self.active_run_failed_id.set(failed_id);

        let graph_views: Vec<WorkflowItemView> = cache
            .graphs
            .iter()
            .map(|g| {
                let is_sel = selected_graph.is_some_and(|s| s.id == g.id);
                WorkflowItemView {
                    id: g.id.as_str().to_string(),
                    title: g.title.clone(),
                    step_count: g.nodes.len(),
                    running: is_sel && is_running,
                    waiting_approval: is_sel && is_waiting,
                    has_schedule: matches!(g.trigger, AutomationGraphTrigger::ScheduledTask(_)),
                }
            })
            .collect();
        self.graphs.set(graph_views);
        self.selected_graph_id
            .set(selected_graph.map(|g| g.id.as_str().to_string()));
        self.selected_graph_title
            .set(selected_graph.map(|g| g.title.clone().into()));
        self.selected_graph_workspace
            .set(selected_graph.map(|g| g.workspace_root.clone().into()));

        let run_views: Vec<WorkflowRunItemView> = cache
            .runs
            .iter()
            .map(|r| {
                let (status_label, status_tone) = run_status_view(r.status);
                WorkflowRunItemView {
                    id: r.id.as_str().to_string(),
                    status_label: status_label.to_string(),
                    status_tone,
                    input_preview: r.input.clone(),
                    error_message: r.error_message.clone(),
                    time_label: format_short_time(r.started_at_ms.unwrap_or(r.created_at_ms)),
                    is_selected: viewing_run.is_some_and(|v| v.id == r.id),
                    can_retry: matches!(
                        r.status,
                        AutomationRunStatus::Failed | AutomationRunStatus::Canceled
                    ),
                }
            })
            .collect();
        self.runs.set(run_views);

        let step_views = match selected_graph {
            Some(graph) => {
                let layout = layout_workflow_flowchart(graph, &cache.steps, unix_timestamp_ms());
                layout
                    .nodes
                    .into_iter()
                    .enumerate()
                    .map(|(idx, card)| {
                        let node = graph.nodes.iter().find(|n| n.id == card.node_id);
                        let latest_step = cache
                            .steps
                            .iter()
                            .filter(|s| s.node_id == card.node_id)
                            .max_by_key(|s| (s.attempt, s.created_at_ms));
                        let (status_label, status_tone) =
                            step_status_view(latest_step.map(|s| s.status));
                        let waiting_permission_id = latest_step
                            .filter(|s| s.status == AutomationRunStepStatus::WaitingForApproval)
                            .and_then(|s| s.permission_request_id.as_ref())
                            .map(|id| id.as_str().to_string());
                        let waiting_details = node.and_then(|n| match &n.config {
                            AutomationNodeConfig::ApprovalGate(cfg) => Some(cfg.details.clone()),
                            _ => None,
                        });
                        let agent_label = card
                            .agent_id
                            .clone()
                            .or_else(|| {
                                card.provider_kind.map(|p| {
                                    match p {
                                        vibex_core::ProviderKind::Claude => "Claude",
                                        vibex_core::ProviderKind::Codex => "Codex",
                                        vibex_core::ProviderKind::Acp => "ACP",
                                    }
                                    .to_string()
                                })
                            })
                            .unwrap_or_else(|| node_kind_label(card.kind).to_string());
                        WorkflowStepItemView {
                            node_id: card.node_id.as_str().to_string(),
                            index: idx + 1,
                            title: card.title,
                            kind_label: node_kind_label(card.kind).to_string(),
                            agent_label,
                            status_label: status_label.to_string(),
                            status_tone,
                            attempt: latest_step.map(|s| s.attempt).unwrap_or(1),
                            body_preview: card.prompt_excerpt,
                            output_summary: latest_step.and_then(|s| s.output_summary.clone()),
                            error_message: latest_step.and_then(|s| s.error_message.clone()),
                            session_id: latest_step
                                .and_then(|s| s.session_id.as_ref())
                                .map(|id| id.as_str().to_string()),
                            waiting_permission_id,
                            waiting_details,
                        }
                    })
                    .collect()
            }
            None => Vec::new(),
        };
        self.steps.set(step_views);
    }
}

fn run_status_view(status: AutomationRunStatus) -> (&'static str, WorkflowTone) {
    match status {
        AutomationRunStatus::Queued => (
            copy::text("Queued", "排队中", "排隊中"),
            WorkflowTone::Neutral,
        ),
        AutomationRunStatus::Running => (
            copy::text("Running", "运行中", "執行中"),
            WorkflowTone::Accent,
        ),
        AutomationRunStatus::WaitingForApproval => (
            copy::text("Needs Approval", "等待审批", "等待審批"),
            WorkflowTone::Warning,
        ),
        AutomationRunStatus::Succeeded => (
            copy::text("Succeeded", "已完成", "已完成"),
            WorkflowTone::Success,
        ),
        AutomationRunStatus::Failed => (copy::text("Failed", "失败", "失敗"), WorkflowTone::Danger),
        AutomationRunStatus::Canceled => (
            copy::text("Canceled", "已取消", "已取消"),
            WorkflowTone::Neutral,
        ),
        AutomationRunStatus::Recovered => (
            copy::text("Recovered", "已恢复", "已恢復"),
            WorkflowTone::Warning,
        ),
    }
}

fn step_status_view(status: Option<AutomationRunStepStatus>) -> (&'static str, WorkflowTone) {
    match status {
        None | Some(AutomationRunStepStatus::Queued) => (
            copy::text("Pending", "待执行", "待執行"),
            WorkflowTone::Neutral,
        ),
        Some(AutomationRunStepStatus::Running) => (
            copy::text("Running", "执行中", "執行中"),
            WorkflowTone::Accent,
        ),
        Some(AutomationRunStepStatus::WaitingForApproval) => (
            copy::text("Approval", "待审批", "待審批"),
            WorkflowTone::Warning,
        ),
        Some(AutomationRunStepStatus::Succeeded) => {
            (copy::text("Done", "完成", "完成"), WorkflowTone::Success)
        }
        Some(AutomationRunStepStatus::Failed) => {
            (copy::text("Failed", "失败", "失敗"), WorkflowTone::Danger)
        }
        Some(AutomationRunStepStatus::Skipped) => {
            (copy::text("Skipped", "跳过", "跳過"), WorkflowTone::Neutral)
        }
        Some(AutomationRunStepStatus::Canceled) => (
            copy::text("Canceled", "已取消", "已取消"),
            WorkflowTone::Neutral,
        ),
    }
}

fn node_kind_label(kind: AutomationNodeKind) -> &'static str {
    match kind {
        AutomationNodeKind::AgentPrompt => copy::text("Agent", "Agent", "Agent"),
        AutomationNodeKind::ApprovalGate => copy::text("Approval Gate", "人工把关", "人工把關"),
        AutomationNodeKind::TerminalCheck => copy::text("Terminal Check", "终端校验", "終端校驗"),
        AutomationNodeKind::GitCheck => copy::text("Git Check", "Git 校验", "Git 校驗"),
        AutomationNodeKind::FileCheck => copy::text("File Check", "文件校验", "檔案校驗"),
    }
}

fn format_short_time(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|dt| dt.format("%m-%d %H:%M").to_string())
        .unwrap_or_default()
}
