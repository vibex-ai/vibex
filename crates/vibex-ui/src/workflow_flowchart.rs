//! Pure heterogeneous multi-agent Workflow Flowchart layout engine, curated
//! templates, graph topology editors, JSON import/export, prompt-to-workflow
//! synthesis, and live follow-up addendum helpers.
//!
//! Operates strictly on [`vibex_core`] `AutomationGraph`, `AutomationRun`, and
//! `AutomationRunStep` DTOs with zero GPUI or runtime dependencies so desktop,
//! mobile, and TUI clients share identical topology, cycle detection, and
//! cross-agent handoff semantics.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};
use vibex_core::{
    AgentSessionSafety, AutomationAgentPromptConfig, AutomationApprovalGateConfig, AutomationEdge,
    AutomationEdgeCondition, AutomationEdgeConditionKind, AutomationEdgeCreateRequest,
    AutomationEdgeId, AutomationFileCheckConfig, AutomationGitCheckConfig, AutomationGraph,
    AutomationGraphCreateRequest, AutomationGraphTrigger, AutomationNode, AutomationNodeConfig,
    AutomationNodeCreateRequest, AutomationNodeId, AutomationNodeKind, AutomationNodePosition,
    AutomationRunStep, AutomationRunStepStatus, AutomationTerminalCheckConfig, PermissionMode,
    PermissionResponseKind, PermissionRiskCategory, ProjectId, ProviderKind, RequestId,
    VibexSessionId, WorkspaceId, WorkspaceMode,
};

/// Standard flowchart node card dimensions (logical px).
pub const FLOWCHART_NODE_WIDTH: f32 = 264.0;
pub const FLOWCHART_NODE_HEIGHT: f32 = 104.0;
pub const FLOWCHART_H_GAP: f32 = 44.0;
pub const FLOWCHART_V_GAP: f32 = 44.0;
pub const FLOWCHART_PADDING_X: f32 = 48.0;
pub const FLOWCHART_PADDING_Y: f32 = 36.0;
pub const FLOWCHART_LOOP_GUTTER_STEP: f32 = 46.0;

/// Visual lifecycle state for one flowchart step node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowNodeStatus {
    NotStarted,
    Queued,
    Running,
    WaitingForApproval,
    Succeeded,
    Failed,
    Skipped,
    Canceled,
}

impl WorkflowNodeStatus {
    pub fn from_step(step: Option<&AutomationRunStep>) -> Self {
        match step.map(|s| s.status) {
            None => Self::NotStarted,
            Some(AutomationRunStepStatus::Queued) => Self::Queued,
            Some(AutomationRunStepStatus::Running) => Self::Running,
            Some(AutomationRunStepStatus::WaitingForApproval) => Self::WaitingForApproval,
            Some(AutomationRunStepStatus::Succeeded) => Self::Succeeded,
            Some(AutomationRunStepStatus::Failed) => Self::Failed,
            Some(AutomationRunStepStatus::Skipped) => Self::Skipped,
            Some(AutomationRunStepStatus::Canceled) => Self::Canceled,
        }
    }

    pub const fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::WaitingForApproval)
    }

    pub const fn is_complete(self) -> bool {
        matches!(self, Self::Succeeded | Self::Skipped)
    }
}

/// Visual routing classification for a flowchart edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowEdgeVisualKind {
    /// Normal downstream progression between topological layers.
    Forward,
    /// Back-edge returning to an earlier stage (e.g. code review changes or failed checks).
    Loopback { max_retries: u8 },
    /// Side-branch exit edge (e.g. `OnFailure` to a non-looping terminal step).
    Branch,
}

/// Positioned node card inside a laid-out workflow flowchart canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowchartNodeLayout {
    pub node_id: AutomationNodeId,
    pub title: String,
    pub kind: AutomationNodeKind,
    pub provider_kind: Option<ProviderKind>,
    /// Canonical agent identifier (e.g. `claude`, `codex`, `gemini`, `opencode`).
    pub agent_id: Option<String>,
    /// Optional explicit model or mode summary for display on the card.
    pub model_label: Option<String>,
    /// True when the user configured full-access / YOLO permission mode on this step.
    pub is_yolo: bool,
    /// True when this step runs on a different agent than an immediate
    /// upstream `AgentPrompt` step (cross-agent review / heterogeneous handoff).
    pub cross_agent_handoff: bool,
    pub status: WorkflowNodeStatus,
    pub attempt: u32,
    pub duration_label: Option<String>,
    pub session_id: Option<VibexSessionId>,
    pub permission_request_id: Option<RequestId>,
    pub output_summary: Option<String>,
    pub column: usize,
    pub layer: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub requires_human_gate: bool,
    pub prompt_excerpt: String,
    pub error_message: Option<String>,
}

/// Positioned connector between two flowchart nodes.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowchartEdgeLayout {
    pub edge_id: AutomationEdgeId,
    pub source_id: AutomationNodeId,
    pub target_id: AutomationNodeId,
    pub kind: WorkflowEdgeVisualKind,
    pub condition_kind: AutomationEdgeConditionKind,
    pub label: Option<String>,
    pub source_x: f32,
    pub source_y: f32,
    pub target_x: f32,
    pub target_y: f32,
    /// X coordinate of the right-side return channel for [`WorkflowEdgeVisualKind::Loopback`].
    pub gutter_x: Option<f32>,
}

/// Complete deterministic 2D layout of an [`AutomationGraph`] with live run status.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowchartLayout {
    pub nodes: Vec<FlowchartNodeLayout>,
    pub edges: Vec<FlowchartEdgeLayout>,
    pub canvas_width: f32,
    pub canvas_height: f32,
    pub completed_steps: usize,
    pub total_steps: usize,
    pub active_step_id: Option<AutomationNodeId>,
    pub has_custom_positions: bool,
}

/// Curated multi-agent workflow templates ready to instantiate in one click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowTemplateKind {
    FeatureDevelopment,
    BugInvestigation,
    SecurityAudit,
}

impl WorkflowTemplateKind {
    pub const ALL: [Self; 3] = [
        Self::FeatureDevelopment,
        Self::BugInvestigation,
        Self::SecurityAudit,
    ];
}

/// Formats elapsed duration concisely for flowchart node badges (e.g. `45 s`, `3 m`, `1 h 12 m`).
pub fn format_step_duration(started_at_ms: i64, ended_at_ms: i64) -> Option<String> {
    let elapsed_ms = ended_at_ms.saturating_sub(started_at_ms);
    if elapsed_ms <= 0 {
        return None;
    }
    let total_secs = elapsed_ms / 1_000;
    if total_secs < 60 {
        return Some(format!("{} s", total_secs.max(1)));
    }
    let mins = total_secs / 60;
    if mins < 60 {
        return Some(format!("{mins} m"));
    }
    let hours = mins / 60;
    let rem_mins = mins % 60;
    if rem_mins == 0 {
        Some(format!("{hours} h"))
    } else {
        Some(format!("{hours} h {rem_mins} m"))
    }
}

/// Formats workflow progress fraction (e.g. `4/6`).
pub fn format_workflow_progress_fraction(completed: usize, total: usize) -> String {
    format!("{completed}/{total}")
}

/// Extracts the configured [`ProviderKind`] for a node, falling back to the
/// graph's default provider for `AgentPrompt` steps.
pub fn effective_node_provider(
    node: &AutomationNode,
    graph_default: Option<ProviderKind>,
) -> Option<ProviderKind> {
    match &node.config {
        AutomationNodeConfig::AgentPrompt(cfg) => {
            if let Some(sel) = &cfg.runtime_selection {
                let id = sel.agent_id.as_str().to_ascii_lowercase();
                if id.contains("claude") {
                    return Some(ProviderKind::Claude);
                }
                if id.contains("codex") {
                    return Some(ProviderKind::Codex);
                }
                return Some(ProviderKind::Acp);
            }
            cfg.provider_kind.or(graph_default)
        }
        _ => None,
    }
}

/// Extracts the canonical agent slug (e.g. `claude`, `codex`, `gemini`, `opencode`)
/// for a node, taking `runtime_selection.agent_id` before legacy `provider_kind`.
pub fn effective_node_agent_id(
    node: &AutomationNode,
    graph_default: Option<ProviderKind>,
) -> Option<String> {
    match &node.config {
        AutomationNodeConfig::AgentPrompt(cfg) => {
            if let Some(sel) = &cfg.runtime_selection {
                return Some(sel.agent_id.as_str().to_string());
            }
            match cfg.provider_kind.or(graph_default) {
                Some(ProviderKind::Claude) => Some("claude".to_string()),
                Some(ProviderKind::Codex) => Some("codex".to_string()),
                Some(ProviderKind::Acp) => Some("acp".to_string()),
                None => None,
            }
        }
        _ => None,
    }
}

