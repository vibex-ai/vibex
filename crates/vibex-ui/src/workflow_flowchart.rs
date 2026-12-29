//! Pure heterogeneous multi-agent Workflow Flowchart layout engine, curated
//! templates, and live follow-up addendum helpers.
//!
//! Operates strictly on [`vibex_core`] `AutomationGraph`, `AutomationRun`, and
//! `AutomationRunStep` DTOs with zero GPUI or runtime dependencies so desktop,
//! mobile, and TUI clients share identical topology, cycle detection, and
//! cross-agent handoff semantics.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use vibex_core::{
    AutomationAgentPromptConfig, AutomationApprovalGateConfig, AutomationEdge,
    AutomationEdgeCondition, AutomationEdgeConditionKind, AutomationEdgeCreateRequest,
    AutomationEdgeId, AutomationGraph, AutomationGraphCreateRequest, AutomationGraphTrigger,
    AutomationNode, AutomationNodeConfig, AutomationNodeCreateRequest, AutomationNodeId,
    AutomationNodeKind, AutomationRunStep, AutomationRunStepStatus, AutomationTerminalCheckConfig,
    PermissionResponseKind, PermissionRiskCategory, ProjectId, ProviderKind, VibexSessionId,
    WorkspaceId, WorkspaceMode,
};

/// Standard flowchart node card dimensions (logical px).
pub const FLOWCHART_NODE_WIDTH: f32 = 248.0;
pub const FLOWCHART_NODE_HEIGHT: f32 = 92.0;
pub const FLOWCHART_H_GAP: f32 = 44.0;
pub const FLOWCHART_V_GAP: f32 = 42.0;
pub const FLOWCHART_PADDING_X: f32 = 48.0;
pub const FLOWCHART_PADDING_Y: f32 = 36.0;
pub const FLOWCHART_LOOP_GUTTER_STEP: f32 = 42.0;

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
    /// True when this step runs on a different agent/provider than an immediate
    /// upstream `AgentPrompt` step (cross-agent review / heterogeneous handoff).
    pub cross_agent_handoff: bool,
    pub status: WorkflowNodeStatus,
    pub duration_label: Option<String>,
    pub session_id: Option<VibexSessionId>,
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
        AutomationNodeConfig::AgentPrompt(cfg) => cfg.provider_kind.or(graph_default),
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

