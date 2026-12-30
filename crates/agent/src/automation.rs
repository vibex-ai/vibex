use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use vibex_core::{
    AgentSessionCallerOrigin, AgentSessionSafety, AgentSessionState, AutomationEdge,
    AutomationEdgeConditionKind, AutomationEdgeId, AutomationGraph, AutomationGraphStatus,
    AutomationNode, AutomationNodeConfig, AutomationNodeId, AutomationRun,
    AutomationRunCancelRequest, AutomationRunCreateRequest, AutomationRunId,
    AutomationRunResumeRequest, AutomationRunStartRequest, AutomationRunStatus, AutomationRunStep,
    AutomationRunStepCreateRequest, AutomationRunStepId, AutomationRunStepListRequest,
    AutomationRunStepStatus, AutomationRunStepUpdateRequest, AutomationRunUpdateRequest,
    CreateAgentSessionRequest, PermissionMode, PermissionRequest, PermissionRequestStatus,
    RedactedDiagnostic, SendAgentMessageRequest, TimelinePayload, UserMessageDelivery, VibexError,
    VibexResult, VibexSessionId, unix_timestamp_ms,
};
use vibex_db::{AutomationGraphRepository, PermissionRepository, TimelineRepository};

use crate::manager::AgentManager;

pub const DEFAULT_AUTOMATION_STALE_AFTER_MS: i64 = 15 * 60 * 1000;
const TERMINAL_CHECK_TIMEOUT_SECS: u64 = 120;
const MAX_STEP_OUTPUT_SUMMARY_CHARS: usize = 3_600;
const MAX_HANDOFF_SNIPPET_CHARS: usize = 1_400;

pub struct AutomationGraphRunner<'a> {
    manager: &'a AgentManager,
    stale_after_ms: i64,
}

impl<'a> AutomationGraphRunner<'a> {
    pub const fn new(manager: &'a AgentManager) -> Self {
        Self {
            manager,
            stale_after_ms: DEFAULT_AUTOMATION_STALE_AFTER_MS,
        }
    }

    pub const fn with_stale_after_ms(mut self, stale_after_ms: i64) -> Self {
        self.stale_after_ms = stale_after_ms;
        self
    }

    /// Validates the graph, persists the initial `Running` run row (and clones
    /// upstream succeeded steps when retrying from an earlier run), and returns
    /// immediately so callers can execute the run either inline or in a
    /// background task.
    pub fn prepare_run(
        &self,
        request: AutomationRunStartRequest,
    ) -> VibexResult<(AutomationGraph, AutomationRun)> {
        let now_ms = request.now_ms.unwrap_or_else(unix_timestamp_ms);
        let graph = self.load_executable_graph(&request.graph_id)?;
        validate_graph_for_runtime(&graph)?;

        let inherited_input = if request
            .input
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            request.input.clone()
        } else if let Some(prev_run_id) = request.retry_from_run_id.as_ref() {
            let conn = self.manager.open_migrated()?;
            AutomationGraphRepository::get_run(&conn, prev_run_id)?.and_then(|prev| prev.input)
        } else {
            None
        };

        let conn = self.manager.open_migrated()?;
        let run = AutomationGraphRepository::create_run(
            &conn,
            AutomationRunCreateRequest {
                graph_id: graph.id.clone(),
                status: AutomationRunStatus::Running,
                trigger: request.trigger,
                scheduled_task_id: request.scheduled_task_id,
                session_id: None,
                input: inherited_input,
                started_at_ms: Some(now_ms),
                ended_at_ms: None,
                error_code: None,
                error_message: None,
                redacted_diagnostics: Vec::new(),
            },
        )?;

        if let Some(prev_run_id) = request.retry_from_run_id.as_ref() {
            self.seed_completed_steps_for_retry(
                &conn,
                &graph,
                prev_run_id,
                &run.id,
                request.from_node_id.as_ref(),
                now_ms,
            )?;
        }
        drop(conn);