/// Returns true when the step is explicitly configured with full-access / YOLO mode.
pub fn node_is_yolo(node: &AutomationNode) -> bool {
    match &node.config {
        AutomationNodeConfig::AgentPrompt(cfg) => {
            let safety_yolo = cfg.safety.as_ref().is_some_and(|s| {
                s.bypass_all_permissions || s.permission_mode == PermissionMode::BypassAll
            });
            let mode_yolo = cfg
                .runtime_selection
                .as_ref()
                .and_then(|sel| sel.mode_id.as_deref())
                .is_some_and(|m| {
                    vibex_core::is_full_access_mode(m) || vibex_core::is_auto_approval_mode(m)
                });
            safety_yolo || mode_yolo
        }
        _ => false,
    }
}

/// Concise model/mode tag for an `AgentPrompt` node card.
pub fn node_model_label(node: &AutomationNode) -> Option<String> {
    match &node.config {
        AutomationNodeConfig::AgentPrompt(cfg) => {
            let sel = cfg.runtime_selection.as_ref()?;
            let mut parts: Vec<String> = Vec::new();
            if let Some(model) = sel.model_id().filter(|m| !m.trim().is_empty()) {
                let short = model.rsplit('/').next().unwrap_or(model);
                parts.push(short.to_string());
            }
            if let Some(effort) = sel
                .reasoning_effort
                .as_deref()
                .filter(|e| !e.trim().is_empty())
            {
                parts.push(effort.to_string());
            }
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(" · "))
            }
        }
        _ => None,
    }
}

/// Short single-line summary excerpt shown inside a node card or timeline row.
pub fn node_prompt_excerpt(node: &AutomationNode) -> String {
    let raw = match &node.config {
        AutomationNodeConfig::AgentPrompt(cfg) => cfg.prompt_template.as_str(),
        AutomationNodeConfig::ApprovalGate(cfg) => cfg.details.as_str(),
        AutomationNodeConfig::FileCheck(cfg) => cfg.path_pattern.as_str(),
        AutomationNodeConfig::GitCheck(cfg) => cfg.condition.as_str(),
        AutomationNodeConfig::TerminalCheck(cfg) => cfg.command_preview.as_str(),
    };
    let line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let mut chars = line.chars();
    let truncated: String = chars.by_ref().take(72).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}

/// Computes a deterministic top-to-bottom layered DAG layout (or respects saved
/// custom positions) with cycle-safe loopback routing and cross-agent handoff
/// detection.
pub fn layout_workflow_flowchart(
    graph: &AutomationGraph,
    steps: &[AutomationRunStep],
    now_ms: i64,
) -> FlowchartLayout {
    if graph.nodes.is_empty() {
        return FlowchartLayout {
            nodes: Vec::new(),
            edges: Vec::new(),
            canvas_width: FLOWCHART_NODE_WIDTH + FLOWCHART_PADDING_X * 2.0,
            canvas_height: 220.0,
            completed_steps: 0,
            total_steps: 0,
            active_step_id: None,
            has_custom_positions: false,
        };
    }

    // Keep the newest attempt per node (list_run_steps returns newest attempt first).
    let mut step_by_node: BTreeMap<&str, &AutomationRunStep> = BTreeMap::new();
    for step in steps {
        step_by_node
            .entry(step.node_id.as_str())
            .and_modify(|existing| {
                if step.attempt > existing.attempt
                    || (step.attempt == existing.attempt
                        && step.created_at_ms > existing.created_at_ms)
                {
                    *existing = step;
                }
            })
            .or_insert(step);
    }

    // Order nodes stably before topological layering so DB ordering (such as
    // alphabetical UUID sorting) never flips forward edges into bogus loops.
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
    let node_index: BTreeMap<&str, usize> = ordered_nodes
        .iter()
        .enumerate()
        .map(|(idx, node)| (node.id.as_str(), idx))
        .collect();

    let mut non_failure_edges: Vec<(usize, usize, &AutomationEdge)> = Vec::new();
    let mut loopback_edge_ids: BTreeSet<&str> = BTreeSet::new();
    let mut incoming_agents: BTreeMap<&str, Vec<String>> = BTreeMap::new();

    for edge in &graph.edges {
        let Some(&src_idx) = node_index.get(edge.source_node_id.as_str()) else {
            continue;
        };
        let Some(&dst_idx) = node_index.get(edge.target_node_id.as_str()) else {
            continue;
        };
        if edge.condition.kind == AutomationEdgeConditionKind::OnFailure {
            loopback_edge_ids.insert(edge.id.as_str());
            continue;
        }
        if let Some(src_agent) =
            effective_node_agent_id(ordered_nodes[src_idx], graph.provider_kind)
        {
            incoming_agents
                .entry(edge.target_node_id.as_str())
                .or_default()
                .push(src_agent);
        }
        non_failure_edges.push((src_idx, dst_idx, edge));
    }

    // Detect any remaining cycle back-edges via deterministic DFS from graph roots.
    let mut non_fail_in_deg = vec![0usize; node_count];
    let mut non_fail_adj: Vec<Vec<(usize, &AutomationEdge)>> = vec![Vec::new(); node_count];
    for &(u, v, edge) in &non_failure_edges {
        non_fail_adj[u].push((v, edge));
        non_fail_in_deg[v] += 1;
    }

    let mut visit_state = vec![0u8; node_count];
    let mut forward_edges: Vec<(usize, usize, &AutomationEdge)> = Vec::new();

    fn dfs_classify<'a>(
        u: usize,
        adj: &[Vec<(usize, &'a AutomationEdge)>],
        state: &mut [u8],
        loopback: &mut BTreeSet<&'a str>,
        forward: &mut Vec<(usize, usize, &'a AutomationEdge)>,
    ) {
        state[u] = 1;
        for &(v, edge) in &adj[u] {
            if u == v || state[v] == 1 {
                loopback.insert(edge.id.as_str());
            } else {
                forward.push((u, v, edge));
                if state[v] == 0 {
                    dfs_classify(v, adj, state, loopback, forward);
                }
            }
        }
        state[u] = 2;
    }

    for root in 0..node_count {
        if non_fail_in_deg[root] == 0 && visit_state[root] == 0 {
            dfs_classify(
                root,
                &non_fail_adj,
                &mut visit_state,
                &mut loopback_edge_ids,
                &mut forward_edges,
            );
        }
    }
    for idx in 0..node_count {
        if visit_state[idx] == 0 {
            dfs_classify(
                idx,
                &non_fail_adj,
                &mut visit_state,
                &mut loopback_edge_ids,
                &mut forward_edges,
            );
        }
    }

    // Topological longest-path layer assignment over acyclic forward edges.
    let mut in_degree = vec![0usize; node_count];
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); node_count];
    for &(u, v, _) in &forward_edges {
        adj[u].push(v);
        in_degree[v] += 1;
    }

    let mut queue: VecDeque<usize> = in_degree
        .iter()
        .enumerate()
        .filter_map(|(i, &deg)| (deg == 0).then_some(i))
        .collect();
    let mut layers = vec![0usize; node_count];
    let mut visited = 0usize;
    while let Some(u) = queue.pop_front() {
        visited += 1;
        for &v in &adj[u] {
            layers[v] = layers[v].max(layers[u] + 1);
            in_degree[v] = in_degree[v].saturating_sub(1);
            if in_degree[v] == 0 {
                queue.push_back(v);
            }
        }
    }
    if visited < node_count {
        for (idx, layer) in layers.iter_mut().enumerate() {
            if in_degree[idx] > 0 {
                *layer = idx;
            }
        }
    }

    let mut layer_buckets: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (idx, &layer) in layers.iter().enumerate() {
        layer_buckets.entry(layer).or_default().push(idx);
    }
    let max_cols = layer_buckets
        .values()
        .map(Vec::len)
        .max()
        .unwrap_or(1)
        .max(1);
    let max_layer = layer_buckets.keys().copied().max().unwrap_or(0);

    let grid_width = (max_cols as f32) * FLOWCHART_NODE_WIDTH
        + (max_cols.saturating_sub(1) as f32) * FLOWCHART_H_GAP;

    let has_custom_positions = ordered_nodes.iter().all(|n| n.position.is_some());

    let mut positioned_nodes = Vec::with_capacity(node_count);
    let mut node_coords: BTreeMap<&str, (f32, f32, usize)> = BTreeMap::new();
    let mut completed_steps = 0usize;
    let mut active_step_id = None;
    let mut max_right_edge = FLOWCHART_PADDING_X + grid_width;
    let mut max_bottom_edge = FLOWCHART_PADDING_Y
        + ((max_layer + 1) as f32) * FLOWCHART_NODE_HEIGHT
        + (max_layer as f32) * FLOWCHART_V_GAP;

    for (layer, indices) in &layer_buckets {
        let count_in_layer = indices.len();
        let row_width = (count_in_layer as f32) * FLOWCHART_NODE_WIDTH
            + (count_in_layer.saturating_sub(1) as f32) * FLOWCHART_H_GAP;
        let start_x = FLOWCHART_PADDING_X + (grid_width - row_width) * 0.5;
        let auto_y =
            FLOWCHART_PADDING_Y + (*layer as f32) * (FLOWCHART_NODE_HEIGHT + FLOWCHART_V_GAP);

        for (col, &idx) in indices.iter().enumerate() {
            let node = ordered_nodes[idx];
            let auto_x = start_x + (col as f32) * (FLOWCHART_NODE_WIDTH + FLOWCHART_H_GAP);
            let (x, y) = if has_custom_positions && let Some(pos) = &node.position {
                (
                    (pos.x as f32).max(FLOWCHART_PADDING_X * 0.5),
                    (pos.y as f32).max(FLOWCHART_PADDING_Y * 0.5),
                )
            } else {
                (auto_x, auto_y)
            };

            max_right_edge = max_right_edge.max(x + FLOWCHART_NODE_WIDTH);
            max_bottom_edge = max_bottom_edge.max(y + FLOWCHART_NODE_HEIGHT);
            node_coords.insert(node.id.as_str(), (x, y, *layer));

            let step = step_by_node.get(node.id.as_str()).copied();
            let status = WorkflowNodeStatus::from_step(step);
            if status.is_complete() {
                completed_steps += 1;
            }
            if active_step_id.is_none() && status.is_active() {
                active_step_id = Some(node.id.clone());
            }

            let duration_label = step.and_then(|s| {
                let start = s.started_at_ms?;
                let end = s.ended_at_ms.unwrap_or(now_ms);
                format_step_duration(start, end)
            });

            let provider_kind = effective_node_provider(node, graph.provider_kind);
            let agent_id = effective_node_agent_id(node, graph.provider_kind);
            let cross_agent_handoff = agent_id.as_deref().is_some_and(|current| {
                incoming_agents
                    .get(node.id.as_str())
                    .is_some_and(|ups| ups.iter().any(|up| !up.eq_ignore_ascii_case(current)))
            });

            positioned_nodes.push(FlowchartNodeLayout {
                node_id: node.id.clone(),
                title: node.title.clone(),
                kind: node.kind,
                provider_kind,
                agent_id,
                model_label: node_model_label(node),
                is_yolo: node_is_yolo(node),
                cross_agent_handoff,
                status,
                attempt: step.map(|s| s.attempt).unwrap_or(0),
                duration_label,
                session_id: step.and_then(|s| s.session_id.clone()),
                permission_request_id: step.and_then(|s| s.permission_request_id.clone()),
                output_summary: step.and_then(|s| s.output_summary.clone()),
                column: col,
                layer: *layer,
                x,
                y,
                width: FLOWCHART_NODE_WIDTH,
                height: FLOWCHART_NODE_HEIGHT,
                requires_human_gate: node.kind == AutomationNodeKind::ApprovalGate,
                prompt_excerpt: node_prompt_excerpt(node),
                error_message: step.and_then(|s| s.error_message.clone()),
            });
        }
    }

    let mut loopback_slot = 0usize;
    let mut positioned_edges = Vec::with_capacity(graph.edges.len());

    for edge in &graph.edges {
        let Some(&(sx, sy, s_layer)) = node_coords.get(edge.source_node_id.as_str()) else {
            continue;
        };
        let Some(&(tx, ty, t_layer)) = node_coords.get(edge.target_node_id.as_str()) else {
            continue;
        };
        let is_loopback = (loopback_edge_ids.contains(edge.id.as_str()) && t_layer <= s_layer)
            || (!loopback_edge_ids.contains(edge.id.as_str()) && t_layer <= s_layer);
        let kind = if is_loopback {
            WorkflowEdgeVisualKind::Loopback {
                max_retries: edge.condition.effective_max_retries(),
            }
        } else if edge.condition.kind == AutomationEdgeConditionKind::OnFailure {
            WorkflowEdgeVisualKind::Branch
        } else {
            WorkflowEdgeVisualKind::Forward
        };

        let label = edge
            .condition
            .expression
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| match edge.condition.kind {
                AutomationEdgeConditionKind::OnFailure if is_loopback => Some(format!(
                    "Retry · up to {}",
                    edge.condition.effective_max_retries()
                )),
                AutomationEdgeConditionKind::OnFailure => Some("On failure".to_string()),
                AutomationEdgeConditionKind::OnApproval => Some("Approved".to_string()),
                _ => None,
            });

        let (source_x, source_y, target_x, target_y, gutter_x) = if is_loopback {
            loopback_slot += 1;
            let gx = max_right_edge + (loopback_slot as f32) * FLOWCHART_LOOP_GUTTER_STEP;
            (
                sx + FLOWCHART_NODE_WIDTH,
                sy + FLOWCHART_NODE_HEIGHT * 0.5,
                tx + FLOWCHART_NODE_WIDTH,
                ty + FLOWCHART_NODE_HEIGHT * 0.5,
                Some(gx),
            )
        } else {
            (
                sx + FLOWCHART_NODE_WIDTH * 0.5,
                sy + FLOWCHART_NODE_HEIGHT,
                tx + FLOWCHART_NODE_WIDTH * 0.5,
                ty,
                None,
            )
        };

        positioned_edges.push(FlowchartEdgeLayout {
            edge_id: edge.id.clone(),
            source_id: edge.source_node_id.clone(),
            target_id: edge.target_node_id.clone(),
            kind,
            condition_kind: edge.condition.kind.clone(),
            label,
            source_x,
            source_y,
            target_x,
            target_y,
            gutter_x,
        });
    }

    let extra_gutter_width = if loopback_slot > 0 {
        (loopback_slot as f32) * FLOWCHART_LOOP_GUTTER_STEP + 156.0
    } else {
        0.0
    };
    let canvas_width = max_right_edge + FLOWCHART_PADDING_X + extra_gutter_width;
    let canvas_height = max_bottom_edge + FLOWCHART_PADDING_Y;

    FlowchartLayout {
        nodes: positioned_nodes,
        edges: positioned_edges,
        canvas_width,
        canvas_height,
        completed_steps,
        total_steps: node_count,
        active_step_id,
        has_custom_positions,
    }
}