/// Computes a deterministic top-to-bottom layered DAG layout with cycle-safe
/// loopback routing and cross-agent handoff detection.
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
        };
    }

    let step_by_node: BTreeMap<&str, &AutomationRunStep> = steps
        .iter()
        .map(|step| (step.node_id.as_str(), step))
        .collect();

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

    // Separate explicit retry/failure loopback edges first so forward flow is
    // derived purely from primary edges, independent of raw DB node order.
    let mut non_failure_edges: Vec<(usize, usize, &AutomationEdge)> = Vec::new();
    let mut loopback_edge_ids: BTreeSet<&str> = BTreeSet::new();
    let mut incoming_providers: BTreeMap<&str, Vec<ProviderKind>> = BTreeMap::new();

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
        if let Some(src_provider) =
            effective_node_provider(ordered_nodes[src_idx], graph.provider_kind)
        {
            incoming_providers
                .entry(edge.target_node_id.as_str())
                .or_default()
                .push(src_provider);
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

    let mut visit_state = vec![0u8; node_count]; // 0 = unvisited, 1 = on-stack, 2 = done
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

    let mut positioned_nodes = Vec::with_capacity(node_count);
    let mut node_coords: BTreeMap<&str, (f32, f32, usize)> = BTreeMap::new();
    let mut completed_steps = 0usize;
    let mut active_step_id = None;

    for (layer, indices) in &layer_buckets {
        let count_in_layer = indices.len();
        let row_width = (count_in_layer as f32) * FLOWCHART_NODE_WIDTH
            + (count_in_layer.saturating_sub(1) as f32) * FLOWCHART_H_GAP;
        let start_x = FLOWCHART_PADDING_X + (grid_width - row_width) * 0.5;
        let y = FLOWCHART_PADDING_Y + (*layer as f32) * (FLOWCHART_NODE_HEIGHT + FLOWCHART_V_GAP);

        for (col, &idx) in indices.iter().enumerate() {
            let node = ordered_nodes[idx];
            let x = start_x + (col as f32) * (FLOWCHART_NODE_WIDTH + FLOWCHART_H_GAP);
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
            let cross_agent_handoff = provider_kind.is_some_and(|current| {
                incoming_providers
                    .get(node.id.as_str())
                    .is_some_and(|ups| ups.iter().any(|&up| up != current))
            });

            positioned_nodes.push(FlowchartNodeLayout {
                node_id: node.id.clone(),
                title: node.title.clone(),
                kind: node.kind,
                provider_kind,
                cross_agent_handoff,
                status,
                duration_label,
                session_id: step.and_then(|s| s.session_id.clone()),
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
    let right_node_edge = FLOWCHART_PADDING_X + grid_width;
    let mut positioned_edges = Vec::with_capacity(graph.edges.len());

    for edge in &graph.edges {
        let Some(&(sx, sy, s_layer)) = node_coords.get(edge.source_node_id.as_str()) else {
            continue;
        };
        let Some(&(tx, ty, t_layer)) = node_coords.get(edge.target_node_id.as_str()) else {
            continue;
        };
        let is_loopback = loopback_edge_ids.contains(edge.id.as_str()) || t_layer <= s_layer;
        let kind = if is_loopback {
            WorkflowEdgeVisualKind::Loopback {
                max_retries: parse_retry_cap(edge.condition.expression.as_deref()).unwrap_or(3),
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
                AutomationEdgeConditionKind::OnFailure => Some("On failure".to_string()),
                AutomationEdgeConditionKind::OnApproval => Some("Approved".to_string()),
                _ => None,
            });

        let (source_x, source_y, target_x, target_y, gutter_x) = if is_loopback {
            loopback_slot += 1;
            let gx = right_node_edge + (loopback_slot as f32) * FLOWCHART_LOOP_GUTTER_STEP;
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
        (loopback_slot as f32) * FLOWCHART_LOOP_GUTTER_STEP + 148.0
    } else {
        0.0
    };
    let canvas_width = FLOWCHART_PADDING_X * 2.0 + grid_width + extra_gutter_width;
    let canvas_height = FLOWCHART_PADDING_Y * 2.0
        + ((max_layer + 1) as f32) * FLOWCHART_NODE_HEIGHT
        + (max_layer as f32) * FLOWCHART_V_GAP;

    FlowchartLayout {
        nodes: positioned_nodes,
        edges: positioned_edges,
        canvas_width,
        canvas_height,
        completed_steps,
        total_steps: node_count,
        active_step_id,
    }
}

fn parse_retry_cap(expr: Option<&str>) -> Option<u8> {
    let expr = expr?;
    let lower = expr.to_ascii_lowercase();
    let tail = lower.split("up to ").nth(1)?;
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u8>().ok().filter(|&n| n > 0)
}

/// Appends a user's mid-flight addendum note to the currently running step and
/// every downstream unstarted step without advancing or resetting the flow.
pub fn append_workflow_followup_note(
    graph: &AutomationGraph,
    steps: &[AutomationRunStep],
    note: &str,
) -> Vec<AutomationNodeCreateRequest> {
    let trimmed = note.trim();
    let step_by_node: BTreeMap<&str, &AutomationRunStep> =
        steps.iter().map(|s| (s.node_id.as_str(), s)).collect();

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
                            details: "You see it — confirm the scope and architecture before code edits begin."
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
                                command_preview: "Run verification suite & prepare release checks"
                                    .to_string(),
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
                    edge_req(
                        n_review.clone(),
                        n_build.clone(),
                        AutomationEdgeConditionKind::OnFailure,
                        Some("Changes needed · up to 3"),
                    ),
                    edge_req(n_review, n_ship.clone(), AutomationEdgeConditionKind::OnSuccess, None),
                    edge_req(
                        n_ship,
                        n_build,
                        AutomationEdgeConditionKind::OnFailure,
                        Some("Checks failed · up to 3"),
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
                                command_preview: "Run failing test / reproduction command"
                                    .to_string(),
                                condition: "captured_failure".to_string(),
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
                    edge_req(
                        n_verify,
                        n_fix,
                        AutomationEdgeConditionKind::OnFailure,
                        Some("Edge case found · up to 2"),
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
                    "Parallel quality pass on Claude followed by independent Codex security review and human sign-off."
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
        // Simulate SQLite returning nodes in arbitrary UUID order (not creation order).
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