        Ok((graph, run))
    }

    pub async fn start_graph(
        &self,
        request: AutomationRunStartRequest,
    ) -> VibexResult<AutomationRun> {
        let now_ms = request.now_ms.unwrap_or_else(unix_timestamp_ms);
        let (graph, run) = self.prepare_run(request)?;
        Box::pin(self.execute_run(graph, run, now_ms)).await
    }

    /// Validates waiting approval step(s), updates their resolution state, and
    /// prepares the run for continued execution.
    ///
    /// Returns:
    /// - `Ok(ResumePreparation::Ready(graph, run, feedback))` when ready to continue
    /// - `Ok(ResumePreparation::Finished(run))` when still pending or terminated
    pub fn prepare_resume_run(
        &self,
        request: AutomationRunResumeRequest,
    ) -> VibexResult<ResumePreparation> {
        let now_ms = request.now_ms.unwrap_or_else(unix_timestamp_ms);
        let conn = self.manager.open_migrated()?;
        let run = AutomationGraphRepository::get_run(&conn, &request.run_id)?.ok_or_else(|| {
            VibexError::storage(
                "automation_run_not_found",
                "automation graph run was not found",
            )
            .with_diagnostic("automationRunId", request.run_id.as_str())
        })?;
        drop(conn);

        if run.status != AutomationRunStatus::WaitingForApproval {
            return Err(VibexError::conflict(
                "automation_run_not_waiting_for_approval",
                "automation graph run is not waiting for approval",
            )
            .with_diagnostic("automationRunId", run.id.as_str()));
        }

        let graph = self.load_executable_graph(&run.graph_id)?;
        let waiting_steps = self.waiting_steps_for_run(&run.id)?;
        if waiting_steps.is_empty() {
            let failed = self.update_run_failure(
                run,
                now_ms,
                "automation/waiting_step_missing",
                "automation run was waiting but no waiting step was found",
                Vec::new(),
            )?;
            return Ok(ResumePreparation::Finished(failed));
        }

        let resume_note = request
            .note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let mut loopback_triggers: Vec<(AutomationNodeId, String)> = Vec::new();

        for step in waiting_steps {
            let Some(permission_request_id) = step.permission_request_id.clone() else {
                continue;
            };
            let conn = self.manager.open_migrated()?;
            let Some(permission) =
                PermissionRepository::get_request(&conn, &permission_request_id)?
            else {
                drop(conn);
                let failed_step = self.update_step_failure(
                    step,
                    now_ms,
                    "automation/permission_missing",
                    "automation approval request was not found",
                    Vec::new(),
                )?;
                let failed_run = self.update_run_failure(
                    run,
                    now_ms,
                    "automation/permission_missing",
                    "automation approval request was not found",
                    vec![RedactedDiagnostic {
                        key: "stepId".to_string(),
                        value: failed_step.id.to_string(),
                    }],
                )?;
                return Ok(ResumePreparation::Finished(failed_run));
            };
            drop(conn);

            match permission.status {
                PermissionRequestStatus::Approved => {
                    let output = resume_note
                        .clone()
                        .map(|n| format!("Approved with note: {n}"))
                        .or_else(|| Some("Approved".to_string()));
                    self.update_step_success(step, now_ms, output)?;
                }
                PermissionRequestStatus::Denied | PermissionRequestStatus::Expired => {
                    let denial_reason = resume_note
                        .clone()
                        .unwrap_or_else(|| "Approval was denied or expired".to_string());
                    let has_failure_loopback = graph.edges.iter().any(|e| {
                        e.source_node_id == step.node_id
                            && e.condition.kind == AutomationEdgeConditionKind::OnFailure
                    });
                    let failed_step = self.update_step_failure(
                        step.clone(),
                        now_ms,
                        "automation/permission_denied",
                        &denial_reason,
                        vec![RedactedDiagnostic {
                            key: "permissionRequestId".to_string(),
                            value: permission.id.to_string(),
                        }],
                    )?;
                    if has_failure_loopback {
                        loopback_triggers.push((step.node_id.clone(), denial_reason));
                    } else {
                        let failed_run = self.update_run_failure(
                            run,
                            now_ms,
                            "automation/permission_denied",
                            "automation approval was denied or expired",
                            vec![RedactedDiagnostic {
                                key: "stepId".to_string(),
                                value: failed_step.id.to_string(),
                            }],
                        )?;
                        return Ok(ResumePreparation::Finished(failed_run));
                    }
                }
                PermissionRequestStatus::Pending => {
                    return Ok(ResumePreparation::Finished(run));
                }
            }
        }

        let conn = self.manager.open_migrated()?;
        let running = AutomationGraphRepository::update_run(
            &conn,
            AutomationRunUpdateRequest {
                id: run.id.clone(),
                status: Some(AutomationRunStatus::Running),
                scheduled_task_id: None,
                clear_scheduled_task_id: false,
                session_id: run.session_id.clone(),
                clear_session_id: false,
                started_at_ms: None,
                clear_started_at_ms: false,
                ended_at_ms: None,
                clear_ended_at_ms: true,
                error_code: None,
                clear_error_code: true,
                error_message: None,
                clear_error_message: true,
                redacted_diagnostics: Some(Vec::new()),
            },
        )?;
        drop(conn);

        Ok(ResumePreparation::Ready {
            graph: Box::new(graph),
            run: running,
            initial_loopbacks: loopback_triggers,
        })
    }

    pub async fn resume_run(
        &self,
        request: AutomationRunResumeRequest,
    ) -> VibexResult<AutomationRun> {
        let now_ms = request.now_ms.unwrap_or_else(unix_timestamp_ms);
        match self.prepare_resume_run(request)? {
            ResumePreparation::Finished(run) => Ok(run),
            ResumePreparation::Ready {
                graph,
                run,
                initial_loopbacks,
            } => {
                Box::pin(self.execute_run_with_loopbacks(*graph, run, now_ms, initial_loopbacks))
                    .await
            }
        }
    }

    /// Cancels a run and marks any active steps as canceled, returning the
    /// updated run along with any active session IDs that should be interrupted.
    pub fn cancel_run_collecting_sessions(
        &self,
        request: AutomationRunCancelRequest,
    ) -> VibexResult<(AutomationRun, Vec<VibexSessionId>)> {
        let now_ms = request.now_ms.unwrap_or_else(unix_timestamp_ms);
        let conn = self.manager.open_migrated()?;
        let run = AutomationGraphRepository::get_run(&conn, &request.run_id)?.ok_or_else(|| {
            VibexError::storage(
                "automation_run_not_found",
                "automation graph run was not found",
            )
            .with_diagnostic("automationRunId", request.run_id.as_str())
        })?;

        if !matches!(
            run.status,
            AutomationRunStatus::Queued
                | AutomationRunStatus::Running
                | AutomationRunStatus::WaitingForApproval
        ) {
            return Err(VibexError::conflict(
                "automation_run_not_cancelable",
                "automation graph run cannot be canceled from its current status",
            )
            .with_diagnostic("automationRunId", run.id.as_str()));
        }

        let steps = AutomationGraphRepository::list_run_steps(
            &conn,
            AutomationRunStepListRequest {
                run_id: Some(run.id.clone()),
                node_id: None,
                status: None,
                limit: Some(200),
            },
        )?;
        let mut active_sessions = Vec::new();
        for step in steps {
            if matches!(
                step.status,
                AutomationRunStepStatus::Queued
                    | AutomationRunStepStatus::Running
                    | AutomationRunStepStatus::WaitingForApproval
            ) {
                if let Some(sid) = step.session_id.clone()
                    && !active_sessions.contains(&sid)
                {
                    active_sessions.push(sid);
                }
                let _ = AutomationGraphRepository::update_run_step(
                    &conn,
                    AutomationRunStepUpdateRequest {
                        id: step.id,
                        status: Some(AutomationRunStepStatus::Canceled),
                        session_id: step.session_id,
                        clear_session_id: false,
                        permission_request_id: step.permission_request_id,
                        clear_permission_request_id: false,
                        attempt: None,
                        output_summary: None,
                        clear_output_summary: false,
                        started_at_ms: None,
                        clear_started_at_ms: false,
                        ended_at_ms: Some(now_ms),
                        clear_ended_at_ms: false,
                        error_code: Some("automation/run_canceled".to_string()),
                        clear_error_code: false,
                        error_message: Some("automation graph run was canceled".to_string()),
                        clear_error_message: false,
                        redacted_diagnostics: None,
                    },
                );
            }
        }
        if let Some(sid) = run.session_id.clone()
            && !active_sessions.contains(&sid)
        {
            active_sessions.push(sid);
        }

        let diagnostics = request
            .reason
            .filter(|value| !value.trim().is_empty())
            .map(|value| {
                vec![RedactedDiagnostic {
                    key: "cancelReason".to_string(),
                    value: truncate_diagnostic(&value),
                }]
            })
            .unwrap_or_default();

        let canceled = AutomationGraphRepository::update_run(
            &conn,
            AutomationRunUpdateRequest {
                id: run.id,
                status: Some(AutomationRunStatus::Canceled),
                scheduled_task_id: None,
                clear_scheduled_task_id: false,
                session_id: run.session_id,
                clear_session_id: false,
                started_at_ms: None,
                clear_started_at_ms: false,
                ended_at_ms: Some(now_ms),
                clear_ended_at_ms: false,
                error_code: Some("automation/run_canceled".to_string()),
                clear_error_code: false,
                error_message: Some("automation graph run was canceled".to_string()),
                clear_error_message: false,
                redacted_diagnostics: Some(diagnostics),
            },
        )?;
        Ok((canceled, active_sessions))
    }

    pub fn cancel_run(&self, request: AutomationRunCancelRequest) -> VibexResult<AutomationRun> {
        let (canceled, _) = self.cancel_run_collecting_sessions(request)?;
        Ok(canceled)
    }

    /// Finds an active `WaitingForApproval` workflow run that is blocked on
    /// `permission_request_id` so permission resolution can automatically
    /// resume the workflow without an extra manual click.
    pub fn find_waiting_run_for_permission(
        &self,
        permission_request_id: &vibex_core::RequestId,
    ) -> VibexResult<Option<AutomationRunId>> {
        let conn = self.manager.open_migrated()?;
        let waiting_steps = AutomationGraphRepository::list_run_steps(
            &conn,
            AutomationRunStepListRequest {
                run_id: None,
                node_id: None,
                status: Some(AutomationRunStepStatus::WaitingForApproval),
                limit: Some(100),
            },
        )?;
        for step in waiting_steps {
            if step.permission_request_id.as_ref() == Some(permission_request_id)
                && let Some(run) = AutomationGraphRepository::get_run(&conn, &step.run_id)?
                && run.status == AutomationRunStatus::WaitingForApproval
            {
                return Ok(Some(run.id));
            }
        }
        Ok(None)
    }

    pub fn recover_stale_runs(&self, now_ms: i64) -> VibexResult<Vec<AutomationRun>> {
        let before_ms = now_ms.saturating_sub(self.stale_after_ms);
        let conn = self.manager.open_migrated()?;
        let runs = AutomationGraphRepository::list_runs(
            &conn,
            vibex_core::AutomationRunListRequest {
                graph_id: None,
                status: Some(AutomationRunStatus::Running),
                limit: Some(100),
            },
        )?;
        drop(conn);

        let mut recovered = Vec::new();
        for run in runs
            .into_iter()
            .filter(|run| run.updated_at_ms <= before_ms)
        {
            recovered.push(self.update_run_failure(
                run,
                now_ms,
                "automation/recovered_stale_run",
                "automation graph run was recovered after restart",
                vec![RedactedDiagnostic {
                    key: "recoveredBy".to_string(),
                    value: "automation_recovery".to_string(),
                }],
            )?);
        }
        Ok(recovered)
    }

    pub async fn execute_run(
        &self,
        graph: AutomationGraph,
        run: AutomationRun,
        now_ms: i64,
    ) -> VibexResult<AutomationRun> {
        Box::pin(self.execute_run_with_loopbacks(graph, run, now_ms, Vec::new())).await
    }

    pub async fn execute_run_with_initial_loopbacks(
        &self,
        graph: AutomationGraph,
        run: AutomationRun,
        now_ms: i64,
        initial_loopbacks: Vec<(AutomationNodeId, String)>,
    ) -> VibexResult<AutomationRun> {
        Box::pin(self.execute_run_with_loopbacks(graph, run, now_ms, initial_loopbacks)).await
    }

    async fn execute_run_with_loopbacks(
        &self,
        graph: AutomationGraph,
        run: AutomationRun,
        _initial_now_ms: i64,
        initial_loopbacks: Vec<(AutomationNodeId, String)>,
    ) -> VibexResult<AutomationRun> {
        let topology = GraphTopology::build(&graph)?;
        let node_by_id: HashMap<AutomationNodeId, AutomationNode> = graph
            .nodes
            .iter()
            .cloned()
            .map(|n| (n.id.clone(), n))
            .collect();

        // Hydrate state from any already persisted steps (resume or retry_from_run_id).
        let existing_steps = self.all_steps_for_run(&run.id)?;
        let mut succeeded_nodes: HashSet<AutomationNodeId> = HashSet::new();
        let mut failed_nodes: HashSet<AutomationNodeId> = HashSet::new();
        let mut node_attempts: HashMap<AutomationNodeId, u32> = HashMap::new();
        let mut node_outputs: HashMap<AutomationNodeId, String> = HashMap::new();
        let mut retry_counts: HashMap<AutomationEdgeId, u8> = HashMap::new();
        let mut retry_feedback: HashMap<AutomationNodeId, String> = HashMap::new();
        let mut activated_failure_branches: HashSet<AutomationNodeId> = HashSet::new();

        // Steps are returned newest attempt first; only take latest per node.
        let mut seen_latest: HashSet<AutomationNodeId> = HashSet::new();
        for step in existing_steps {
            let max_att = node_attempts.entry(step.node_id.clone()).or_insert(0);
            *max_att = (*max_att).max(step.attempt);
            if !seen_latest.insert(step.node_id.clone()) {
                continue;
            }
            if let Some(summary) = step.output_summary.clone() {
                node_outputs.insert(step.node_id.clone(), summary);
            }
            match step.status {
                AutomationRunStepStatus::Succeeded | AutomationRunStepStatus::Skipped => {
                    succeeded_nodes.insert(step.node_id.clone());
                }
                AutomationRunStepStatus::Failed => {
                    failed_nodes.insert(step.node_id.clone());
                }
                _ => {}
            }
        }

        // Apply any approval-gate denial loopbacks right away.
        for (source_id, feedback) in initial_loopbacks {
            if let Some(loop_edge) = topology.loopback_edge_from(&source_id) {
                let target_id = loop_edge.target_node_id.clone();
                let count = retry_counts.entry(loop_edge.id.clone()).or_insert(0);
                let cap = loop_edge.condition.effective_max_retries();
                if *count < cap {
                    *count += 1;
                    retry_feedback.insert(target_id.clone(), feedback);
                    let reset_set = topology.nodes_between(&target_id, &source_id);
                    for nid in reset_set {
                        succeeded_nodes.remove(&nid);
                        failed_nodes.remove(&nid);
                    }
                }
            }
        }

        let mut safety_guard_waves = 0usize;
        let max_waves = (graph.nodes.len() * 8).max(32);

        loop {
            safety_guard_waves += 1;
            if safety_guard_waves > max_waves {
                return self.update_run_failure(
                    run,
                    unix_timestamp_ms(),
                    "automation/max_waves_exceeded",
                    "automation workflow exceeded maximum execution waves",
                    Vec::new(),
                );
            }

            // Respect mid-run cancelation before launching each wave.
            if let Some(current_run) = self.reload_run(&run.id)?
                && current_run.status == AutomationRunStatus::Canceled
            {
                return Ok(current_run);
            }

            // Pick all nodes ready to execute in this parallel wave.
            let mut ready_ids: Vec<AutomationNodeId> = Vec::new();
            for node_id in &topology.ordered_node_ids {
                if succeeded_nodes.contains(node_id) || failed_nodes.contains(node_id) {
                    continue;
                }
                let forward_preds = topology.forward_predecessors(node_id);
                let failure_preds = topology.forward_failure_predecessors(node_id);

                let eligible = if !forward_preds.is_empty() {
                    forward_preds.iter().all(|p| succeeded_nodes.contains(p))
                } else if !failure_preds.is_empty() {
                    activated_failure_branches.contains(node_id)
                } else {
                    true
                };

                if eligible {
                    ready_ids.push(node_id.clone());
                }
            }

            if ready_ids.is_empty() {
                break;
            }

            let wave_now_ms = unix_timestamp_ms();
            let mut wave_futures: Vec<WaveNodeFuture<'_>> = Vec::with_capacity(ready_ids.len());

            for node_id in ready_ids {
                let Some(node) = node_by_id.get(&node_id).cloned() else {
                    continue;
                };
                let next_attempt = node_attempts.get(&node_id).copied().unwrap_or(0) + 1;
                node_attempts.insert(node_id.clone(), next_attempt);

                let mut upstream_outputs: Vec<(String, String)> = Vec::new();
                for pred_id in topology.forward_predecessors(&node_id) {
                    if let Some(out) = node_outputs.get(pred_id)
                        && let Some(pred_node) = node_by_id.get(pred_id)
                    {
                        upstream_outputs.push((pred_node.title.clone(), out.clone()));
                    }
                }
                let feedback = retry_feedback.remove(&node_id);
                let has_review_loopback = topology.loopback_edge_from(&node_id).is_some();

                let graph_ref = &graph;
                let run_ref = &run;
                let ctx = StepExecutionContext {
                    attempt: next_attempt,
                    run_input: run.input.clone(),
                    upstream_outputs,
                    retry_feedback: feedback,
                    has_review_loopback,
                };
                wave_futures.push(Box::pin(async move {
                    let res = self
                        .execute_node(graph_ref, run_ref, &node, ctx, wave_now_ms)
                        .await?;
                    Ok((node_id, res))
                }));
            }

            let wave_results = join_all_futures(wave_futures).await;

            // Check cancelation right after wave completes so canceled runs never advance.
            if let Some(current_run) = self.reload_run(&run.id)?
                && current_run.status == AutomationRunStatus::Canceled
            {
                return Ok(current_run);
            }

            let mut waiting_triggered = false;
            let mut terminal_failure: Option<(
                AutomationRunStepId,
                String,
                String,
                Vec<RedactedDiagnostic>,
            )> = None;
            let mut triggered_loopback = false;

            for item in wave_results {
                let (node_id, outcome) = item?;
                match outcome {
                    NodeExecution::Succeeded { output_summary } => {
                        succeeded_nodes.insert(node_id.clone());
                        failed_nodes.remove(&node_id);
                        if let Some(summary) = output_summary {
                            node_outputs.insert(node_id, summary);
                        }
                    }
                    NodeExecution::Waiting => {
                        waiting_triggered = true;
                    }
                    NodeExecution::Failed {
                        step_id,
                        error_code,
                        error_message,
                        feedback,
                        diagnostics,
                    } => {
                        if let Some(summary) = feedback.clone() {
                            node_outputs.insert(node_id.clone(), summary);
                        }
                        if let Some(loop_edge) = topology.loopback_edge_from(&node_id).cloned() {
                            let cap = loop_edge.condition.effective_max_retries();
                            let used = retry_counts.entry(loop_edge.id.clone()).or_insert(0);
                            if *used < cap {
                                *used += 1;
                                let target_id = loop_edge.target_node_id.clone();
                                let fb = feedback.unwrap_or_else(|| error_message.clone());
                                retry_feedback.insert(
                                    target_id.clone(),
                                    format!(
                                        "Retry {}/{cap} triggered by {}: {}",
                                        *used,
                                        node_by_id
                                            .get(&node_id)
                                            .map(|n| n.title.as_str())
                                            .unwrap_or("review"),
                                        fb
                                    ),
                                );
                                let reset_set = topology.nodes_between(&target_id, &node_id);
                                for nid in reset_set {
                                    succeeded_nodes.remove(&nid);
                                    failed_nodes.remove(&nid);
                                }
                                triggered_loopback = true;
                                continue;
                            }
                        }

                        // Check forward failure branch edges (non-loopback OnFailure).
                        let failure_targets = topology.forward_failure_targets(&node_id);
                        if !failure_targets.is_empty() {
                            failed_nodes.insert(node_id.clone());
                            for target in failure_targets {
                                activated_failure_branches.insert(target.clone());
                            }
                            continue;
                        }

                        failed_nodes.insert(node_id);
                        if terminal_failure.is_none() {
                            terminal_failure =
                                Some((step_id, error_code, error_message, diagnostics));
                        }
                    }
                }
            }

            if waiting_triggered {
                return self.reload_run(&run.id)?.ok_or_else(|| {
                    VibexError::storage(
                        "automation_run_not_found",
                        "automation graph run was not found",
                    )
                    .with_diagnostic("automationRunId", run.id.as_str())
                });
            }

            if let Some((step_id, code, message, mut diagnostics)) = terminal_failure
                && !triggered_loopback
            {
                diagnostics.push(RedactedDiagnostic {
                    key: "stepId".to_string(),
                    value: step_id.to_string(),
                });
                return self.update_run_failure(
                    run,
                    unix_timestamp_ms(),
                    &code,
                    &message,
                    diagnostics,
                );
            }
        }

        // Final cancelation guard before marking Succeeded.
        if let Some(current_run) = self.reload_run(&run.id)?
            && current_run.status == AutomationRunStatus::Canceled
        {
            return Ok(current_run);
        }

        let conn = self.manager.open_migrated()?;
        AutomationGraphRepository::update_run(
            &conn,
            AutomationRunUpdateRequest {
                id: run.id,
                status: Some(AutomationRunStatus::Succeeded),
                scheduled_task_id: None,
                clear_scheduled_task_id: false,
                session_id: run.session_id,
                clear_session_id: false,
                started_at_ms: None,
                clear_started_at_ms: false,
                ended_at_ms: Some(unix_timestamp_ms()),
                clear_ended_at_ms: false,
                error_code: None,
                clear_error_code: true,
                error_message: None,
                clear_error_message: true,
                redacted_diagnostics: Some(Vec::new()),
            },
        )
    }

    async fn execute_node(
        &self,
        graph: &AutomationGraph,
        run: &AutomationRun,
        node: &AutomationNode,
        ctx: StepExecutionContext,
        now_ms: i64,
    ) -> VibexResult<NodeExecution> {
        let step = self.create_running_step(run, node, ctx.attempt, now_ms)?;
        match &node.config {
            AutomationNodeConfig::AgentPrompt(config) => {
                self.execute_agent_prompt_node(graph, run, node, step, config, ctx, now_ms)
                    .await
            }
            AutomationNodeConfig::ApprovalGate(config) => {
                self.execute_approval_gate_node(graph, run, node, step, config, ctx, now_ms)
                    .await
            }
            AutomationNodeConfig::TerminalCheck(config) => {
                self.execute_terminal_check_node(graph, step, config, now_ms)
                    .await
            }
            AutomationNodeConfig::GitCheck(config) => {
                self.execute_git_check_node(graph, step, config, now_ms)
                    .await
            }
            AutomationNodeConfig::FileCheck(config) => {
                self.execute_file_check_node(graph, step, config, now_ms)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_agent_prompt_node(
        &self,
        graph: &AutomationGraph,
        run: &AutomationRun,
        node: &AutomationNode,
        step: AutomationRunStep,
        config: &vibex_core::AutomationAgentPromptConfig,
        ctx: StepExecutionContext,
        now_ms: i64,
    ) -> VibexResult<NodeExecution> {
        let workspace_root = config
            .workspace_root
            .clone()
            .unwrap_or_else(|| graph.workspace_root.clone());
        let workspace_mode = config.workspace_mode.unwrap_or(graph.workspace_mode);

        let mut runtime = if let Some(explicit_selection) = config.runtime_selection.clone() {
            explicit_selection
        } else {
            let provider_kind = config
                .provider_kind
                .or(graph.provider_kind)
                .unwrap_or(vibex_core::ProviderKind::Codex);
            self.manager.resolve_initial_runtime_selection(
                config
                    .provider_profile_id
                    .clone()
                    .or_else(|| graph.provider_profile_id.clone()),
                provider_kind,
                graph.project_id.as_ref(),
                graph.workspace_id.as_ref(),
            )?
        };

        // Respect user-configured full-access / YOLO posture without force-clamping.
        let mode_is_yolo = runtime.mode_id.as_deref().is_some_and(|mode| {
            vibex_core::is_full_access_mode(mode) || vibex_core::is_auto_approval_mode(mode)
        });
        let safety_is_yolo = config.safety.as_ref().is_some_and(|s| {
            s.bypass_all_permissions || s.permission_mode == PermissionMode::BypassAll
        });
        let allow_full_access = mode_is_yolo || safety_is_yolo;
        let caller_origin = AgentSessionCallerOrigin::AutomationGraph { allow_full_access };

        let ceiling = vibex_core::effective_mode_ceiling(caller_origin);
        vibex_core::clamp_runtime_selection_for_ceiling(&mut runtime, ceiling);

        let desired_safety = match (&config.safety, allow_full_access) {
            (Some(s), _) => s.clone(),
            (None, true) => AgentSessionSafety {
                permission_mode: PermissionMode::BypassAll,
                ask_on_risk: false,
                bypass_all_permissions: true,
            },
            (None, false) => AgentSessionSafety::workspace_write_ask_on_risk(),
        };
        let automation_safety = vibex_core::clamp_safety_for_caller(desired_safety, caller_origin);

        let session_title = if ctx.attempt > 1 {
            format!(
                "Automation: {} / {} (#{})",
                graph.title, node.title, ctx.attempt
            )
        } else {
            format!("Automation: {} / {}", graph.title, node.title)
        };

        let session = match self
            .manager
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: runtime.clone(),
                workspace_root,
                workspace_mode,
                title: Some(session_title),
                safety: Some(automation_safety),
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
        {
            Ok(session) => session,
            Err(err) => {
                let failed_step = self.update_step_from_error(step, unix_timestamp_ms(), &err)?;
                return Ok(NodeExecution::Failed {
                    step_id: failed_step.id,
                    error_code: err.code.clone(),
                    error_message: err.message.clone(),
                    feedback: Some(err.message.clone()),
                    diagnostics: redacted_diagnostics_from_error(&err),
                });
            }
        };

        let step = self.update_step_session(step, Some(session.id.clone()))?;
        let run = self.update_run_session(run.clone(), Some(session.id.clone()))?;

        let rendered_prompt = build_agent_step_prompt(&config.prompt_template, &ctx);

        match self
            .manager
            .send_message(SendAgentMessageRequest {
                mentions: Vec::new(),
                session_id: session.id.clone(),
                message_idempotency_key: format!(
                    "automation:{}:{}:{}",
                    run.id.as_str(),
                    step.id.as_str(),
                    ctx.attempt
                ),
                desired_runtime: runtime.clone(),
                text: rendered_prompt,
                attachments: Vec::new(),
                reasoning_effort: runtime.reasoning_effort.clone(),
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::SystemContinuation {
                    policy_id: "automation".to_string(),
                    trigger_event_id: run.id.as_str().to_string(),
                },
            })
            .await
        {
            Ok(_) => {
                let session = self.manager.get_session(&session.id).await?;
                if session.state == AgentSessionState::NeedsInput {
                    let pending = {
                        let conn = self.manager.open_migrated()?;
                        PermissionRepository::pending_for_session(&conn, &session.id)?
                    };
                    let permission_request_id = pending.first().map(|request| request.id.clone());
                    self.update_step_waiting(step, permission_request_id, unix_timestamp_ms())?;
                    self.update_run_waiting(run, now_ms)?;
                    return Ok(NodeExecution::Waiting);
                }

                let output_summary = self.latest_agent_message_summary(&session.id)?;

                if ctx.has_review_loopback
                    && output_summary
                        .as_deref()
                        .is_some_and(indicates_review_changes_needed)
                {
                    let feedback = output_summary
                        .clone()
                        .unwrap_or_else(|| "Review requested changes".to_string());
                    let failed_step = self.update_step_failure_with_output(
                        step,
                        unix_timestamp_ms(),
                        "automation/review_changes_needed",
                        "Review step requested changes before continuing",
                        Some(feedback.clone()),
                        Vec::new(),
                    )?;
                    return Ok(NodeExecution::Failed {
                        step_id: failed_step.id,
                        error_code: "automation/review_changes_needed".to_string(),
                        error_message: "Review step requested changes before continuing"
                            .to_string(),
                        feedback: Some(feedback),
                        diagnostics: Vec::new(),
                    });
                }

                self.update_step_success(step, unix_timestamp_ms(), output_summary.clone())?;
                Ok(NodeExecution::Succeeded { output_summary })
            }
            Err(err) => {
                let failed_step = self.update_step_from_error(step, unix_timestamp_ms(), &err)?;
                Ok(NodeExecution::Failed {
                    step_id: failed_step.id,
                    error_code: err.code.clone(),
                    error_message: err.message.clone(),
                    feedback: Some(err.message.clone()),
                    diagnostics: redacted_diagnostics_from_error(&err),
                })
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_approval_gate_node(
        &self,
        graph: &AutomationGraph,
        run: &AutomationRun,
        node: &AutomationNode,
        step: AutomationRunStep,
        config: &vibex_core::AutomationApprovalGateConfig,
        ctx: StepExecutionContext,
        now_ms: i64,
    ) -> VibexResult<NodeExecution> {
        let provider_kind = graph
            .provider_kind
            .unwrap_or(vibex_core::ProviderKind::Codex);
        let mut runtime = self.manager.resolve_initial_runtime_selection(
            graph.provider_profile_id.clone(),
            provider_kind,
            graph.project_id.as_ref(),
            graph.workspace_id.as_ref(),
        )?;
        vibex_core::clamp_runtime_selection_for_ceiling(
            &mut runtime,
            vibex_core::effective_mode_ceiling(AgentSessionCallerOrigin::AutomationGraph {
                allow_full_access: false,
            }),
        );
        let session = self
            .manager
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime,
                workspace_root: graph.workspace_root.clone(),
                workspace_mode: graph.workspace_mode,
                title: Some(format!(
                    "Automation approval: {} / {}",
                    graph.title, node.title
                )),
                safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await?;
        let step = self.update_step_session(step, Some(session.id.clone()))?;
        let run = self.update_run_session(run.clone(), Some(session.id.clone()))?;

        let mut details = vec![vibex_core::PermissionActionDetail {
            label: "approval".to_string(),
            value: truncate_diagnostic(&config.details),
        }];
        if let Some(task) = ctx.run_input.as_deref().filter(|s| !s.trim().is_empty()) {
            details.push(vibex_core::PermissionActionDetail {
                label: "task".to_string(),
                value: truncate_diagnostic(task),
            });
        }
        if let Some((prev_title, prev_out)) = ctx.upstream_outputs.last() {
            details.push(vibex_core::PermissionActionDetail {
                label: prev_title.clone(),
                value: truncate_diagnostic(prev_out),
            });
        }

        let permission = PermissionRequest {
            id: vibex_core::RequestId::new(),
            session_id: session.id.clone(),
            project_id: graph.project_id.clone(),
            workspace_id: graph.workspace_id.clone(),
            provider_request_id: Some(format!("automation:{}", step.id.as_str())),
            risk_category: config.risk_category,
            title: config.title.clone(),
            details,
            allowed_responses: config.allowed_responses.clone(),
            response_options: Vec::new(),
            status: PermissionRequestStatus::Pending,
            requested_at_ms: now_ms,
            expires_at_ms: None,
        };
        self.manager
            .record_permission_request(permission.clone())
            .await?;
        self.update_step_waiting(step, Some(permission.id), now_ms)?;
        self.update_run_waiting(run, now_ms)?;
        Ok(NodeExecution::Waiting)
    }

    async fn execute_terminal_check_node(
        &self,
        graph: &AutomationGraph,
        step: AutomationRunStep,
        config: &vibex_core::AutomationTerminalCheckConfig,
        _now_ms: i64,
    ) -> VibexResult<NodeExecution> {
        let cmd_str = config.command_preview.trim();
        if cmd_str.is_empty() {
            let failed_step = self.update_step_failure(
                step,
                unix_timestamp_ms(),
                "automation/terminal_command_empty",
                "Terminal check command is empty",
                Vec::new(),
            )?;
            return Ok(NodeExecution::Failed {
                step_id: failed_step.id,
                error_code: "automation/terminal_command_empty".to_string(),
                error_message: "Terminal check command is empty".to_string(),
                feedback: Some("Terminal check command is empty".to_string()),
                diagnostics: Vec::new(),
            });
        }

        let workspace_dir = PathBuf::from(&graph.workspace_root);
        let mut command = if cfg!(windows) {
            let mut c = tokio::process::Command::new("cmd");
            c.arg("/C").arg(cmd_str);
            c
        } else {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-c").arg(cmd_str);
            c
        };
        if workspace_dir.is_dir() {
            command.current_dir(&workspace_dir);
        }

        let output_res = tokio::time::timeout(
            Duration::from_secs(TERMINAL_CHECK_TIMEOUT_SECS),
            command.output(),
        )
        .await;

        let output = match output_res {
            Ok(Ok(out)) => out,
            Ok(Err(err)) => {
                let msg = format!("Failed to spawn terminal check: {err}");
                let failed_step = self.update_step_failure(
                    step,
                    unix_timestamp_ms(),
                    "automation/terminal_spawn_failed",
                    &msg,
                    Vec::new(),
                )?;
                return Ok(NodeExecution::Failed {
                    step_id: failed_step.id,
                    error_code: "automation/terminal_spawn_failed".to_string(),
                    error_message: msg.clone(),
                    feedback: Some(msg),
                    diagnostics: Vec::new(),
                });
            }
            Err(_) => {
                let msg = format!(
                    "Terminal check timed out after {}s",
                    TERMINAL_CHECK_TIMEOUT_SECS
                );
                let failed_step = self.update_step_failure(
                    step,
                    unix_timestamp_ms(),
                    "automation/terminal_timeout",
                    &msg,
                    Vec::new(),
                )?;
                return Ok(NodeExecution::Failed {
                    step_id: failed_step.id,
                    error_code: "automation/terminal_timeout".to_string(),
                    error_message: msg.clone(),
                    feedback: Some(msg),
                    diagnostics: Vec::new(),
                });
            }
        };

        let exit_code = output.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let combined = format_command_output(exit_code, &stdout, &stderr);

        let passed = evaluate_terminal_condition(&config.condition, exit_code, &combined);
        if passed {
            self.update_step_success(step, unix_timestamp_ms(), Some(combined.clone()))?;
            Ok(NodeExecution::Succeeded {
                output_summary: Some(combined),
            })
        } else {
            let msg = format!(
                "Terminal check failed (exit code {exit_code}, condition: {})",
                config.condition
            );
            let failed_step = self.update_step_failure_with_output(
                step,
                unix_timestamp_ms(),
                "automation/terminal_check_failed",
                &msg,
                Some(combined.clone()),
                vec![RedactedDiagnostic {
                    key: "exitCode".to_string(),
                    value: exit_code.to_string(),
                }],
            )?;
            Ok(NodeExecution::Failed {
                step_id: failed_step.id,
                error_code: "automation/terminal_check_failed".to_string(),
                error_message: msg,
                feedback: Some(combined),
                diagnostics: vec![RedactedDiagnostic {
                    key: "exitCode".to_string(),
                    value: exit_code.to_string(),
                }],
            })
        }
    }

    async fn execute_git_check_node(
        &self,
        graph: &AutomationGraph,
        step: AutomationRunStep,
        config: &vibex_core::AutomationGitCheckConfig,
        _now_ms: i64,
    ) -> VibexResult<NodeExecution> {
        let workspace_dir = PathBuf::from(&graph.workspace_root);
        let cond = config.condition.trim().to_ascii_lowercase();

        let (passed, summary) = if let Some(expected_branch) = cond.strip_prefix("branch:") {
            let expected = expected_branch.trim();
            let out = tokio::process::Command::new("git")
                .args(["rev-parse", "--abbrev-ref", "HEAD"])
                .current_dir(&workspace_dir)
                .output()
                .await;
            match out {
                Ok(o) if o.status.success() => {
                    let actual = String::from_utf8_lossy(&o.stdout).trim().to_string();
                    let ok = actual == expected;
                    (ok, format!("Git branch: {actual} (expected: {expected})"))
                }
                Ok(o) => (
                    false,
                    format!(
                        "git rev-parse failed: {}",
                        String::from_utf8_lossy(&o.stderr).trim()
                    ),
                ),
                Err(e) => (false, format!("Failed to invoke git: {e}")),
            }
        } else {
            let mut cmd = tokio::process::Command::new("git");
            cmd.args(["status", "--porcelain"]);
            if let Some(pat) = config
                .path_pattern
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                cmd.arg("--").arg(pat);
            }
            if workspace_dir.is_dir() {
                cmd.current_dir(&workspace_dir);
            }
            match cmd.output().await {
                Ok(o) if o.status.success() => {
                    let porcelain = String::from_utf8_lossy(&o.stdout).trim().to_string();
                    let is_clean = porcelain.is_empty();
                    let ok = match cond.as_str() {
                        "" | "clean" | "working_tree_clean" => is_clean,
                        "dirty" | "has_changes" | "diff_non_empty" | "changed" => !is_clean,
                        _ => !is_clean,
                    };
                    let detail = if is_clean {
                        "Working tree is clean".to_string()
                    } else {
                        format!(
                            "Working tree changes:\n{}",
                            truncate_chars(&porcelain, MAX_STEP_OUTPUT_SUMMARY_CHARS)
                        )
                    };
                    (ok, detail)
                }
                Ok(o) => (
                    false,
                    format!(
                        "git status failed: {}",
                        String::from_utf8_lossy(&o.stderr).trim()
                    ),
                ),
                Err(e) => (false, format!("Failed to invoke git: {e}")),
            }
        };

        if passed {
            self.update_step_success(step, unix_timestamp_ms(), Some(summary.clone()))?;
            Ok(NodeExecution::Succeeded {
                output_summary: Some(summary),
            })
        } else {
            let msg = format!("Git check failed (condition: {})", config.condition);
            let failed_step = self.update_step_failure_with_output(
                step,
                unix_timestamp_ms(),
                "automation/git_check_failed",
                &msg,
                Some(summary.clone()),
                Vec::new(),
            )?;
            Ok(NodeExecution::Failed {
                step_id: failed_step.id,
                error_code: "automation/git_check_failed".to_string(),
                error_message: msg,
                feedback: Some(summary),
                diagnostics: Vec::new(),
            })
        }
    }

    fn execute_file_check_node(
        &self,
        graph: &AutomationGraph,
        step: AutomationRunStep,
        config: &vibex_core::AutomationFileCheckConfig,
        _now_ms: i64,
    ) -> VibexResult<NodeExecution> {
        let workspace_dir = PathBuf::from(&graph.workspace_root);
        let pattern = config.path_pattern.trim();
        let matched = find_matching_files(&workspace_dir, pattern);
        let cond = config.condition.trim();
        let cond_lower = cond.to_ascii_lowercase();

        let (passed, summary) = if cond_lower == "not_exists" || cond_lower == "missing" {
            let ok = matched.is_empty();
            let desc = if ok {
                format!("Verified no files match `{pattern}`")
            } else {
                format!(
                    "Unexpected files matched `{pattern}` ({} found)",
                    matched.len()
                )
            };
            (ok, desc)
        } else if cond_lower == "non_empty" {
            let non_empty: Vec<_> = matched
                .iter()
                .filter(|p| std::fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false))
                .collect();
            let ok = !non_empty.is_empty();
            let desc = format!("Non-empty files matching `{pattern}`: {}", non_empty.len());
            (ok, desc)
        } else if let Some(needle) = cond.strip_prefix("contains:") {
            let needle = needle.trim();
            let hits: Vec<_> = matched
                .iter()
                .filter(|p| {
                    std::fs::read_to_string(p)
                        .map(|text| text.contains(needle))
                        .unwrap_or(false)
                })
                .collect();
            let ok = !hits.is_empty();
            let desc = format!(
                "Files matching `{pattern}` containing `{needle}`: {}",
                hits.len()
            );
            (ok, desc)
        } else {
            // Default: exists
            let ok = !matched.is_empty();
            let sample: Vec<String> = matched
                .iter()
                .take(10)
                .map(|p| {
                    p.strip_prefix(&workspace_dir)
                        .unwrap_or(p)
                        .display()
                        .to_string()
                })
                .collect();
            let desc = if ok {
                format!(
                    "Matched {} file(s) for `{pattern}`: {}",
                    matched.len(),
                    sample.join(", ")
                )
            } else {
                format!("No files matched `{pattern}`")
            };
            (ok, desc)
        };

        if passed {
            self.update_step_success(step, unix_timestamp_ms(), Some(summary.clone()))?;
            Ok(NodeExecution::Succeeded {
                output_summary: Some(summary),
            })
        } else {
            let msg = format!("File check failed for `{pattern}` ({cond})");
            let failed_step = self.update_step_failure_with_output(
                step,
                unix_timestamp_ms(),
                "automation/file_check_failed",
                &msg,
                Some(summary.clone()),
                Vec::new(),
            )?;
            Ok(NodeExecution::Failed {
                step_id: failed_step.id,
                error_code: "automation/file_check_failed".to_string(),
                error_message: msg,
                feedback: Some(summary),
                diagnostics: Vec::new(),
            })
        }
    }

    fn seed_completed_steps_for_retry(
        &self,
        conn: &rusqlite::Connection,
        graph: &AutomationGraph,
        prev_run_id: &AutomationRunId,
        new_run_id: &AutomationRunId,
        from_node_id: Option<&AutomationNodeId>,
        now_ms: i64,
    ) -> VibexResult<()> {
        let topology = GraphTopology::build(graph)?;
        let prev_steps = AutomationGraphRepository::list_run_steps(
            conn,
            AutomationRunStepListRequest {
                run_id: Some(prev_run_id.clone()),
                node_id: None,
                status: None,
                limit: Some(200),
            },
        )?;
        let mut latest_by_node: HashMap<AutomationNodeId, AutomationRunStep> = HashMap::new();
        for step in prev_steps {
            latest_by_node.entry(step.node_id.clone()).or_insert(step);
        }

        let retry_root = from_node_id.cloned().or_else(|| {
            topology
                .ordered_node_ids
                .iter()
                .find(|nid| {
                    latest_by_node
                        .get(*nid)
                        .is_some_and(|s| s.status != AutomationRunStepStatus::Succeeded)
                })
                .cloned()
        });

        let rerun_set: HashSet<AutomationNodeId> = match retry_root {
            Some(root) => topology.reachable_forward_from(&root),
            None => HashSet::new(),
        };

        for node_id in &topology.ordered_node_ids {
            if rerun_set.contains(node_id) {
                continue;
            }
            if let Some(prev) = latest_by_node.get(node_id)
                && prev.status == AutomationRunStepStatus::Succeeded
            {
                let _ = AutomationGraphRepository::create_run_step(
                    conn,
                    AutomationRunStepCreateRequest {
                        run_id: new_run_id.clone(),
                        node_id: node_id.clone(),
                        status: AutomationRunStepStatus::Succeeded,
                        session_id: prev.session_id.clone(),
                        permission_request_id: prev.permission_request_id.clone(),
                        attempt: prev.attempt,
                        output_summary: prev.output_summary.clone(),
                        started_at_ms: prev.started_at_ms.or(Some(now_ms)),
                        ended_at_ms: prev.ended_at_ms.or(Some(now_ms)),
                        error_code: None,
                        error_message: None,
                        redacted_diagnostics: Vec::new(),
                    },
                )?;
            }
        }
        Ok(())
    }

    fn latest_agent_message_summary(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<String>> {
        let conn = self.manager.open_migrated()?;
        let page = TimelineRepository::fetch_before(&conn, session_id, None, 40)?;
        let last_text = page
            .items
            .iter()
            .rev()
            .find_map(|item| match &item.payload {
                TimelinePayload::AgentMessage(msg) if !msg.text.trim().is_empty() => {
                    Some(msg.text.trim().to_string())
                }
                _ => None,
            });
        Ok(last_text.map(|text| truncate_chars(&text, MAX_STEP_OUTPUT_SUMMARY_CHARS)))
    }

    fn reload_run(&self, run_id: &AutomationRunId) -> VibexResult<Option<AutomationRun>> {
        let conn = self.manager.open_migrated()?;
        AutomationGraphRepository::get_run(&conn, run_id)
    }

    fn all_steps_for_run(&self, run_id: &AutomationRunId) -> VibexResult<Vec<AutomationRunStep>> {
        let conn = self.manager.open_migrated()?;
        AutomationGraphRepository::list_run_steps(
            &conn,
            AutomationRunStepListRequest {
                run_id: Some(run_id.clone()),
                node_id: None,
                status: None,
                limit: Some(200),
            },
        )
    }

    fn load_executable_graph(
        &self,
        graph_id: &vibex_core::AutomationGraphId,
    ) -> VibexResult<AutomationGraph> {
        let conn = self.manager.open_migrated()?;
        let graph = AutomationGraphRepository::get(&conn, graph_id)?.ok_or_else(|| {
            VibexError::storage(
                "automation_graph_not_found",
                "automation graph was not found",
            )
            .with_diagnostic("automationGraphId", graph_id.as_str())
        })?;
        match graph.status {
            AutomationGraphStatus::Active => Ok(graph),
            AutomationGraphStatus::Paused => Err(VibexError::conflict(
                "automation_graph_paused",
                "paused automation graph cannot be started",
            )),
            AutomationGraphStatus::Deleted => Err(VibexError::conflict(
                "automation_graph_deleted",
                "deleted automation graph cannot be started",
            )),
        }
    }

    fn create_running_step(
        &self,
        run: &AutomationRun,
        node: &AutomationNode,
        attempt: u32,
        now_ms: i64,
    ) -> VibexResult<AutomationRunStep> {
        let conn = self.manager.open_migrated()?;
        AutomationGraphRepository::create_run_step(
            &conn,
            AutomationRunStepCreateRequest {
                run_id: run.id.clone(),
                node_id: node.id.clone(),
                status: AutomationRunStepStatus::Running,
                session_id: None,
                permission_request_id: None,
                attempt: attempt.max(1),
                output_summary: None,
                started_at_ms: Some(now_ms),
                ended_at_ms: None,
                error_code: None,
                error_message: None,
                redacted_diagnostics: Vec::new(),
            },
        )
    }

    fn waiting_steps_for_run(
        &self,
        run_id: &vibex_core::AutomationRunId,
    ) -> VibexResult<Vec<AutomationRunStep>> {
        let conn = self.manager.open_migrated()?;
        AutomationGraphRepository::list_run_steps(
            &conn,
            AutomationRunStepListRequest {
                run_id: Some(run_id.clone()),
                node_id: None,
                status: Some(AutomationRunStepStatus::WaitingForApproval),
                limit: Some(100),
            },
        )
    }

    fn update_step_session(
        &self,
        step: AutomationRunStep,
        session_id: Option<vibex_core::VibexSessionId>,
    ) -> VibexResult<AutomationRunStep> {
        let conn = self.manager.open_migrated()?;
        AutomationGraphRepository::update_run_step(
            &conn,
            AutomationRunStepUpdateRequest {
                id: step.id,
                status: None,
                session_id,
                clear_session_id: false,
                permission_request_id: None,
                clear_permission_request_id: false,
                attempt: None,
                output_summary: None,
                clear_output_summary: false,
                started_at_ms: None,
                clear_started_at_ms: false,
                ended_at_ms: None,
                clear_ended_at_ms: false,
                error_code: None,
                clear_error_code: false,
                error_message: None,
                clear_error_message: false,
                redacted_diagnostics: None,
            },
        )
    }

    fn update_run_session(
        &self,
        run: AutomationRun,
        session_id: Option<vibex_core::VibexSessionId>,
    ) -> VibexResult<AutomationRun> {
        let conn = self.manager.open_migrated()?;
        AutomationGraphRepository::update_run(
            &conn,
            AutomationRunUpdateRequest {
                id: run.id,
                status: None,
                scheduled_task_id: None,
                clear_scheduled_task_id: false,
                session_id,
                clear_session_id: false,
                started_at_ms: None,
                clear_started_at_ms: false,
                ended_at_ms: None,
                clear_ended_at_ms: false,
                error_code: None,
                clear_error_code: false,
                error_message: None,
                clear_error_message: false,
                redacted_diagnostics: None,
            },
        )
    }

    fn update_step_success(
        &self,
        step: AutomationRunStep,
        now_ms: i64,
        output_summary: Option<String>,
    ) -> VibexResult<AutomationRunStep> {
        let conn = self.manager.open_migrated()?;
        AutomationGraphRepository::update_run_step(
            &conn,
            AutomationRunStepUpdateRequest {
                id: step.id,
                status: Some(AutomationRunStepStatus::Succeeded),
                session_id: step.session_id,
                clear_session_id: false,
                permission_request_id: step.permission_request_id,
                clear_permission_request_id: false,
                attempt: None,
                output_summary,
                clear_output_summary: false,
                started_at_ms: None,
                clear_started_at_ms: false,
                ended_at_ms: Some(now_ms),
                clear_ended_at_ms: false,
                error_code: None,
                clear_error_code: true,
                error_message: None,
                clear_error_message: true,
                redacted_diagnostics: Some(Vec::new()),
            },
        )
    }

    fn update_step_waiting(
        &self,
        step: AutomationRunStep,
        permission_request_id: Option<vibex_core::RequestId>,
        now_ms: i64,
    ) -> VibexResult<AutomationRunStep> {
        let conn = self.manager.open_migrated()?;
        AutomationGraphRepository::update_run_step(
            &conn,
            AutomationRunStepUpdateRequest {
                id: step.id,
                status: Some(AutomationRunStepStatus::WaitingForApproval),
                session_id: step.session_id,
                clear_session_id: false,
                permission_request_id,
                clear_permission_request_id: false,
                attempt: None,
                output_summary: None,
                clear_output_summary: false,
                started_at_ms: None,
                clear_started_at_ms: false,
                ended_at_ms: Some(now_ms),
                clear_ended_at_ms: false,
                error_code: Some("automation/permission_required".to_string()),
                clear_error_code: false,
                error_message: Some("automation graph step requires approval".to_string()),
                clear_error_message: false,
                redacted_diagnostics: Some(Vec::new()),
            },
        )
    }

    fn update_run_waiting(&self, run: AutomationRun, _now_ms: i64) -> VibexResult<AutomationRun> {
        let conn = self.manager.open_migrated()?;
        AutomationGraphRepository::update_run(
            &conn,
            AutomationRunUpdateRequest {
                id: run.id,
                status: Some(AutomationRunStatus::WaitingForApproval),
                scheduled_task_id: None,
                clear_scheduled_task_id: false,
                session_id: run.session_id,
                clear_session_id: false,
                started_at_ms: None,
                clear_started_at_ms: false,
                ended_at_ms: None,
                clear_ended_at_ms: false,
                error_code: Some("automation/permission_required".to_string()),
                clear_error_code: false,
                error_message: Some("automation graph run requires approval".to_string()),
                clear_error_message: false,
                redacted_diagnostics: Some(Vec::new()),
            },
        )
    }

    fn update_step_from_error(
        &self,
        step: AutomationRunStep,
        now_ms: i64,
        err: &VibexError,
    ) -> VibexResult<AutomationRunStep> {
        self.update_step_failure(
            step,
            now_ms,
            &err.code,
            &err.message,
            redacted_diagnostics_from_error(err),
        )
    }

    fn update_step_failure(
        &self,
        step: AutomationRunStep,
        now_ms: i64,
        error_code: &str,
        error_message: &str,
        diagnostics: Vec<RedactedDiagnostic>,
    ) -> VibexResult<AutomationRunStep> {
        self.update_step_failure_with_output(
            step,
            now_ms,
            error_code,
            error_message,
            None,
            diagnostics,
        )
    }

    fn update_step_failure_with_output(
        &self,
        step: AutomationRunStep,
        now_ms: i64,
        error_code: &str,
        error_message: &str,
        output_summary: Option<String>,
        diagnostics: Vec<RedactedDiagnostic>,
    ) -> VibexResult<AutomationRunStep> {
        let conn = self.manager.open_migrated()?;
        AutomationGraphRepository::update_run_step(
            &conn,
            AutomationRunStepUpdateRequest {
                id: step.id,
                status: Some(AutomationRunStepStatus::Failed),
                session_id: step.session_id,
                clear_session_id: false,
                permission_request_id: step.permission_request_id,
                clear_permission_request_id: false,
                attempt: None,
                output_summary,
                clear_output_summary: false,
                started_at_ms: None,
                clear_started_at_ms: false,
                ended_at_ms: Some(now_ms),
                clear_ended_at_ms: false,
                error_code: Some(error_code.to_string()),
                clear_error_code: false,
                error_message: Some(error_message.to_string()),
                clear_error_message: false,
                redacted_diagnostics: Some(diagnostics),
            },
        )
    }

    fn update_run_failure(
        &self,
        run: AutomationRun,
        now_ms: i64,
        error_code: &str,
        error_message: &str,
        diagnostics: Vec<RedactedDiagnostic>,
    ) -> VibexResult<AutomationRun> {
        let conn = self.manager.open_migrated()?;
        AutomationGraphRepository::update_run(
            &conn,
            AutomationRunUpdateRequest {
                id: run.id,
                status: Some(AutomationRunStatus::Failed),
                scheduled_task_id: None,
                clear_scheduled_task_id: false,
                session_id: run.session_id,
                clear_session_id: false,
                started_at_ms: None,
                clear_started_at_ms: false,
                ended_at_ms: Some(now_ms),
                clear_ended_at_ms: false,
                error_code: Some(error_code.to_string()),
                clear_error_code: false,
                error_message: Some(error_message.to_string()),
                clear_error_message: false,
                redacted_diagnostics: Some(diagnostics),
            },
        )
    }
}

type WaveNodeFuture<'a> =
    Pin<Box<dyn Future<Output = VibexResult<(AutomationNodeId, NodeExecution)>> + Send + 'a>>;

pub enum ResumePreparation {
    Finished(AutomationRun),
    Ready {
        graph: Box<AutomationGraph>,
        run: AutomationRun,
        initial_loopbacks: Vec<(AutomationNodeId, String)>,
    },
}

struct StepExecutionContext {
    attempt: u32,
    run_input: Option<String>,
    upstream_outputs: Vec<(String, String)>,
    retry_feedback: Option<String>,
    has_review_loopback: bool,
}

#[allow(clippy::large_enum_variant)]
enum NodeExecution {
    Succeeded {
        output_summary: Option<String>,
    },
    Waiting,
    Failed {
        step_id: AutomationRunStepId,
        error_code: String,
        error_message: String,
        feedback: Option<String>,
        diagnostics: Vec<RedactedDiagnostic>,
    },
}

/// Deterministic forward/loopback graph partitioner that matches the flowchart
/// layout engine while supporting retry cycles and parallel DAG waves.
struct GraphTopology {
    ordered_node_ids: Vec<AutomationNodeId>,
    forward_preds: HashMap<AutomationNodeId, Vec<AutomationNodeId>>,
    forward_succs: HashMap<AutomationNodeId, Vec<AutomationNodeId>>,
    forward_failure_preds: HashMap<AutomationNodeId, Vec<AutomationNodeId>>,
    forward_failure_targets: HashMap<AutomationNodeId, Vec<AutomationNodeId>>,
    loopback_edges: HashMap<AutomationNodeId, AutomationEdge>,
}

impl GraphTopology {
    fn build(graph: &AutomationGraph) -> VibexResult<Self> {
        let mut ordered_nodes: Vec<&AutomationNode> = graph.nodes.iter().collect();
        ordered_nodes.sort_by(|a, b| {
            let pos_key = |node: &AutomationNode| match &node.position {
                Some(pos) => (0u8, pos.y, pos.x),
                None => (1u8, i32::MAX, i32::MAX),
            };
            pos_key(a)
                .cmp(&pos_key(b))
                .then_with(|| a.created_at_ms.cmp(&b.created_at_ms))
                .then_with(|| a.id.as_str().cmp(b.id.as_str()))
        });

        let node_count = ordered_nodes.len();
        let node_index: HashMap<&str, usize> = ordered_nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.as_str(), i))
            .collect();

        let mut non_failure_edges: Vec<(usize, usize, &AutomationEdge)> = Vec::new();
        let mut failure_edges: Vec<(usize, usize, &AutomationEdge)> = Vec::new();

        for edge in &graph.edges {
            let Some(&src_idx) = node_index.get(edge.source_node_id.as_str()) else {
                return Err(VibexError::validation(
                    "automation_graph_edge_endpoint_missing",
                    "automation graph edge references a missing node",
                ));
            };
            let Some(&dst_idx) = node_index.get(edge.target_node_id.as_str()) else {
                return Err(VibexError::validation(
                    "automation_graph_edge_endpoint_missing",
                    "automation graph edge references a missing node",
                ));
            };
            if edge.condition.kind == AutomationEdgeConditionKind::OnFailure {
                failure_edges.push((src_idx, dst_idx, edge));
            } else {
                non_failure_edges.push((src_idx, dst_idx, edge));
            }
        }

        // Classify any cycle back-edge among non-failure edges via deterministic DFS.
        let mut non_fail_in_deg = vec![0usize; node_count];
        let mut non_fail_adj: Vec<Vec<(usize, &AutomationEdge)>> = vec![Vec::new(); node_count];
        for &(u, v, edge) in &non_failure_edges {
            non_fail_adj[u].push((v, edge));
            non_fail_in_deg[v] += 1;
        }

        let mut state = vec![0u8; node_count];
        let mut forward_edges: Vec<(usize, usize, &AutomationEdge)> = Vec::new();
        let mut back_edges: Vec<&AutomationEdge> = Vec::new();

        fn dfs<'a>(
            u: usize,
            adj: &[Vec<(usize, &'a AutomationEdge)>],
            state: &mut [u8],
            forward: &mut Vec<(usize, usize, &'a AutomationEdge)>,
            back: &mut Vec<&'a AutomationEdge>,
        ) {
            state[u] = 1;
            for &(v, edge) in &adj[u] {
                if u == v || state[v] == 1 {
                    back.push(edge);
                } else {
                    forward.push((u, v, edge));
                    if state[v] == 0 {
                        dfs(v, adj, state, forward, back);
                    }
                }
            }
            state[u] = 2;
        }

        for root in 0..node_count {
            if non_fail_in_deg[root] == 0 && state[root] == 0 {
                dfs(
                    root,
                    &non_fail_adj,
                    &mut state,
                    &mut forward_edges,
                    &mut back_edges,
                );
            }
        }
        for idx in 0..node_count {
            if state[idx] == 0 {
                dfs(
                    idx,
                    &non_fail_adj,
                    &mut state,
                    &mut forward_edges,
                    &mut back_edges,
                );
            }
        }

        // Compute topological layers on forward edges.
        let mut in_deg = vec![0usize; node_count];
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); node_count];
        for &(u, v, _) in &forward_edges {
            adj[u].push(v);
            in_deg[v] += 1;
        }
        let mut queue: VecDeque<usize> = in_deg
            .iter()
            .enumerate()
            .filter_map(|(i, &d)| (d == 0).then_some(i))
            .collect();
        let mut layers = vec![0usize; node_count];
        let mut topo_indices = Vec::with_capacity(node_count);
        while let Some(u) = queue.pop_front() {
            topo_indices.push(u);
            for &v in &adj[u] {
                layers[v] = layers[v].max(layers[u] + 1);
                in_deg[v] = in_deg[v].saturating_sub(1);
                if in_deg[v] == 0 {
                    queue.push_back(v);
                }
            }
        }
        for idx in 0..node_count {
            if !topo_indices.contains(&idx) {
                topo_indices.push(idx);
            }
        }

        let ordered_node_ids: Vec<AutomationNodeId> = topo_indices
            .iter()
            .map(|&idx| ordered_nodes[idx].id.clone())
            .collect();

        let mut forward_preds: HashMap<AutomationNodeId, Vec<AutomationNodeId>> = HashMap::new();
        let mut forward_succs: HashMap<AutomationNodeId, Vec<AutomationNodeId>> = HashMap::new();
        for &(u, v, _) in &forward_edges {
            let src = ordered_nodes[u].id.clone();
            let dst = ordered_nodes[v].id.clone();
            forward_preds
                .entry(dst.clone())
                .or_default()
                .push(src.clone());
            forward_succs.entry(src).or_default().push(dst);
        }

        let mut forward_failure_preds: HashMap<AutomationNodeId, Vec<AutomationNodeId>> =
            HashMap::new();
        let mut forward_failure_targets: HashMap<AutomationNodeId, Vec<AutomationNodeId>> =
            HashMap::new();
        let mut loopback_edges: HashMap<AutomationNodeId, AutomationEdge> = HashMap::new();

        for (u, v, edge) in failure_edges {
            if layers[v] <= layers[u] {
                loopback_edges
                    .entry(edge.source_node_id.clone())
                    .or_insert_with(|| edge.clone());
            } else {
                forward_failure_preds
                    .entry(edge.target_node_id.clone())
                    .or_default()
                    .push(edge.source_node_id.clone());
                forward_failure_targets
                    .entry(edge.source_node_id.clone())
                    .or_default()
                    .push(edge.target_node_id.clone());
            }
        }
        for edge in back_edges {
            loopback_edges
                .entry(edge.source_node_id.clone())
                .or_insert_with(|| edge.clone());
        }

        Ok(Self {
            ordered_node_ids,
            forward_preds,
            forward_succs,
            forward_failure_preds,
            forward_failure_targets,
            loopback_edges,
        })
    }

    fn forward_predecessors(&self, node_id: &AutomationNodeId) -> &[AutomationNodeId] {
        self.forward_preds
            .get(node_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn forward_failure_predecessors(&self, node_id: &AutomationNodeId) -> &[AutomationNodeId] {
        self.forward_failure_preds
            .get(node_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn forward_failure_targets(&self, node_id: &AutomationNodeId) -> &[AutomationNodeId] {
        self.forward_failure_targets
            .get(node_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn loopback_edge_from(&self, node_id: &AutomationNodeId) -> Option<&AutomationEdge> {
        self.loopback_edges.get(node_id)
    }

    fn reachable_forward_from(&self, start: &AutomationNodeId) -> HashSet<AutomationNodeId> {
        let mut visited = HashSet::new();
        let mut q = VecDeque::new();
        visited.insert(start.clone());
        q.push_back(start.clone());
        while let Some(u) = q.pop_front() {
            if let Some(succs) = self.forward_succs.get(&u) {
                for v in succs {
                    if visited.insert(v.clone()) {
                        q.push_back(v.clone());
                    }
                }
            }
        }
        visited
    }

    /// Computes all nodes along forward paths from `target` through `source`
    /// (inclusive) that must be reset when looping back from `source` to `target`.
    fn nodes_between(
        &self,
        target: &AutomationNodeId,
        source: &AutomationNodeId,
    ) -> HashSet<AutomationNodeId> {
        let from_target = self.reachable_forward_from(target);
        // Walk backwards from source via forward_preds.
        let mut to_source = HashSet::new();
        let mut q = VecDeque::new();
        to_source.insert(source.clone());
        q.push_back(source.clone());
        while let Some(u) = q.pop_front() {
            if let Some(preds) = self.forward_preds.get(&u) {
                for p in preds {
                    if to_source.insert(p.clone()) {
                        q.push_back(p.clone());
                    }
                }
            }
        }
        let mut between: HashSet<AutomationNodeId> =
            from_target.intersection(&to_source).cloned().collect();
        between.insert(target.clone());
        between.insert(source.clone());
        between
    }
}

fn validate_graph_for_runtime(graph: &AutomationGraph) -> VibexResult<()> {
    if graph.nodes.is_empty() {
        return Err(VibexError::validation(
            "automation_graph_empty",
            "automation graph has no executable nodes",
        ));
    }
    let _ = GraphTopology::build(graph)?;
    Ok(())
}

async fn join_all_futures<'a, T>(
    mut futs: Vec<Pin<Box<dyn Future<Output = T> + Send + 'a>>>,
) -> Vec<T> {
    if futs.len() == 1 {
        let single = futs.remove(0).await;
        return vec![single];
    }
    let mut results: Vec<Option<T>> = (0..futs.len()).map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut all_done = true;
        for (idx, fut) in futs.iter_mut().enumerate() {
            if results[idx].is_none() {
                match fut.as_mut().poll(cx) {
                    Poll::Ready(val) => results[idx] = Some(val),
                    Poll::Pending => all_done = false,
                }
            }
        }
        if all_done {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    results
        .into_iter()
        .map(|slot| slot.expect("every wave future completes before poll_fn resolves"))
        .collect()
}

fn build_agent_step_prompt(template: &str, ctx: &StepExecutionContext) -> String {
    let task_text = ctx.run_input.as_deref().map(str::trim).unwrap_or("");
    let prev_summary = ctx
        .upstream_outputs
        .iter()
        .map(|(title, out)| {
            format!(
                "- {title}:\n{}",
                truncate_chars(out.trim(), MAX_HANDOFF_SNIPPET_CHARS)
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let feedback_text = ctx.retry_feedback.as_deref().map(str::trim).unwrap_or("");

    let has_task_placeholder = template.contains("{{task}}") || template.contains("{{input}}");
    let has_prev_placeholder = template.contains("{{prev_output}}");
    let has_feedback_placeholder = template.contains("{{feedback}}");

    let mut body = template
        .replace("{{task}}", task_text)
        .replace("{{input}}", task_text)
        .replace("{{prev_output}}", &prev_summary)
        .replace("{{feedback}}", feedback_text);

    let mut sections: Vec<String> = Vec::new();
    if !task_text.is_empty() && !has_task_placeholder {
        sections.push(format!("[Workflow Task]\n{task_text}"));
    }
    if !prev_summary.is_empty() && !has_prev_placeholder {
        sections.push(format!("[Upstream Step Outputs]\n{prev_summary}"));
    }
    if !feedback_text.is_empty() && !has_feedback_placeholder {
        sections.push(format!(
            "[Retry Feedback (Attempt #{})]\n{feedback_text}",
            ctx.attempt
        ));
    }
    if !body.trim().is_empty() {
        sections.push(body.trim().to_string());
    }
    if ctx.has_review_loopback {
        sections.push(
            "[Workflow Review Gate]\nIf blocking issues require changes before proceeding, include a line starting with \"VERDICT: CHANGES_NEEDED\" followed by concise actionable feedback. Otherwise include \"VERDICT: APPROVED\"."
                .to_string(),
        );
    }

    body = sections.join("\n\n");
    body
}

fn indicates_review_changes_needed(text: &str) -> bool {
    let upper = text.to_ascii_uppercase();
    upper.contains("VERDICT: CHANGES_NEEDED")
        || upper.contains("VERDICT:CHANGES_NEEDED")
        || upper.contains("[CHANGES_NEEDED]")
        || upper.contains("[WORKFLOW_RETRY]")
}

fn evaluate_terminal_condition(condition: &str, exit_code: i32, combined_output: &str) -> bool {
    let trimmed = condition.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.is_empty() || lower == "exit_code == 0" || lower == "success" {
        exit_code == 0
    } else if lower == "captured_failure" || lower == "exit_code != 0" || lower == "failure" {
        exit_code != 0
    } else if let Some(needle) = trimmed.strip_prefix("contains:") {
        combined_output.contains(needle.trim())
    } else {
        exit_code == 0
    }
}

fn format_command_output(exit_code: i32, stdout: &str, stderr: &str) -> String {
    let mut parts = vec![format!("exit_code={exit_code}")];
    let out_trim = stdout.trim();
    let err_trim = stderr.trim();
    if !out_trim.is_empty() {
        parts.push(format!("stdout:\n{}", tail_chars(out_trim, 1_500)));
    }
    if !err_trim.is_empty() {
        parts.push(format!("stderr:\n{}", tail_chars(err_trim, 1_500)));
    }
    truncate_chars(&parts.join("\n"), MAX_STEP_OUTPUT_SUMMARY_CHARS)
}

fn find_matching_files(root: &Path, pattern: &str) -> Vec<PathBuf> {
    if pattern.is_empty() {
        return Vec::new();
    }
    // Direct relative or absolute file path check first.
    let direct = if Path::new(pattern).is_absolute() {
        PathBuf::from(pattern)
    } else {
        root.join(pattern)
    };
    if direct.exists() {
        return vec![direct];
    }

    if !root.is_dir() {
        return Vec::new();
    }

    // Simple bounded directory walk supporting `*` wildcards (e.g. `*.rs`, `src/*.ts`).
    let mut matches = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if depth > 6 || visited > 2_000 || matches.len() >= 100 {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            let path = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str == ".git" || name_str == "target" || name_str == "node_modules" {
                continue;
            }
            if path.is_dir() {
                stack.push((path, depth + 1));
            } else {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                if wildcard_match(pattern, &rel) || wildcard_match(pattern, &name_str) {
                    matches.push(path);
                }
            }
        }
    }
    matches
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let txt: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while t < txt.len() {
        if p < pat.len() && (pat[p] == '?' || pat[p] == txt[t]) {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star_idx = Some(p);
            match_idx = t;
            p += 1;
        } else if let Some(s) = star_idx {
            p = s + 1;
            match_idx += 1;
            t = match_idx;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}

fn redacted_diagnostics_from_error(err: &VibexError) -> Vec<RedactedDiagnostic> {
    let mut diagnostics = vec![RedactedDiagnostic {
        key: "errorCategory".to_string(),
        value: format!("{:?}", err.category),
    }];
    diagnostics.extend(err.diagnostics.clone());
    diagnostics
}

fn truncate_diagnostic(value: &str) -> String {
    const MAX_CHARS: usize = 240;
    value.chars().take(MAX_CHARS).collect()
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}

fn tail_chars(value: &str, max_chars: usize) -> String {
    let count = value.chars().count();
    if count <= max_chars {
        value.to_string()
    } else {
        let skip = count - max_chars;
        format!("…{}", value.chars().skip(skip).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use vibex_core::{
        AutomationAgentPromptConfig, AutomationApprovalGateConfig, AutomationEdgeCondition,
        AutomationEdgeCreateRequest, AutomationFileCheckConfig, AutomationGraphCreateRequest,
        AutomationGraphId, AutomationGraphTrigger, AutomationNodeConfig,
        AutomationNodeCreateRequest, AutomationNodeId, AutomationNodeKind, AutomationRunTrigger,
        AutomationTerminalCheckConfig, PermissionActionDetail, PermissionMode,
        PermissionResolution, PermissionResponseKind, PermissionRiskCategory, ProviderKind,
        ResolvePermissionRequest, WorkspaceMode,
    };

    use super::*;

    struct TestAgentProvider {
        review_calls: AtomicUsize,
        captured_prompts: std::sync::Mutex<Vec<String>>,
    }

    impl TestAgentProvider {
        fn new() -> Self {
            Self {
                review_calls: AtomicUsize::new(0),
                captured_prompts: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn prompts(&self) -> Vec<String> {
            self.captured_prompts.lock().unwrap().clone()
        }
    }

    fn test_capabilities() -> vibex_core::ProviderCapabilities {
        vibex_core::ProviderCapabilities {
            kind: ProviderKind::Acp,
            version: vibex_core::ProviderVersionInfo {
                provider_version: Some("test".to_string()),
                adapter_version: env!("CARGO_PKG_VERSION").to_string(),
                capability_source: "test_provider".to_string(),
            },
            streaming: true,
            session_persistence: true,
            session_listing: true,
            dynamic_modes: false,
            model_list: false,
            mcp_servers: false,
            slash_commands: false,
            skills: false,
            reasoning_stream: false,
            plan: false,
            tool_invocations: false,
            permission_requests: true,
            elicitation: false,
            image_input: false,
            file_attachments: false,
            fork_rollback: false,
            interrupt: false,
            terminal_tools: false,
            terminal_auth: false,
            terminal_activity_hooks: false,
            goal: vibex_core::GoalCapability::unsupported(),
        }
    }

    #[async_trait::async_trait]
    impl crate::adapter::AgentProvider for TestAgentProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> vibex_core::ProviderCapabilities {
            test_capabilities()
        }

        async fn create_session(
            &self,
            request: crate::adapter::ProviderCreateRequest,
        ) -> VibexResult<crate::adapter::ProviderSessionHandle> {
            Ok(crate::adapter::ProviderSessionHandle {
                binding: test_binding(request.session_id, request.provider_profile_id),
                capabilities: self.capabilities(),
            })
        }

        async fn resume_session(
            &self,
            binding: vibex_core::ProviderBinding,
        ) -> VibexResult<crate::adapter::ProviderSessionHandle> {
            Ok(crate::adapter::ProviderSessionHandle {
                binding,
                capabilities: self.capabilities(),
            })
        }

        async fn prepare_turn_execution(
            &self,
            _handle: &crate::adapter::ProviderSessionHandle,
            request: &crate::adapter::ProviderTurnRequest,
        ) -> VibexResult<Option<crate::adapter::ProviderTurnExecutionIdentity>> {
            Ok(request.execution_identity.clone())
        }

        async fn send_turn(
            &self,
            _handle: crate::adapter::ProviderSessionHandle,
            request: crate::adapter::ProviderTurnRequest,
        ) -> VibexResult<crate::adapter::ProviderTurnResult> {
            self.captured_prompts
                .lock()
                .unwrap()
                .push(request.text.clone());

            if request.text.to_ascii_lowercase().contains("please error") {
                return Err(VibexError::provider(
                    "test_provider_error",
                    "test provider was asked to fail",
                ));
            }

            if request
                .text
                .to_ascii_lowercase()
                .contains("request permission")
            {
                return Ok(crate::adapter::ProviderTurnResult {
                    stop_reason: None,
                    events: vec![crate::adapter::ProviderEvent {
                        source: vibex_core::TimelineSource::Provider,
                        payload: vibex_core::TimelinePayload::PermissionRequest(
                            PermissionRequest {
                                id: vibex_core::RequestId::new(),
                                session_id: request.session_id,
                                project_id: None,
                                workspace_id: None,
                                provider_request_id: Some("test-permission".to_string()),
                                risk_category: PermissionRiskCategory::Command,
                                title: "Run test command".to_string(),
                                details: vec![PermissionActionDetail {
                                    label: "command".to_string(),
                                    value: "echo test-permission".to_string(),
                                }],
                                allowed_responses: vec![
                                    PermissionResponseKind::Approve,
                                    PermissionResponseKind::Deny,
                                ],
                                response_options: Vec::new(),
                                status: vibex_core::PermissionRequestStatus::Pending,
                                requested_at_ms: unix_timestamp_ms(),
                                expires_at_ms: None,
                            },
                        ),
                        provider_correlation_id: Some("test-permission".to_string()),
                        redaction_state: vibex_core::TimelineRedactionState::None,
                        session_title: None,
                    }],
                    binding_update: None,
                    completed: false,
                });
            }

            if request.text.contains("REVIEW_ONCE_THEN_APPROVE") {
                let n = self.review_calls.fetch_add(1, Ordering::SeqCst);
                let reply = if n == 0 {
                    "VERDICT: CHANGES_NEEDED\nAdd null guard on token parser."
                } else {
                    "VERDICT: APPROVED\nLooks clean now."
                };
                return Ok(crate::adapter::ProviderTurnResult {
                    stop_reason: None,
                    events: vec![crate::adapter::ProviderEvent::agent(
                        vibex_core::TimelinePayload::AgentMessage(
                            vibex_core::AgentMessagePayload {
                                text: reply.to_string(),
                                is_final: true,
                            },
                        ),
                    )],
                    binding_update: None,
                    completed: true,
                });
            }

            Ok(crate::adapter::ProviderTurnResult {
                stop_reason: None,
                events: vec![crate::adapter::ProviderEvent::agent(
                    vibex_core::TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                        text: format!("Completed: {}", request.text.lines().last().unwrap_or("")),
                        is_final: true,
                    }),
                )],
                binding_update: None,
                completed: true,
            })
        }

        async fn resolve_permission(
            &self,
            _request: crate::adapter::ProviderPermissionResolution,
        ) -> VibexResult<()> {
            Ok(())
        }
    }

    fn test_binding(
        session_id: vibex_core::VibexSessionId,
        provider_profile_id: vibex_core::ProviderProfileId,
    ) -> vibex_core::ProviderBinding {
        let now = unix_timestamp_ms();
        vibex_core::ProviderBinding {
            session_id,
            provider_kind: ProviderKind::Acp,
            auth_source: vibex_core::RuntimeAuthSource::provider_profile(provider_profile_id),
            auth_source_revision: 1,
            native: vibex_core::ProviderNativeBinding {
                native_session_id: Some(format!("test-session-{now}")),
                native_thread_id: None,
                native_resume_token: None,
                session_config_state: None,
                redacted_metadata: Vec::new(),
            },
            created_at_ms: now,
            updated_at_ms: now,
        }
    }

    #[tokio::test]
    async fn automation_runner_completes_test_agent_prompt() {
        let db_path = temp_db_path("automation-success");
        let (manager, _provider) = test_manager(&db_path);
        let graph = create_agent_graph(&manager, "hello automation", Vec::new());

        let run = AutomationGraphRunner::new(&manager)
            .start_graph(start_request(graph.id.clone()))
            .await
            .unwrap();

        assert_eq!(run.status, AutomationRunStatus::Succeeded);
        let steps = run_steps(&manager, &run.id);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].status, AutomationRunStepStatus::Succeeded);
        assert!(steps[0].session_id.is_some());
        assert!(steps[0].output_summary.is_some());

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn automation_runner_records_terminal_prompt_failure() {
        let db_path = temp_db_path("automation-error");
        let (manager, _provider) = test_manager(&db_path);
        let graph = create_agent_graph(&manager, "please error", Vec::new());

        let run = AutomationGraphRunner::new(&manager)
            .start_graph(start_request(graph.id.clone()))
            .await
            .unwrap();

        assert_eq!(run.status, AutomationRunStatus::Failed);
        assert_eq!(run.error_code.as_deref(), Some("test_provider_error"));
        assert!(
            run.redacted_diagnostics
                .iter()
                .all(|entry| !entry.value.contains("please error"))
        );

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn automation_runner_waits_for_permission_and_resumes_after_approval() {
        let db_path = temp_db_path("automation-permission");
        let (manager, _provider) = test_manager(&db_path);
        let graph = create_agent_graph(&manager, "please request permission", Vec::new());
        let runner = AutomationGraphRunner::new(&manager);

        let waiting = runner
            .start_graph(start_request(graph.id.clone()))
            .await
            .unwrap();
        assert_eq!(waiting.status, AutomationRunStatus::WaitingForApproval);
        let waiting_step = run_steps(&manager, &waiting.id).remove(0);
        assert_eq!(
            waiting_step.status,
            AutomationRunStepStatus::WaitingForApproval
        );
        let permission_request_id = waiting_step.permission_request_id.clone().unwrap();
        let session_id = waiting_step.session_id.clone().unwrap();

        manager
            .resolve_permission(ResolvePermissionRequest {
                session_id: session_id.clone(),
                request_id: permission_request_id.clone(),
                resolution: PermissionResolution {
                    request_id: permission_request_id,
                    session_id,
                    response: PermissionResponseKind::Approve,
                    responder_device_id: None,
                    provider_resolution_id: None,
                    note: None,
                    resolved_at_ms: unix_timestamp_ms(),
                    responder: None,
                },
            })
            .await
            .unwrap();

        let resumed = runner
            .resume_run(AutomationRunResumeRequest {
                run_id: waiting.id,
                note: Some("Proceed".to_string()),
                now_ms: None,
            })
            .await
            .unwrap();
        assert_eq!(resumed.status, AutomationRunStatus::Succeeded);

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn automation_approval_gate_resumes_or_fails_from_permission_resolution() {
        let db_path = temp_db_path("automation-approval");
        let (manager, _provider) = test_manager(&db_path);
        let graph = create_approval_graph(&manager);
        let runner = AutomationGraphRunner::new(&manager);

        let waiting = runner
            .start_graph(start_request(graph.id.clone()))
            .await
            .unwrap();
        assert_eq!(waiting.status, AutomationRunStatus::WaitingForApproval);
        let waiting_step = run_steps(&manager, &waiting.id).remove(0);
        let permission_request_id = waiting_step.permission_request_id.clone().unwrap();
        let session_id = waiting_step.session_id.clone().unwrap();

        manager
            .resolve_permission(ResolvePermissionRequest {
                session_id: session_id.clone(),
                request_id: permission_request_id.clone(),
                resolution: PermissionResolution {
                    request_id: permission_request_id,
                    session_id,
                    response: PermissionResponseKind::Approve,
                    responder_device_id: None,
                    provider_resolution_id: None,
                    note: None,
                    resolved_at_ms: unix_timestamp_ms(),
                    responder: None,
                },
            })
            .await
            .unwrap();

        let resumed = runner
            .resume_run(AutomationRunResumeRequest {
                run_id: waiting.id,
                note: None,
                now_ms: None,
            })
            .await
            .unwrap();
        assert_eq!(resumed.status, AutomationRunStatus::Succeeded);

        let denied_graph = create_approval_graph(&manager);
        let denied_waiting = runner
            .start_graph(start_request(denied_graph.id.clone()))
            .await
            .unwrap();
        let denied_step = run_steps(&manager, &denied_waiting.id).remove(0);
        let denied_permission_id = denied_step.permission_request_id.clone().unwrap();
        let denied_session_id = denied_step.session_id.clone().unwrap();
        manager
            .resolve_permission(ResolvePermissionRequest {
                session_id: denied_session_id.clone(),
                request_id: denied_permission_id.clone(),
                resolution: PermissionResolution {
                    request_id: denied_permission_id,
                    session_id: denied_session_id,
                    response: PermissionResponseKind::Deny,
                    responder_device_id: None,
                    provider_resolution_id: None,
                    note: None,
                    resolved_at_ms: unix_timestamp_ms(),
                    responder: None,
                },
            })
            .await
            .unwrap();
        let denied = runner
            .resume_run(AutomationRunResumeRequest {
                run_id: denied_waiting.id,
                note: None,
                now_ms: None,
            })
            .await
            .unwrap();
        assert_eq!(denied.status, AutomationRunStatus::Failed);
        assert_eq!(
            denied.error_code.as_deref(),
            Some("automation/permission_denied")
        );

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn automation_runner_executes_file_and_terminal_checks_and_recovers_stale_run() {
        let db_path = temp_db_path("automation-checks");
        let (manager, _provider) = test_manager(&db_path);
        let workdir = tempfile::tempdir_in(test_temp_dir()).unwrap();
        std::fs::write(workdir.path().join("demo.rs"), "fn main() {}\n").unwrap();

        let n_file = AutomationNodeId::new();
        let n_term = AutomationNodeId::new();
        let graph = create_graph_in(
            &manager,
            workdir.path().to_string_lossy().to_string(),
            vec![
                AutomationNodeCreateRequest {
                    id: Some(n_file.clone()),
                    kind: AutomationNodeKind::FileCheck,
                    title: "Check rs file".to_string(),
                    config: AutomationNodeConfig::FileCheck(AutomationFileCheckConfig {
                        path_pattern: "*.rs".to_string(),
                        condition: "exists".to_string(),
                    }),
                    position: None,
                },
                AutomationNodeCreateRequest {
                    id: Some(n_term.clone()),
                    kind: AutomationNodeKind::TerminalCheck,
                    title: "Echo check".to_string(),
                    config: AutomationNodeConfig::TerminalCheck(AutomationTerminalCheckConfig {
                        command_preview: "echo workflow-ok".to_string(),
                        condition: "contains:workflow-ok".to_string(),
                    }),
                    position: None,
                },
            ],
            vec![AutomationEdgeCreateRequest {
                source_node_id: n_file,
                target_node_id: n_term,
                condition: AutomationEdgeCondition {
                    kind: AutomationEdgeConditionKind::OnSuccess,
                    expression: None,
                    max_retries: None,
                },
            }],
        );
        let runner = AutomationGraphRunner::new(&manager).with_stale_after_ms(10);

        let completed = runner
            .start_graph(start_request(graph.id.clone()))
            .await
            .unwrap();
        assert_eq!(completed.status, AutomationRunStatus::Succeeded);
        let steps = run_steps(&manager, &completed.id);
        assert_eq!(steps.len(), 2);
        assert!(
            steps
                .iter()
                .all(|s| s.status == AutomationRunStepStatus::Succeeded)
        );

        let conn = manager.open_migrated().unwrap();
        let stale = AutomationGraphRepository::create_run(
            &conn,
            AutomationRunCreateRequest {
                graph_id: graph.id,
                status: AutomationRunStatus::Running,
                trigger: AutomationRunTrigger::Manual,
                scheduled_task_id: None,
                session_id: None,
                input: None,
                started_at_ms: Some(1),
                ended_at_ms: None,
                error_code: None,
                error_message: None,
                redacted_diagnostics: Vec::new(),
            },
        )
        .unwrap();
        drop(conn);

        let recovered = runner.recover_stale_runs(stale.updated_at_ms + 20).unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].status, AutomationRunStatus::Failed);
        assert_eq!(
            recovered[0].error_code.as_deref(),
            Some("automation/recovered_stale_run")
        );

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn automation_runner_loops_back_with_review_feedback_and_passes_task_input() {
        let db_path = temp_db_path("automation-loopback");
        let (manager, provider) = test_manager(&db_path);

        let n_build = AutomationNodeId::new();
        let n_review = AutomationNodeId::new();
        let graph = create_graph(
            &manager,
            vec![
                AutomationNodeCreateRequest {
                    id: Some(n_build.clone()),
                    kind: AutomationNodeKind::AgentPrompt,
                    title: "Build".to_string(),
                    config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                        prompt_template: "Implement the requested task cleanly.".to_string(),
                        provider_kind: Some(ProviderKind::Codex),
                        provider_profile_id: None,
                        runtime_selection: None,
                        safety: Some(AgentSessionSafety {
                            permission_mode: PermissionMode::BypassAll,
                            ask_on_risk: false,
                            bypass_all_permissions: true,
                        }),
                        workspace_root: None,
                        workspace_mode: None,
                    }),
                    position: None,
                },
                AutomationNodeCreateRequest {
                    id: Some(n_review.clone()),
                    kind: AutomationNodeKind::AgentPrompt,
                    title: "Review".to_string(),
                    config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                        prompt_template: "REVIEW_ONCE_THEN_APPROVE".to_string(),
                        provider_kind: Some(ProviderKind::Codex),
                        provider_profile_id: None,
                        runtime_selection: None,
                        safety: None,
                        workspace_root: None,
                        workspace_mode: None,
                    }),
                    position: None,
                },
            ],
            vec![
                AutomationEdgeCreateRequest {
                    source_node_id: n_build.clone(),
                    target_node_id: n_review.clone(),
                    condition: AutomationEdgeCondition {
                        kind: AutomationEdgeConditionKind::OnSuccess,
                        expression: None,
                        max_retries: None,
                    },
                },
                AutomationEdgeCreateRequest {
                    source_node_id: n_review.clone(),
                    target_node_id: n_build.clone(),
                    condition: AutomationEdgeCondition {
                        kind: AutomationEdgeConditionKind::OnFailure,
                        expression: Some("Changes needed · up to 3".to_string()),
                        max_retries: Some(3),
                    },
                },
            ],
        );

        let mut req = start_request(graph.id.clone());
        req.input = Some("Add OAuth PKCE validation".to_string());
        let run = AutomationGraphRunner::new(&manager)
            .start_graph(req)
            .await
            .unwrap();

        assert_eq!(run.status, AutomationRunStatus::Succeeded);
        assert_eq!(run.input.as_deref(), Some("Add OAuth PKCE validation"));

        let prompts = provider.prompts();
        assert_eq!(prompts.len(), 4); // build#1, review#1 (changes needed), build#2, review#2 (approved)
        assert!(prompts[0].contains("Add OAuth PKCE validation"));
        assert!(prompts[2].contains("Add null guard on token parser"));

        // Verify user-configured YOLO / BypassAll posture was preserved on the Build sessions
        // while the Review node (with safety unset) remained clamped to default WorkspaceWrite.
        // `run_steps` returns newest `(attempt, created_at_ms)` first, so filter by `node_id`.
        let steps = run_steps(&manager, &run.id);
        let build_steps: Vec<_> = steps
            .iter()
            .filter(|s| s.node_id == n_build && s.session_id.is_some())
            .collect();
        assert_eq!(build_steps.len(), 2);
        for build_step in build_steps {
            let session = manager
                .get_session(build_step.session_id.as_ref().unwrap())
                .await
                .unwrap();
            assert!(session.safety.bypass_all_permissions);
            assert_eq!(session.safety.permission_mode, PermissionMode::BypassAll);
        }

        let review_step = steps
            .iter()
            .find(|s| s.node_id == n_review && s.attempt == 2 && s.session_id.is_some())
            .unwrap();
        let review_session = manager
            .get_session(review_step.session_id.as_ref().unwrap())
            .await
            .unwrap();
        assert!(!review_session.safety.bypass_all_permissions);
        assert_eq!(
            review_session.safety.permission_mode,
            PermissionMode::WorkspaceWrite
        );

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn automation_runner_executes_parallel_wave_and_retries_from_failed_step() {
        let db_path = temp_db_path("automation-parallel-retry");
        let (manager, provider) = test_manager(&db_path);

        let n_plan = AutomationNodeId::new();
        let n_sec = AutomationNodeId::new();
        let n_perf = AutomationNodeId::new();
        let n_synth = AutomationNodeId::new();

        let graph = create_graph(
            &manager,
            vec![
                AutomationNodeCreateRequest {
                    id: Some(n_plan.clone()),
                    kind: AutomationNodeKind::AgentPrompt,
                    title: "Plan".to_string(),
                    config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                        prompt_template: "Draft plan".to_string(),
                        provider_kind: Some(ProviderKind::Codex),
                        provider_profile_id: None,
                        runtime_selection: None,
                        safety: None,
                        workspace_root: None,
                        workspace_mode: None,
                    }),
                    position: None,
                },
                AutomationNodeCreateRequest {
                    id: Some(n_sec.clone()),
                    kind: AutomationNodeKind::AgentPrompt,
                    title: "Security Review".to_string(),
                    config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                        prompt_template: "Audit security".to_string(),
                        provider_kind: Some(ProviderKind::Codex),
                        provider_profile_id: None,
                        runtime_selection: None,
                        safety: None,
                        workspace_root: None,
                        workspace_mode: None,
                    }),
                    position: None,
                },
                AutomationNodeCreateRequest {
                    id: Some(n_perf.clone()),
                    kind: AutomationNodeKind::AgentPrompt,
                    title: "Perf Review".to_string(),
                    config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                        prompt_template: "Audit performance".to_string(),
                        provider_kind: Some(ProviderKind::Codex),
                        provider_profile_id: None,
                        runtime_selection: None,
                        safety: None,
                        workspace_root: None,
                        workspace_mode: None,
                    }),
                    position: None,
                },
                AutomationNodeCreateRequest {
                    id: Some(n_synth.clone()),
                    kind: AutomationNodeKind::AgentPrompt,
                    title: "Synthesize".to_string(),
                    config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                        prompt_template: "Combine reviews".to_string(),
                        provider_kind: Some(ProviderKind::Codex),
                        provider_profile_id: None,
                        runtime_selection: None,
                        safety: None,
                        workspace_root: None,
                        workspace_mode: None,
                    }),
                    position: None,
                },
            ],
            vec![
                AutomationEdgeCreateRequest {
                    source_node_id: n_plan.clone(),
                    target_node_id: n_sec.clone(),
                    condition: AutomationEdgeCondition {
                        kind: AutomationEdgeConditionKind::OnSuccess,
                        expression: None,
                        max_retries: None,
                    },
                },
                AutomationEdgeCreateRequest {
                    source_node_id: n_plan,
                    target_node_id: n_perf.clone(),
                    condition: AutomationEdgeCondition {
                        kind: AutomationEdgeConditionKind::OnSuccess,
                        expression: None,
                        max_retries: None,
                    },
                },
                AutomationEdgeCreateRequest {
                    source_node_id: n_sec,
                    target_node_id: n_synth.clone(),
                    condition: AutomationEdgeCondition {
                        kind: AutomationEdgeConditionKind::OnSuccess,
                        expression: None,
                        max_retries: None,
                    },
                },
                AutomationEdgeCreateRequest {
                    source_node_id: n_perf,
                    target_node_id: n_synth.clone(),
                    condition: AutomationEdgeCondition {
                        kind: AutomationEdgeConditionKind::OnSuccess,
                        expression: None,
                        max_retries: None,
                    },
                },
            ],
        );

        let runner = AutomationGraphRunner::new(&manager);
        let run = runner
            .start_graph(start_request(graph.id.clone()))
            .await
            .unwrap();
        assert_eq!(run.status, AutomationRunStatus::Succeeded);
        let steps = run_steps(&manager, &run.id);
        assert_eq!(steps.len(), 4);
        assert!(
            steps
                .iter()
                .all(|s| s.status == AutomationRunStepStatus::Succeeded)
        );

        // Retry specifically from Synthesize: upstream Plan / Security / Perf should be reused without re-running.
        let before_retry = provider.prompts().len();
        let retry_run = runner
            .start_graph(AutomationRunStartRequest {
                graph_id: graph.id,
                trigger: AutomationRunTrigger::Manual,
                scheduled_task_id: None,
                input: None,
                retry_from_run_id: Some(run.id),
                from_node_id: Some(n_synth),
                now_ms: None,
            })
            .await
            .unwrap();
        assert_eq!(retry_run.status, AutomationRunStatus::Succeeded);
        assert_eq!(provider.prompts().len(), before_retry + 1);

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn automation_finds_waiting_run_for_permission_and_loops_on_denial() {
        let db_path = temp_db_path("automation-approval-loop");
        let (manager, provider) = test_manager(&db_path);

        let n_draft = AutomationNodeId::new();
        let n_gate = AutomationNodeId::new();
        let graph = create_graph(
            &manager,
            vec![
                AutomationNodeCreateRequest {
                    id: Some(n_draft.clone()),
                    kind: AutomationNodeKind::AgentPrompt,
                    title: "Draft".to_string(),
                    config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                        prompt_template: "Prepare release notes".to_string(),
                        provider_kind: Some(ProviderKind::Codex),
                        provider_profile_id: None,
                        runtime_selection: None,
                        safety: None,
                        workspace_root: None,
                        workspace_mode: None,
                    }),
                    position: None,
                },
                AutomationNodeCreateRequest {
                    id: Some(n_gate.clone()),
                    kind: AutomationNodeKind::ApprovalGate,
                    title: "Human Signoff".to_string(),
                    config: AutomationNodeConfig::ApprovalGate(AutomationApprovalGateConfig {
                        title: "Approve release notes".to_string(),
                        details: "Check changelog before shipping.".to_string(),
                        risk_category: PermissionRiskCategory::Command,
                        allowed_responses: vec![
                            PermissionResponseKind::Approve,
                            PermissionResponseKind::Deny,
                        ],
                    }),
                    position: None,
                },
            ],
            vec![
                AutomationEdgeCreateRequest {
                    source_node_id: n_draft.clone(),
                    target_node_id: n_gate.clone(),
                    condition: AutomationEdgeCondition {
                        kind: AutomationEdgeConditionKind::OnSuccess,
                        expression: None,
                        max_retries: None,
                    },
                },
                AutomationEdgeCreateRequest {
                    source_node_id: n_gate,
                    target_node_id: n_draft,
                    condition: AutomationEdgeCondition {
                        kind: AutomationEdgeConditionKind::OnFailure,
                        expression: Some("Changes needed · up to 2".to_string()),
                        max_retries: Some(2),
                    },
                },
            ],
        );

        let runner = AutomationGraphRunner::new(&manager);
        let waiting = runner
            .start_graph(start_request(graph.id.clone()))
            .await
            .unwrap();
        assert_eq!(waiting.status, AutomationRunStatus::WaitingForApproval);
        let waiting_step = run_steps(&manager, &waiting.id)
            .into_iter()
            .find(|s| s.status == AutomationRunStepStatus::WaitingForApproval)
            .unwrap();
        let perm_id = waiting_step.permission_request_id.clone().unwrap();
        let sess_id = waiting_step.session_id.clone().unwrap();

        assert_eq!(
            runner.find_waiting_run_for_permission(&perm_id).unwrap(),
            Some(waiting.id.clone())
        );

        // Deny with revision feedback -> should loop back to Draft and pause at gate again.
        manager
            .resolve_permission(ResolvePermissionRequest {
                session_id: sess_id.clone(),
                request_id: perm_id.clone(),
                resolution: PermissionResolution {
                    request_id: perm_id,
                    session_id: sess_id,
                    response: PermissionResponseKind::Deny,
                    responder_device_id: None,
                    provider_resolution_id: None,
                    note: Some("Add migration section".to_string()),
                    resolved_at_ms: unix_timestamp_ms(),
                    responder: None,
                },
            })
            .await
            .unwrap();

        let looped = runner
            .resume_run(AutomationRunResumeRequest {
                run_id: waiting.id.clone(),
                note: Some("Add migration section".to_string()),
                now_ms: None,
            })
            .await
            .unwrap();
        assert_eq!(looped.status, AutomationRunStatus::WaitingForApproval);
        assert!(
            provider
                .prompts()
                .iter()
                .any(|p| p.contains("Add migration section"))
        );

        cleanup_db(db_path);
    }

    fn test_manager(
        path: &std::path::Path,
    ) -> (
        crate::test_support::TestRuntimeHarness,
        Arc<TestAgentProvider>,
    ) {
        let provider = Arc::new(TestAgentProvider::new());
        let harness = crate::test_support::TestRuntimeHarness::new(
            path,
            vibex_core::AgentId::parse("codex").unwrap(),
            provider.clone(),
        );
        (harness, provider)
    }

    fn create_agent_graph(
        manager: &AgentManager,
        prompt: &str,
        edges: Vec<AutomationEdgeCreateRequest>,
    ) -> AutomationGraph {
        let node_id = AutomationNodeId::new();
        let work_dir = test_temp_dir()
            .join("vibex-automation-test")
            .to_string_lossy()
            .to_string();
        create_graph(
            manager,
            vec![AutomationNodeCreateRequest {
                id: Some(node_id),
                kind: AutomationNodeKind::AgentPrompt,
                title: "Prompt".to_string(),
                config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                    prompt_template: prompt.to_string(),
                    provider_kind: Some(ProviderKind::Codex),
                    provider_profile_id: None,
                    runtime_selection: None,
                    safety: Some(AgentSessionSafety {
                        permission_mode: PermissionMode::WorkspaceWrite,
                        ask_on_risk: true,
                        bypass_all_permissions: false,
                    }),
                    workspace_root: Some(work_dir),
                    workspace_mode: Some(WorkspaceMode::CurrentCheckout),
                }),
                position: None,
            }],
            edges,
        )
    }

    fn create_approval_graph(manager: &AgentManager) -> AutomationGraph {
        create_graph(
            manager,
            vec![AutomationNodeCreateRequest {
                id: Some(AutomationNodeId::new()),
                kind: AutomationNodeKind::ApprovalGate,
                title: "Approval".to_string(),
                config: AutomationNodeConfig::ApprovalGate(AutomationApprovalGateConfig {
                    title: "Approve automation".to_string(),
                    details: "Continue the deterministic automation test.".to_string(),
                    risk_category: PermissionRiskCategory::Command,
                    allowed_responses: vec![
                        PermissionResponseKind::Approve,
                        PermissionResponseKind::Deny,
                    ],
                }),
                position: None,
            }],
            Vec::new(),
        )
    }

    fn create_graph(
        manager: &AgentManager,
        nodes: Vec<AutomationNodeCreateRequest>,
        edges: Vec<AutomationEdgeCreateRequest>,
    ) -> AutomationGraph {
        let work_dir = test_temp_dir()
            .join("vibex-automation-test")
            .to_string_lossy()
            .to_string();
        create_graph_in(manager, work_dir, nodes, edges)
    }

    fn create_graph_in(
        manager: &AgentManager,
        workspace_root: String,
        nodes: Vec<AutomationNodeCreateRequest>,
        edges: Vec<AutomationEdgeCreateRequest>,
    ) -> AutomationGraph {
        let mut conn = manager.open_migrated().unwrap();
        AutomationGraphRepository::create(
            &mut conn,
            AutomationGraphCreateRequest {
                title: "Automation test".to_string(),
                description: None,
                project_id: None,
                workspace_id: None,
                workspace_root,
                workspace_mode: WorkspaceMode::CurrentCheckout,
                provider_kind: Some(ProviderKind::Codex),
                provider_profile_id: None,
                trigger: AutomationGraphTrigger::Manual,
                nodes,
                edges,
            },
        )
        .unwrap()
    }

    fn start_request(graph_id: AutomationGraphId) -> AutomationRunStartRequest {
        AutomationRunStartRequest {
            graph_id,
            trigger: AutomationRunTrigger::Manual,
            scheduled_task_id: None,
            input: None,
            retry_from_run_id: None,
            from_node_id: None,
            now_ms: None,
        }
    }

    fn run_steps(
        manager: &AgentManager,
        run_id: &vibex_core::AutomationRunId,
    ) -> Vec<AutomationRunStep> {
        let conn = manager.open_migrated().unwrap();
        AutomationGraphRepository::list_run_steps(
            &conn,
            AutomationRunStepListRequest {
                run_id: Some(run_id.clone()),
                node_id: None,
                status: None,
                limit: Some(100),
            },
        )
        .unwrap()
    }

    #[derive(Debug)]
    struct TempDbPath {
        path: std::path::PathBuf,
    }

    impl std::ops::Deref for TempDbPath {
        type Target = std::path::Path;

        fn deref(&self) -> &Self::Target {
            &self.path
        }
    }

    impl AsRef<std::path::Path> for TempDbPath {
        fn as_ref(&self) -> &std::path::Path {
            &self.path
        }
    }

    impl From<&TempDbPath> for std::path::PathBuf {
        fn from(value: &TempDbPath) -> Self {
            value.path.clone()
        }
    }

    impl Drop for TempDbPath {
        fn drop(&mut self) {
            cleanup_db_files(&self.path);
        }
    }

    fn non_empty_env_path(value: std::ffi::OsString) -> Option<std::path::PathBuf> {
        if value.is_empty() {
            return None;
        }
        if let Some(text) = value.to_str()
            && text.trim().is_empty()
        {
            return None;
        }
        Some(std::path::PathBuf::from(value))
    }

    fn resolve_test_temp_dir(
        tmpdir_env: Option<std::ffi::OsString>,
        home_dir: Option<std::path::PathBuf>,
        fallback: std::path::PathBuf,
    ) -> std::path::PathBuf {
        if let Some(dir) = tmpdir_env.and_then(non_empty_env_path) {
            return dir;
        }
        if let Some(home_tmp) = home_dir
            .filter(|path| !path.as_os_str().is_empty())
            .map(|home| home.join("tmp"))
            .filter(|path| path.is_dir())
        {
            return home_tmp;
        }
        fallback
    }

    fn test_temp_dir() -> std::path::PathBuf {
        let dir = resolve_test_temp_dir(
            std::env::var_os("TMPDIR"),
            dirs::home_dir(),
            std::env::temp_dir(),
        );
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    fn cleanup_db_files(path: &std::path::Path) {
        let _ = std::fs::remove_file(path);
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut sidecar = path.as_os_str().to_os_string();
            sidecar.push(suffix);
            let _ = std::fs::remove_file(std::path::PathBuf::from(sidecar));
        }
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    fn temp_db_path(label: &str) -> TempDbPath {
        use std::sync::atomic::{AtomicU64, Ordering};

        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = test_temp_dir().join(format!(
            "vibex-{label}-{}-{seq}-{}.db",
            std::process::id(),
            vibex_core::RequestId::new().as_str()
        ));
        TempDbPath { path }
    }

    fn cleanup_db(path: impl AsRef<std::path::Path>) {
        cleanup_db_files(path.as_ref());
    }

    #[test]
    fn temp_db_path_cleans_db_wal_shm_on_drop_and_avoids_collisions() {
        let first = temp_db_path("collision-check");
        let second = temp_db_path("collision-check");
        assert_ne!(first.as_ref(), second.as_ref());

        let db_path: std::path::PathBuf;
        let wal_path: std::path::PathBuf;
        let shm_path: std::path::PathBuf;
        {
            let temp = temp_db_path("drop-check");
            db_path = temp.to_path_buf();
            let mut wal = db_path.as_os_str().to_os_string();
            wal.push("-wal");
            wal_path = std::path::PathBuf::from(wal);
            let mut shm = db_path.as_os_str().to_os_string();
            shm.push("-shm");
            shm_path = std::path::PathBuf::from(shm);
            std::fs::write(&db_path, b"db").unwrap();
            std::fs::write(&wal_path, b"wal").unwrap();
            std::fs::write(&shm_path, b"shm").unwrap();
        }
        assert!(!db_path.exists());
        assert!(!wal_path.exists());
        assert!(!shm_path.exists());

        let root = tempfile::tempdir_in(test_temp_dir()).unwrap();
        let home_tmp = root.path().join("tmp");
        std::fs::create_dir_all(&home_tmp).unwrap();
        let explicit_tmpdir = root.path().join("explicit-tmp");
        assert_eq!(
            resolve_test_temp_dir(
                Some(explicit_tmpdir.clone().into_os_string()),
                Some(root.path().to_path_buf()),
                std::path::PathBuf::from("/fallback"),
            ),
            explicit_tmpdir
        );
        assert_eq!(
            resolve_test_temp_dir(
                None,
                Some(root.path().to_path_buf()),
                std::path::PathBuf::from("/fallback"),
            ),
            home_tmp
        );
    }
}