/// Appends a user's mid-flight addendum note to the currently running step and
/// every downstream unstarted step without advancing or resetting the flow.
pub fn append_workflow_followup_note(
    graph: &AutomationGraph,
    steps: &[AutomationRunStep],
    note: &str,
) -> Vec<AutomationNodeCreateRequest> {
    let trimmed = note.trim();
    let mut step_by_node: BTreeMap<&str, &AutomationRunStep> = BTreeMap::new();
    for step in steps {
        step_by_node
            .entry(step.node_id.as_str())
            .and_modify(|existing| {
                if step.attempt > existing.attempt
                    || (step.attempt == existing.attempt
                        && step.created_at_ms > existing.created_at_ms)
                {
                    *existing = step;
                }
            })
            .or_insert(step);
    }

    graph
        .nodes
        .iter()
        .map(|node| {
            let status = WorkflowNodeStatus::from_step(step_by_node.get(node.id.as_str()).copied());
            let should_append = !trimmed.is_empty()
                && !matches!(
                    status,
                    WorkflowNodeStatus::Succeeded
                        | WorkflowNodeStatus::Skipped
                        | WorkflowNodeStatus::Canceled
                );

            let config = match &node.config {
                AutomationNodeConfig::AgentPrompt(cfg) if should_append => {
                    let mut next = cfg.clone();
                    if next.prompt_template.trim().is_empty() {
                        next.prompt_template = format!("[Task addendum]\n{trimmed}");
                    } else {
                        next.prompt_template = format!(
                            "{}\n\n[Task addendum]\n{trimmed}",
                            next.prompt_template.trim_end()
                        );
                    }
                    AutomationNodeConfig::AgentPrompt(next)
                }
                other => other.clone(),
            };

            AutomationNodeCreateRequest {
                id: Some(node.id.clone()),
                kind: node.kind,
                title: node.title.clone(),
                config,
                position: node.position.clone(),
            }
        })
        .collect()
}

/// Builds a clean blank single-step workflow ready for customization.
pub fn build_blank_workflow_request(
    title: String,
    description: Option<String>,
    workspace_root: String,
    workspace_mode: WorkspaceMode,
    project_id: Option<ProjectId>,
    workspace_id: Option<WorkspaceId>,
) -> AutomationGraphCreateRequest {
    let first_id = AutomationNodeId::new();
    let trimmed_title = title.trim();
    let final_title = if trimmed_title.is_empty() {
        "Untitled workflow".to_string()
    } else {
        trimmed_title.to_string()
    };
    AutomationGraphCreateRequest {
        title: final_title,
        description: description.filter(|d| !d.trim().is_empty()),
        project_id,
        workspace_id,
        workspace_root,
        workspace_mode,
        provider_kind: Some(ProviderKind::Claude),
        provider_profile_id: None,
        trigger: AutomationGraphTrigger::Manual,
        nodes: vec![agent_node(
            first_id,
            "Step 1",
            ProviderKind::Claude,
            "Complete the requested workflow task cleanly and summarize your changes.",
        )],
        edges: Vec::new(),
    }
}

/// Duplicates an existing workflow with fresh node IDs and preserved topology.
pub fn duplicate_workflow_request(
    source: &AutomationGraph,
    copy_title: String,
) -> AutomationGraphCreateRequest {
    let mut id_map: BTreeMap<String, AutomationNodeId> = BTreeMap::new();
    let nodes: Vec<AutomationNodeCreateRequest> = source
        .nodes
        .iter()
        .map(|node| {
            let new_id = AutomationNodeId::new();
            id_map.insert(node.id.as_str().to_string(), new_id.clone());
            AutomationNodeCreateRequest {
                id: Some(new_id),
                kind: node.kind,
                title: node.title.clone(),
                config: node.config.clone(),
                position: node.position.clone(),
            }
        })
        .collect();
    let edges: Vec<AutomationEdgeCreateRequest> = source
        .edges
        .iter()
        .filter_map(|edge| {
            let src = id_map.get(edge.source_node_id.as_str())?.clone();
            let dst = id_map.get(edge.target_node_id.as_str())?.clone();
            Some(AutomationEdgeCreateRequest {
                source_node_id: src,
                target_node_id: dst,
                condition: edge.condition.clone(),
            })
        })
        .collect();
    AutomationGraphCreateRequest {
        title: copy_title,
        description: source.description.clone(),
        project_id: source.project_id.clone(),
        workspace_id: source.workspace_id.clone(),
        workspace_root: source.workspace_root.clone(),
        workspace_mode: source.workspace_mode,
        provider_kind: source.provider_kind,
        provider_profile_id: source.provider_profile_id.clone(),
        trigger: AutomationGraphTrigger::Manual,
        nodes,
        edges,
    }
}

/// Portable JSON representation for sharing, backing up, or AI-generating workflows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowPortableSpec {
    #[serde(default = "default_portable_schema")]
    pub schema_version: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub nodes: Vec<WorkflowPortableNode>,
    #[serde(default)]
    pub edges: Vec<WorkflowPortableEdge>,
}

fn default_portable_schema() -> String {
    "vibex-workflow.v1".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowPortableNode {
    pub key: String,
    pub kind: AutomationNodeKind,
    pub title: String,
    pub config: AutomationNodeConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<AutomationNodePosition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowPortableEdge {
    pub from: String,
    pub to: String,
    pub kind: AutomationEdgeConditionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_retries: Option<u8>,
}

/// Exports a persisted workflow graph into clean, portable pretty-printed JSON.
pub fn export_workflow_json(graph: &AutomationGraph) -> Result<String, String> {
    let mut key_map: BTreeMap<String, String> = BTreeMap::new();
    let nodes: Vec<WorkflowPortableNode> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            let key = format!("step_{}", i + 1);
            key_map.insert(node.id.as_str().to_string(), key.clone());
            WorkflowPortableNode {
                key,
                kind: node.kind,
                title: node.title.clone(),
                config: node.config.clone(),
                position: node.position.clone(),
            }
        })
        .collect();
    let edges: Vec<WorkflowPortableEdge> = graph
        .edges
        .iter()
        .filter_map(|edge| {
            let from = key_map.get(edge.source_node_id.as_str())?.clone();
            let to = key_map.get(edge.target_node_id.as_str())?.clone();
            Some(WorkflowPortableEdge {
                from,
                to,
                kind: edge.condition.kind.clone(),
                expression: edge.condition.expression.clone(),
                max_retries: edge.condition.max_retries,
            })
        })
        .collect();
    let spec = WorkflowPortableSpec {
        schema_version: default_portable_schema(),
        title: graph.title.clone(),
        description: graph.description.clone(),
        nodes,
        edges,
    };
    serde_json::to_string_pretty(&spec).map_err(|e| format!("Failed to encode workflow JSON: {e}"))
}

/// Imports a portable workflow JSON payload into a creation request.
pub fn import_workflow_json(
    raw_json: &str,
    workspace_root: String,
    workspace_mode: WorkspaceMode,
    project_id: Option<ProjectId>,
    workspace_id: Option<WorkspaceId>,
) -> Result<AutomationGraphCreateRequest, String> {
    let cleaned = raw_json.trim();
    let json_body = if cleaned.starts_with("```") {
        cleaned
            .trim_start_matches("```json")
            .trim_start_matches("```")
            .trim_end_matches("```")
            .trim()
    } else {
        cleaned
    };
    let spec: WorkflowPortableSpec =
        serde_json::from_str(json_body).map_err(|e| format!("Invalid workflow JSON: {e}"))?;
    if spec.nodes.is_empty() {
        return Err("Workflow JSON must contain at least one node".to_string());
    }
    let mut id_map: BTreeMap<String, AutomationNodeId> = BTreeMap::new();
    let mut nodes = Vec::with_capacity(spec.nodes.len());
    for node in spec.nodes {
        let id = AutomationNodeId::new();
        id_map.insert(node.key.clone(), id.clone());
        nodes.push(AutomationNodeCreateRequest {
            id: Some(id),
            kind: node.kind,
            title: node.title,
            config: node.config,
            position: node.position,
        });
    }
    let mut edges = Vec::with_capacity(spec.edges.len());
    for edge in spec.edges {
        let Some(src) = id_map.get(&edge.from).cloned() else {
            return Err(format!(
                "Edge references unknown source key `{}`",
                edge.from
            ));
        };
        let Some(dst) = id_map.get(&edge.to).cloned() else {
            return Err(format!("Edge references unknown target key `{}`", edge.to));
        };
        edges.push(AutomationEdgeCreateRequest {
            source_node_id: src,
            target_node_id: dst,
            condition: AutomationEdgeCondition {
                kind: edge.kind,
                expression: edge.expression,
                max_retries: edge.max_retries,
            },
        });
    }
    Ok(AutomationGraphCreateRequest {
        title: if spec.title.trim().is_empty() {
            "Imported workflow".to_string()
        } else {
            spec.title
        },
        description: spec.description,
        project_id,
        workspace_id,
        workspace_root,
        workspace_mode,
        provider_kind: Some(ProviderKind::Claude),
        provider_profile_id: None,
        trigger: AutomationGraphTrigger::Manual,
        nodes,
        edges,
    })
}

/// Synthesizes a multi-agent workflow directly from a natural-language brief
/// (supports Chinese & English phrases for parallel branches, human approvals,
/// cross-agent reviews, terminal/git checks, and retry loops).
pub fn generate_workflow_from_brief(
    brief: &str,
    workspace_root: String,
    workspace_mode: WorkspaceMode,
    project_id: Option<ProjectId>,
    workspace_id: Option<WorkspaceId>,
) -> AutomationGraphCreateRequest {
    let trimmed = brief.trim();
    let lower = trimmed.to_ascii_lowercase();

    // If user pasted JSON directly into the generator box, import it cleanly.
    if (trimmed.starts_with('{') || trimmed.starts_with("```"))
        && let Ok(imported) = import_workflow_json(
            trimmed,
            workspace_root.clone(),
            workspace_mode,
            project_id.clone(),
            workspace_id.clone(),
        )
    {
        return imported;
    }

    let wants_parallel_review =
        lower.contains("parallel") || trimmed.contains("并行") || trimmed.contains("同时");
    let wants_human_gate = lower.contains("approv")
        || lower.contains("gate")
        || lower.contains("sign-off")
        || trimmed.contains("把关")
        || trimmed.contains("审批")
        || trimmed.contains("人工");
    let wants_security = lower.contains("security")
        || lower.contains("audit")
        || trimmed.contains("安全")
        || trimmed.contains("审计");
    let wants_test_check = lower.contains("test")
        || lower.contains("check")
        || lower.contains("verify")
        || trimmed.contains("测试")
        || trimmed.contains("校验")
        || trimmed.contains("验证");
    let wants_retry = lower.contains("retry")
        || lower.contains("loop")
        || lower.contains("review")
        || trimmed.contains("打回")
        || trimmed.contains("重试")
        || trimmed.contains("审查");
    let wants_yolo = lower.contains("yolo")
        || lower.contains("full auto")
        || trimmed.contains("全自动")
        || trimmed.contains("免审");

    let safety_override = wants_yolo.then_some(AgentSessionSafety {
        permission_mode: PermissionMode::BypassAll,
        ask_on_risk: false,
        bypass_all_permissions: true,
    });

    let title_seed: String = trimmed.chars().take(36).collect();
    let title = if title_seed.is_empty() {
        "AI generated workflow".to_string()
    } else {
        title_seed
    };

    let mut nodes: Vec<AutomationNodeCreateRequest> = Vec::new();
    let mut edges: Vec<AutomationEdgeCreateRequest> = Vec::new();

    let n_plan = AutomationNodeId::new();
    nodes.push(AutomationNodeCreateRequest {
        id: Some(n_plan.clone()),
        kind: AutomationNodeKind::AgentPrompt,
        title: "Analyze & Plan".to_string(),
        config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
            prompt_template: format!(
                "Analyze the workspace and draft a concrete plan for: {trimmed}"
            ),
            provider_kind: Some(ProviderKind::Claude),
            provider_profile_id: None,
            runtime_selection: None,
            safety: safety_override.clone(),
            workspace_root: None,
            workspace_mode: None,
        }),
        position: None,
    });

    let mut last_layer: Vec<AutomationNodeId> = vec![n_plan.clone()];

    if wants_human_gate {
        let n_gate = AutomationNodeId::new();
        nodes.push(AutomationNodeCreateRequest {
            id: Some(n_gate.clone()),
            kind: AutomationNodeKind::ApprovalGate,
            title: "Plan approval".to_string(),
            config: AutomationNodeConfig::ApprovalGate(AutomationApprovalGateConfig {
                title: "Approve execution plan".to_string(),
                details: format!("Confirm scope and plan for: {trimmed}"),
                risk_category: PermissionRiskCategory::FileWrite,
                allowed_responses: vec![
                    PermissionResponseKind::Approve,
                    PermissionResponseKind::Deny,
                ],
            }),
            position: None,
        });
        for prev in &last_layer {
            edges.push(edge_req(
                prev.clone(),
                n_gate.clone(),
                AutomationEdgeConditionKind::OnSuccess,
                None,
            ));
        }
        last_layer = vec![n_gate];
    }

    let n_impl = AutomationNodeId::new();
    nodes.push(AutomationNodeCreateRequest {
        id: Some(n_impl.clone()),
        kind: AutomationNodeKind::AgentPrompt,
        title: "Implement".to_string(),
        config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
            prompt_template: format!(
                "Implement the approved changes cleanly for: {trimmed}\nRun focused checks on modified code."
            ),
            provider_kind: Some(ProviderKind::Claude),
            provider_profile_id: None,
            runtime_selection: None,
            safety: safety_override.clone(),
            workspace_root: None,
            workspace_mode: None,
        }),
        position: None,
    });
    for prev in &last_layer {
        let cond = if wants_human_gate {
            AutomationEdgeConditionKind::OnApproval
        } else {
            AutomationEdgeConditionKind::OnSuccess
        };
        edges.push(edge_req(prev.clone(), n_impl.clone(), cond, None));
    }
    last_layer = vec![n_impl.clone()];

    if wants_parallel_review {
        let n_code_rev = AutomationNodeId::new();
        let n_sec_rev = AutomationNodeId::new();
        nodes.push(AutomationNodeCreateRequest {
            id: Some(n_code_rev.clone()),
            kind: AutomationNodeKind::AgentPrompt,
            title: "Code review".to_string(),
            config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                prompt_template:
                    "Independently review git diff for bugs, regressions, and edge cases."
                        .to_string(),
                provider_kind: Some(ProviderKind::Codex),
                provider_profile_id: None,
                runtime_selection: None,
                safety: safety_override.clone(),
                workspace_root: None,
                workspace_mode: None,
            }),
            position: None,
        });
        nodes.push(AutomationNodeCreateRequest {
            id: Some(n_sec_rev.clone()),
            kind: AutomationNodeKind::AgentPrompt,
            title: if wants_security {
                "Security review".to_string()
            } else {
                "Quality & perf review".to_string()
            },
            config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                prompt_template: if wants_security {
                    "Audit the diff for security issues, injection risks, secrets, and auth checks."
                        .to_string()
                } else {
                    "Audit the diff for performance bottlenecks, error handling, and test coverage."
                        .to_string()
                },
                provider_kind: Some(ProviderKind::Codex),
                provider_profile_id: None,
                runtime_selection: None,
                safety: safety_override.clone(),
                workspace_root: None,
                workspace_mode: None,
            }),
            position: None,
        });
        for prev in &last_layer {
            edges.push(edge_req(
                prev.clone(),
                n_code_rev.clone(),
                AutomationEdgeConditionKind::OnSuccess,
                None,
            ));
            edges.push(edge_req(
                prev.clone(),
                n_sec_rev.clone(),
                AutomationEdgeConditionKind::OnSuccess,
                None,
            ));
        }
        if wants_retry {
            edges.push(loopback_edge_req(
                n_code_rev.clone(),
                n_impl.clone(),
                Some("Changes needed · up to 3"),
                3,
            ));
            edges.push(loopback_edge_req(
                n_sec_rev.clone(),
                n_impl.clone(),
                Some("Changes needed · up to 3"),
                3,
            ));
        }
        last_layer = vec![n_code_rev, n_sec_rev];
    } else {
        let n_review = AutomationNodeId::new();
        nodes.push(AutomationNodeCreateRequest {
            id: Some(n_review.clone()),
            kind: AutomationNodeKind::AgentPrompt,
            title: if wants_security {
                "Security & code review".to_string()
            } else {
                "Cross-agent review".to_string()
            },
            config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                prompt_template:
                    "Independently audit the git diff for correctness, security, and missing tests."
                        .to_string(),
                provider_kind: Some(ProviderKind::Codex),
                provider_profile_id: None,
                runtime_selection: None,
                safety: safety_override,
                workspace_root: None,
                workspace_mode: None,
            }),
            position: None,
        });
        for prev in &last_layer {
            edges.push(edge_req(
                prev.clone(),
                n_review.clone(),
                AutomationEdgeConditionKind::OnSuccess,
                None,
            ));
        }
        if wants_retry {
            edges.push(loopback_edge_req(
                n_review.clone(),
                n_impl.clone(),
                Some("Changes needed · up to 3"),
                3,
            ));
        }
        last_layer = vec![n_review];
    }

    if wants_test_check {
        let n_verify = AutomationNodeId::new();
        nodes.push(AutomationNodeCreateRequest {
            id: Some(n_verify.clone()),
            kind: AutomationNodeKind::TerminalCheck,
            title: "Verify checks".to_string(),
            config: AutomationNodeConfig::TerminalCheck(AutomationTerminalCheckConfig {
                command_preview: "git status --short".to_string(),
                condition: "exit_code == 0".to_string(),
            }),
            position: None,
        });
        for prev in &last_layer {
            edges.push(edge_req(
                prev.clone(),
                n_verify.clone(),
                AutomationEdgeConditionKind::OnSuccess,
                None,
            ));
        }
        if wants_retry {
            edges.push(loopback_edge_req(
                n_verify,
                n_impl,
                Some("Checks failed · up to 3"),
                3,
            ));
        }
    }

    AutomationGraphCreateRequest {
        title,
        description: Some(format!("Generated from brief: {trimmed}")),
        project_id,
        workspace_id,
        workspace_root,
        workspace_mode,
        provider_kind: Some(ProviderKind::Claude),
        provider_profile_id: None,
        trigger: AutomationGraphTrigger::Manual,
        nodes,
        edges,
    }
}

/// Inserts a new step immediately after `after_node_id`, re-wiring forward
/// outgoing edges from `after_node_id` through the inserted step.
pub fn insert_step_after_node(
    graph: &AutomationGraph,
    after_node_id: &AutomationNodeId,
    new_node: AutomationNodeCreateRequest,
) -> (
    Vec<AutomationNodeCreateRequest>,
    Vec<AutomationEdgeCreateRequest>,
) {
    let new_id = new_node.id.clone().unwrap_or_default();
    let mut nodes: Vec<AutomationNodeCreateRequest> =
        graph.nodes.iter().map(node_to_create_request).collect();
    let mut inserted = new_node;
    inserted.id = Some(new_id.clone());
    nodes.push(inserted);

    let mut edges = Vec::with_capacity(graph.edges.len() + 1);
    for edge in &graph.edges {
        if &edge.source_node_id == after_node_id
            && edge.condition.kind != AutomationEdgeConditionKind::OnFailure
        {
            edges.push(AutomationEdgeCreateRequest {
                source_node_id: new_id.clone(),
                target_node_id: edge.target_node_id.clone(),
                condition: edge.condition.clone(),
            });
        } else {
            edges.push(edge_to_create_request(edge));
        }
    }
    edges.push(AutomationEdgeCreateRequest {
        source_node_id: after_node_id.clone(),
        target_node_id: new_id,
        condition: AutomationEdgeCondition {
            kind: AutomationEdgeConditionKind::OnSuccess,
            expression: None,
            max_retries: None,
        },
    });
    (nodes, edges)
}

/// Adds a parallel sibling step alongside `anchor_node_id`, sharing the same
/// incoming forward predecessors and outgoing forward successors.
pub fn add_parallel_branch_node(
    graph: &AutomationGraph,
    anchor_node_id: &AutomationNodeId,
    new_node: AutomationNodeCreateRequest,
) -> (
    Vec<AutomationNodeCreateRequest>,
    Vec<AutomationEdgeCreateRequest>,
) {
    let new_id = new_node.id.clone().unwrap_or_default();
    let mut nodes: Vec<AutomationNodeCreateRequest> =
        graph.nodes.iter().map(node_to_create_request).collect();
    let mut branch = new_node;
    branch.id = Some(new_id.clone());
    nodes.push(branch);

    let mut edges: Vec<AutomationEdgeCreateRequest> =
        graph.edges.iter().map(edge_to_create_request).collect();
    for edge in &graph.edges {
        if edge.condition.kind == AutomationEdgeConditionKind::OnFailure {
            continue;
        }
        if &edge.target_node_id == anchor_node_id {
            edges.push(AutomationEdgeCreateRequest {
                source_node_id: edge.source_node_id.clone(),
                target_node_id: new_id.clone(),
                condition: edge.condition.clone(),
            });
        }
        if &edge.source_node_id == anchor_node_id {
            edges.push(AutomationEdgeCreateRequest {
                source_node_id: new_id.clone(),
                target_node_id: edge.target_node_id.clone(),
                condition: edge.condition.clone(),
            });
        }
    }
    (nodes, edges)
}

/// Reorders `node_id` one slot earlier (`move_up = true`) or later (`move_up = false`)
/// in topological order by swapping its identity slot with its immediate neighbor.
pub fn reorder_step_with_neighbor(
    graph: &AutomationGraph,
    node_id: &AutomationNodeId,
    move_up: bool,
) -> Option<(
    Vec<AutomationNodeCreateRequest>,
    Vec<AutomationEdgeCreateRequest>,
)> {
    let layout = layout_workflow_flowchart(graph, &[], 0);
    let idx = layout.nodes.iter().position(|n| &n.node_id == node_id)?;
    let swap_idx = if move_up {
        idx.checked_sub(1)?
    } else {
        let next = idx + 1;
        if next >= layout.nodes.len() {
            return None;
        }
        next
    };
    let a = layout.nodes[idx].node_id.clone();
    let b = layout.nodes[swap_idx].node_id.clone();

    let swap_id = |id: &AutomationNodeId| -> AutomationNodeId {
        if id == &a {
            b.clone()
        } else if id == &b {
            a.clone()
        } else {
            id.clone()
        }
    };

    let nodes: Vec<AutomationNodeCreateRequest> = graph
        .nodes
        .iter()
        .map(|node| {
            let mut req = node_to_create_request(node);
            if node.id == a {
                req.position = graph
                    .nodes
                    .iter()
                    .find(|n| n.id == b)
                    .and_then(|n| n.position.clone());
            } else if node.id == b {
                req.position = graph
                    .nodes
                    .iter()
                    .find(|n| n.id == a)
                    .and_then(|n| n.position.clone());
            }
            req
        })
        .collect();
    let edges: Vec<AutomationEdgeCreateRequest> = graph
        .edges
        .iter()
        .map(|edge| AutomationEdgeCreateRequest {
            source_node_id: swap_id(&edge.source_node_id),
            target_node_id: swap_id(&edge.target_node_id),
            condition: edge.condition.clone(),
        })
        .collect();
    Some((nodes, edges))
}

/// Sets or clears the `OnFailure` loopback edge from `source_id` to any target
/// node with an explicit `max_retries` cap.
pub fn set_step_loopback_edge(
    graph: &AutomationGraph,
    source_id: &AutomationNodeId,
    target_id: Option<AutomationNodeId>,
    max_retries: u8,
) -> (
    Vec<AutomationNodeCreateRequest>,
    Vec<AutomationEdgeCreateRequest>,
) {
    let nodes: Vec<AutomationNodeCreateRequest> =
        graph.nodes.iter().map(node_to_create_request).collect();
    let mut edges: Vec<AutomationEdgeCreateRequest> = graph
        .edges
        .iter()
        .filter(|e| {
            !(&e.source_node_id == source_id
                && e.condition.kind == AutomationEdgeConditionKind::OnFailure)
        })
        .map(edge_to_create_request)
        .collect();
    if let Some(target) = target_id {
        let cap = max_retries.clamp(1, 5);
        edges.push(AutomationEdgeCreateRequest {
            source_node_id: source_id.clone(),
            target_node_id: target,
            condition: AutomationEdgeCondition {
                kind: AutomationEdgeConditionKind::OnFailure,
                expression: Some(format!("Changes needed · up to {cap}")),
                max_retries: Some(cap),
            },
        });
    }
    (nodes, edges)
}

/// Toggles a direct forward edge (`OnSuccess` / `OnApproval`) between `source_id`
/// and `target_id` so users can wire custom branches and merges.
pub fn toggle_forward_edge(
    graph: &AutomationGraph,
    source_id: &AutomationNodeId,
    target_id: &AutomationNodeId,
) -> (
    Vec<AutomationNodeCreateRequest>,
    Vec<AutomationEdgeCreateRequest>,
) {
    let nodes: Vec<AutomationNodeCreateRequest> =
        graph.nodes.iter().map(node_to_create_request).collect();
    let mut edges: Vec<AutomationEdgeCreateRequest> =
        graph.edges.iter().map(edge_to_create_request).collect();
    if source_id == target_id {
        return (nodes, edges);
    }
    if let Some(pos) = edges.iter().position(|e| {
        &e.source_node_id == source_id
            && &e.target_node_id == target_id
            && e.condition.kind != AutomationEdgeConditionKind::OnFailure
    }) {
        edges.remove(pos);
    } else {
        let is_gate = graph
            .nodes
            .iter()
            .find(|n| &n.id == source_id)
            .is_some_and(|n| n.kind == AutomationNodeKind::ApprovalGate);
        edges.push(AutomationEdgeCreateRequest {
            source_node_id: source_id.clone(),
            target_node_id: target_id.clone(),
            condition: AutomationEdgeCondition {
                kind: if is_gate {
                    AutomationEdgeConditionKind::OnApproval
                } else {
                    AutomationEdgeConditionKind::OnSuccess
                },
                expression: None,
                max_retries: None,
            },
        });
    }
    (nodes, edges)
}

/// Nudges one node's saved canvas coordinates (materializing current layout
/// coordinates for all nodes if none were saved yet).
pub fn nudge_node_position(
    graph: &AutomationGraph,
    node_id: &AutomationNodeId,
    dx: i32,
    dy: i32,
) -> (
    Vec<AutomationNodeCreateRequest>,
    Vec<AutomationEdgeCreateRequest>,
) {
    let layout = layout_workflow_flowchart(graph, &[], 0);
    let coords: BTreeMap<&str, (i32, i32)> = layout
        .nodes
        .iter()
        .map(|n| (n.node_id.as_str(), (n.x.round() as i32, n.y.round() as i32)))
        .collect();
    let nodes: Vec<AutomationNodeCreateRequest> = graph
        .nodes
        .iter()
        .map(|node| {
            let mut req = node_to_create_request(node);
            let (base_x, base_y) = coords
                .get(node.id.as_str())
                .copied()
                .unwrap_or((FLOWCHART_PADDING_X as i32, FLOWCHART_PADDING_Y as i32));
            let (nx, ny) = if &node.id == node_id {
                ((base_x + dx).max(24), (base_y + dy).max(24))
            } else {
                (base_x, base_y)
            };
            req.position = Some(AutomationNodePosition { x: nx, y: ny });
            req
        })
        .collect();
    let edges: Vec<AutomationEdgeCreateRequest> =
        graph.edges.iter().map(edge_to_create_request).collect();
    (nodes, edges)
}

/// Clears custom node positions so the flowchart snaps back to automatic DAG layout.
pub fn reset_auto_layout(
    graph: &AutomationGraph,
) -> (
    Vec<AutomationNodeCreateRequest>,
    Vec<AutomationEdgeCreateRequest>,
) {
    let nodes: Vec<AutomationNodeCreateRequest> = graph
        .nodes
        .iter()
        .map(|node| {
            let mut req = node_to_create_request(node);
            req.position = None;
            req
        })
        .collect();
    let edges: Vec<AutomationEdgeCreateRequest> =
        graph.edges.iter().map(edge_to_create_request).collect();
    (nodes, edges)
}

/// Builds a curated multi-agent workflow creation payload ready for
/// `ManagementBackend::create_automation_graph`.
pub fn build_workflow_template_request(
    kind: WorkflowTemplateKind,
    workspace_root: String,
    workspace_mode: WorkspaceMode,
    project_id: Option<ProjectId>,
    workspace_id: Option<WorkspaceId>,
) -> AutomationGraphCreateRequest {
    match kind {
        WorkflowTemplateKind::FeatureDevelopment => {
            let n_research = AutomationNodeId::new();
            let n_design = AutomationNodeId::new();
            let n_plan = AutomationNodeId::new();
            let n_build = AutomationNodeId::new();
            let n_review = AutomationNodeId::new();
            let n_ship = AutomationNodeId::new();

            AutomationGraphCreateRequest {
                title: "Feature development".to_string(),
                description: Some(
                    "Research, design, human-gated plan, Claude build, Codex cross-review with retry loop, and ship checks."
                        .to_string(),
                ),
                project_id,
                workspace_id,
                workspace_root,
                workspace_mode,
                provider_kind: Some(ProviderKind::Claude),
                provider_profile_id: None,
                trigger: AutomationGraphTrigger::Manual,
                nodes: vec![
                    agent_node(
                        n_research.clone(),
                        "Research",
                        ProviderKind::Claude,
                        "Survey the repository, locate relevant modules, constraints, and existing tests.",
                    ),
                    agent_node(
                        n_design.clone(),
                        "Design",
                        ProviderKind::Claude,
                        "Draft the technical design, edge cases, and explicit file change plan.",
                    ),
                    AutomationNodeCreateRequest {
                        id: Some(n_plan.clone()),
                        kind: AutomationNodeKind::ApprovalGate,
                        title: "Plan".to_string(),
                        config: AutomationNodeConfig::ApprovalGate(AutomationApprovalGateConfig {
                            title: "Review implementation plan".to_string(),
                            details: "Confirm the scope and architecture before code edits begin."
                                .to_string(),
                            risk_category: PermissionRiskCategory::FileWrite,
                            allowed_responses: vec![
                                PermissionResponseKind::Approve,
                                PermissionResponseKind::Deny,
                            ],
                        }),
                        position: None,
                    },
                    agent_node(
                        n_build.clone(),
                        "Build",
                        ProviderKind::Claude,
                        "Implement the approved plan cleanly and run targeted unit checks.",
                    ),
                    agent_node(
                        n_review.clone(),
                        "Code review",
                        ProviderKind::Codex,
                        "Independently audit the diff for bugs, regressions, security issues, and missing tests.",
                    ),
                    AutomationNodeCreateRequest {
                        id: Some(n_ship.clone()),
                        kind: AutomationNodeKind::TerminalCheck,
                        title: "Ship".to_string(),
                        config: AutomationNodeConfig::TerminalCheck(
                            AutomationTerminalCheckConfig {
                                command_preview: "git status --short".to_string(),
                                condition: "exit_code == 0".to_string(),
                            },
                        ),
                        position: None,
                    },
                ],
                edges: vec![
                    edge_req(n_research, n_design.clone(), AutomationEdgeConditionKind::OnSuccess, None),
                    edge_req(n_design, n_plan.clone(), AutomationEdgeConditionKind::OnSuccess, None),
                    edge_req(n_plan, n_build.clone(), AutomationEdgeConditionKind::OnApproval, None),
                    edge_req(n_build.clone(), n_review.clone(), AutomationEdgeConditionKind::OnSuccess, None),
                    loopback_edge_req(
                        n_review.clone(),
                        n_build.clone(),
                        Some("Changes needed · up to 3"),
                        3,
                    ),
                    edge_req(n_review, n_ship.clone(), AutomationEdgeConditionKind::OnSuccess, None),
                    loopback_edge_req(
                        n_ship,
                        n_build,
                        Some("Checks failed · up to 3"),
                        3,
                    ),
                ],
            }
        }
        WorkflowTemplateKind::BugInvestigation => {
            let n_repro = AutomationNodeId::new();
            let n_root = AutomationNodeId::new();
            let n_fix = AutomationNodeId::new();
            let n_verify = AutomationNodeId::new();

            AutomationGraphCreateRequest {
                title: "Bug investigation & fix".to_string(),
                description: Some(
                    "Reproduce failure, diagnose root cause on Claude, patch, and independently verify on Codex."
                        .to_string(),
                ),
                project_id,
                workspace_id,
                workspace_root,
                workspace_mode,
                provider_kind: Some(ProviderKind::Claude),
                provider_profile_id: None,
                trigger: AutomationGraphTrigger::Manual,
                nodes: vec![
                    AutomationNodeCreateRequest {
                        id: Some(n_repro.clone()),
                        kind: AutomationNodeKind::TerminalCheck,
                        title: "Reproduce".to_string(),
                        config: AutomationNodeConfig::TerminalCheck(
                            AutomationTerminalCheckConfig {
                                command_preview: "git status --short".to_string(),
                                condition: "exit_code == 0".to_string(),
                            },
                        ),
                        position: None,
                    },
                    agent_node(
                        n_root.clone(),
                        "Root cause",
                        ProviderKind::Claude,
                        "Trace the reproduction failure to its exact root cause without guessing.",
                    ),
                    agent_node(
                        n_fix.clone(),
                        "Fix & regression test",
                        ProviderKind::Claude,
                        "Apply the minimal fix and add a regression test proving the fix.",
                    ),
                    agent_node(
                        n_verify.clone(),
                        "Cross-verify",
                        ProviderKind::Codex,
                        "Review the fix and test coverage independently; flag edge cases.",
                    ),
                ],
                edges: vec![
                    edge_req(n_repro, n_root.clone(), AutomationEdgeConditionKind::Always, None),
                    edge_req(n_root, n_fix.clone(), AutomationEdgeConditionKind::OnSuccess, None),
                    edge_req(n_fix.clone(), n_verify.clone(), AutomationEdgeConditionKind::OnSuccess, None),
                    loopback_edge_req(
                        n_verify,
                        n_fix,
                        Some("Edge case found · up to 2"),
                        2,
                    ),
                ],
            }
        }
        WorkflowTemplateKind::SecurityAudit => {
            let n_diff = AutomationNodeId::new();
            let n_sec = AutomationNodeId::new();
            let n_gate = AutomationNodeId::new();

            AutomationGraphCreateRequest {
                title: "Cross-agent security audit".to_string(),
                description: Some(
                    "Threat mapping on Claude followed by independent Codex security review and human sign-off."
                        .to_string(),
                ),
                project_id,
                workspace_id,
                workspace_root,
                workspace_mode,
                provider_kind: Some(ProviderKind::Claude),
                provider_profile_id: None,
                trigger: AutomationGraphTrigger::Manual,
                nodes: vec![
                    agent_node(
                        n_diff.clone(),
                        "Diff & threat map",
                        ProviderKind::Claude,
                        "Map changed trust boundaries, auth checks, and external inputs.",
                    ),
                    agent_node(
                        n_sec.clone(),
                        "Security review",
                        ProviderKind::Codex,
                        "Audit injection vectors, secret handling, path traversal, and permission checks.",
                    ),
                    AutomationNodeCreateRequest {
                        id: Some(n_gate.clone()),
                        kind: AutomationNodeKind::ApprovalGate,
                        title: "Sign-off gate".to_string(),
                        config: AutomationNodeConfig::ApprovalGate(AutomationApprovalGateConfig {
                            title: "Approve security audit report".to_string(),
                            details: "Confirm findings and authorize merge or release.".to_string(),
                            risk_category: PermissionRiskCategory::Network,
                            allowed_responses: vec![
                                PermissionResponseKind::Approve,
                                PermissionResponseKind::Deny,
                            ],
                        }),
                        position: None,
                    },
                ],
                edges: vec![
                    edge_req(n_diff, n_sec.clone(), AutomationEdgeConditionKind::OnSuccess, None),
                    edge_req(n_sec, n_gate, AutomationEdgeConditionKind::OnSuccess, None),
                ],
            }
        }
    }
}

pub fn default_config_for_kind(
    kind: AutomationNodeKind,
    title: &str,
    provider: ProviderKind,
    body: String,
) -> AutomationNodeConfig {
    match kind {
        AutomationNodeKind::AgentPrompt => {
            AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                prompt_template: body,
                provider_kind: Some(provider),
                provider_profile_id: None,
                runtime_selection: None,
                safety: None,
                workspace_root: None,
                workspace_mode: None,
            })
        }
        AutomationNodeKind::ApprovalGate => {
            AutomationNodeConfig::ApprovalGate(AutomationApprovalGateConfig {
                title: title.to_string(),
                details: body,
                risk_category: PermissionRiskCategory::FileWrite,
                allowed_responses: vec![
                    PermissionResponseKind::Approve,
                    PermissionResponseKind::Deny,
                ],
            })
        }
        AutomationNodeKind::FileCheck => {
            AutomationNodeConfig::FileCheck(AutomationFileCheckConfig {
                path_pattern: body,
                condition: "exists".to_string(),
            })
        }
        AutomationNodeKind::GitCheck => AutomationNodeConfig::GitCheck(AutomationGitCheckConfig {
            condition: if body.trim().is_empty() {
                "has_changes".to_string()
            } else {
                body
            },
            path_pattern: None,
        }),
        AutomationNodeKind::TerminalCheck => {
            AutomationNodeConfig::TerminalCheck(AutomationTerminalCheckConfig {
                command_preview: body,
                condition: "exit_code == 0".to_string(),
            })
        }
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

fn edge_to_create_request(edge: &AutomationEdge) -> AutomationEdgeCreateRequest {
    AutomationEdgeCreateRequest {
        source_node_id: edge.source_node_id.clone(),
        target_node_id: edge.target_node_id.clone(),
        condition: edge.condition.clone(),
    }
}

fn agent_node(
    id: AutomationNodeId,
    title: &str,
    provider: ProviderKind,
    prompt: &str,
) -> AutomationNodeCreateRequest {
    AutomationNodeCreateRequest {
        id: Some(id),
        kind: AutomationNodeKind::AgentPrompt,
        title: title.to_string(),
        config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
            prompt_template: prompt.to_string(),
            provider_kind: Some(provider),
            provider_profile_id: None,
            runtime_selection: None,
            safety: None,
            workspace_root: None,
            workspace_mode: None,
        }),
        position: None,
    }
}

fn edge_req(
    source_node_id: AutomationNodeId,
    target_node_id: AutomationNodeId,
    kind: AutomationEdgeConditionKind,
    expression: Option<&str>,
) -> AutomationEdgeCreateRequest {
    AutomationEdgeCreateRequest {
        source_node_id,
        target_node_id,
        condition: AutomationEdgeCondition {
            kind,
            expression: expression.map(ToOwned::to_owned),
            max_retries: None,
        },
    }
}

fn loopback_edge_req(
    source_node_id: AutomationNodeId,
    target_node_id: AutomationNodeId,
    expression: Option<&str>,
    max_retries: u8,
) -> AutomationEdgeCreateRequest {
    AutomationEdgeCreateRequest {
        source_node_id,
        target_node_id,
        condition: AutomationEdgeCondition {
            kind: AutomationEdgeConditionKind::OnFailure,
            expression: expression.map(ToOwned::to_owned),
            max_retries: Some(max_retries),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AutomationGraphId, AutomationGraphStatus, AutomationRunId, AutomationRunStepId,
    };

    fn materialize_graph(req: AutomationGraphCreateRequest) -> AutomationGraph {
        let graph_id = AutomationGraphId::new();
        let nodes = req
            .nodes
            .into_iter()
            .map(|n| AutomationNode {
                id: n.id.unwrap_or_else(AutomationNodeId::new),
                graph_id: graph_id.clone(),
                kind: n.kind,
                title: n.title,
                config: n.config,
                position: n.position,
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            })
            .collect();
        let edges = req
            .edges
            .into_iter()
            .map(|e| AutomationEdge {
                id: AutomationEdgeId::new(),
                graph_id: graph_id.clone(),
                source_node_id: e.source_node_id,
                target_node_id: e.target_node_id,
                condition: e.condition,
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            })
            .collect();
        AutomationGraph {
            id: graph_id,
            title: req.title,
            description: req.description,
            project_id: req.project_id,
            workspace_id: req.workspace_id,
            workspace_root: req.workspace_root,
            workspace_mode: req.workspace_mode,
            provider_kind: req.provider_kind,
            provider_profile_id: req.provider_profile_id,
            trigger: req.trigger,
            status: AutomationGraphStatus::Active,
            version: 1,
            nodes,
            edges,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            deleted_at_ms: None,
        }
    }

    #[test]
    fn feature_development_template_detects_cross_agent_review_and_loopback_edges() {
        let req = build_workflow_template_request(
            WorkflowTemplateKind::FeatureDevelopment,
            "/workspace/app".to_string(),
            WorkspaceMode::CurrentCheckout,
            None,
            None,
        );
        let graph = materialize_graph(req);
        let run_id = AutomationRunId::new();
        let steps = vec![
            AutomationRunStep {
                id: AutomationRunStepId::new(),
                run_id: run_id.clone(),
                node_id: graph.nodes[0].id.clone(),
                status: AutomationRunStepStatus::Succeeded,
                session_id: None,
                permission_request_id: None,
                attempt: 1,
                output_summary: Some("Survey complete".to_string()),
                started_at_ms: Some(1_000),
                ended_at_ms: Some(181_000),
                error_code: None,
                error_message: None,
                redacted_diagnostics: Vec::new(),
                created_at_ms: 1_000,
                updated_at_ms: 181_000,
            },
            AutomationRunStep {
                id: AutomationRunStepId::new(),
                run_id,
                node_id: graph.nodes[4].id.clone(),
                status: AutomationRunStepStatus::Running,
                session_id: None,
                permission_request_id: None,
                attempt: 2,
                output_summary: None,
                started_at_ms: Some(200_000),
                ended_at_ms: None,
                error_code: None,
                error_message: None,
                redacted_diagnostics: Vec::new(),
                created_at_ms: 200_000,
                updated_at_ms: 200_000,
            },
        ];

        let layout = layout_workflow_flowchart(&graph, &steps, 320_000);
        assert_eq!(layout.total_steps, 6);
        assert_eq!(layout.completed_steps, 1);
        assert_eq!(layout.active_step_id, Some(graph.nodes[4].id.clone()));

        let review_node = layout
            .nodes
            .iter()
            .find(|n| n.title == "Code review")
            .expect("review node");
        assert!(review_node.cross_agent_handoff);
        assert_eq!(review_node.provider_kind, Some(ProviderKind::Codex));
        assert_eq!(review_node.attempt, 2);
        assert_eq!(review_node.duration_label.as_deref(), Some("2 m"));

        let loopbacks: Vec<_> = layout
            .edges
            .iter()
            .filter(|e| matches!(e.kind, WorkflowEdgeVisualKind::Loopback { .. }))
            .collect();
        assert_eq!(loopbacks.len(), 2);
        assert!(loopbacks.iter().all(|e| e.gutter_x.is_some()));
        assert_ne!(loopbacks[0].gutter_x, loopbacks[1].gutter_x);
    }

    #[test]
    fn layout_preserves_top_to_bottom_dag_order_even_when_db_shuffles_nodes() {
        let req = build_workflow_template_request(
            WorkflowTemplateKind::FeatureDevelopment,
            "/workspace/app".to_string(),
            WorkspaceMode::CurrentCheckout,
            None,
            None,
        );
        let mut graph = materialize_graph(req);
        graph.nodes.reverse();
        graph.nodes.swap(0, 3);

        let layout = layout_workflow_flowchart(&graph, &[], 5_000);
        let layer_of = |title: &str| {
            layout
                .nodes
                .iter()
                .find(|n| n.title == title)
                .expect("node exists")
                .layer
        };
        assert_eq!(layer_of("Research"), 0);
        assert_eq!(layer_of("Design"), 1);
        assert_eq!(layer_of("Plan"), 2);
        assert_eq!(layer_of("Build"), 3);
        assert_eq!(layer_of("Code review"), 4);
        assert_eq!(layer_of("Ship"), 5);

        let loopbacks: Vec<_> = layout
            .edges
            .iter()
            .filter(|e| matches!(e.kind, WorkflowEdgeVisualKind::Loopback { .. }))
            .collect();
        assert_eq!(loopbacks.len(), 2);
    }

    #[test]
    fn export_and_import_workflow_json_round_trip() {
        let req = build_workflow_template_request(
            WorkflowTemplateKind::SecurityAudit,
            "/workspace/app".to_string(),
            WorkspaceMode::CurrentCheckout,
            None,
            None,
        );
        let graph = materialize_graph(req);
        let json = export_workflow_json(&graph).unwrap();
        let imported = import_workflow_json(
            &json,
            "/workspace/other".to_string(),
            WorkspaceMode::VibexWorktree,
            None,
            None,
        )
        .unwrap();
        assert_eq!(imported.title, graph.title);
        assert_eq!(imported.nodes.len(), graph.nodes.len());
        assert_eq!(imported.edges.len(), graph.edges.len());
        assert_eq!(imported.workspace_mode, WorkspaceMode::VibexWorktree);
    }

    #[test]
    fn generate_workflow_from_brief_creates_parallel_review_and_yolo_when_requested() {
        let req = generate_workflow_from_brief(
            "全自动开发新模块，先人工把关，再并行做安全审查并打回重做，最后跑测试校验",
            "/workspace/app".to_string(),
            WorkspaceMode::CurrentCheckout,
            None,
            None,
        );
        let graph = materialize_graph(req);
        let layout = layout_workflow_flowchart(&graph, &[], 0);
        assert!(layout.nodes.iter().any(|n| n.is_yolo));
        assert!(
            layout
                .nodes
                .iter()
                .any(|n| n.kind == AutomationNodeKind::ApprovalGate)
        );
        assert!(
            layout
                .nodes
                .iter()
                .any(|n| n.kind == AutomationNodeKind::TerminalCheck)
        );
        // Two parallel reviewers share the same layer.
        let mut layer_counts: BTreeMap<usize, usize> = BTreeMap::new();
        for n in &layout.nodes {
            *layer_counts.entry(n.layer).or_default() += 1;
        }
        assert!(layer_counts.values().any(|&c| c >= 2));
    }

    #[test]
    fn followup_note_appends_only_to_running_and_pending_agent_steps() {
        let req = build_workflow_template_request(
            WorkflowTemplateKind::SecurityAudit,
            "/workspace/app".to_string(),
            WorkspaceMode::CurrentCheckout,
            None,
            None,
        );
        let graph = materialize_graph(req);
        let steps = vec![AutomationRunStep {
            id: AutomationRunStepId::new(),
            run_id: AutomationRunId::new(),
            node_id: graph.nodes[0].id.clone(),
            status: AutomationRunStepStatus::Succeeded,
            session_id: None,
            permission_request_id: None,
            attempt: 1,
            output_summary: None,
            started_at_ms: Some(1_000),
            ended_at_ms: Some(2_000),
            error_code: None,
            error_message: None,
            redacted_diagnostics: Vec::new(),
            created_at_ms: 1_000,
            updated_at_ms: 2_000,
        }];

        let updated = append_workflow_followup_note(&graph, &steps, "Also check OAuth PKCE state");
        match &updated[0].config {
            AutomationNodeConfig::AgentPrompt(cfg) => {
                assert!(!cfg.prompt_template.contains("OAuth PKCE"));
            }
            _ => panic!("expected agent prompt"),
        }
        match &updated[1].config {
            AutomationNodeConfig::AgentPrompt(cfg) => {
                assert!(cfg.prompt_template.contains("OAuth PKCE"));
            }
            _ => panic!("expected agent prompt"),
        }
    }
}
