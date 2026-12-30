//! TUI Workflows (`工作流`) overlay: inspect, launch, approve, retry, and jump
//! into multi-agent workflow step sessions right from the terminal.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use vibex_core::{
    AutomationGraph, AutomationGraphId, AutomationGraphTrigger, AutomationNodeConfig,
    AutomationNodeKind, AutomationRun, AutomationRunId, AutomationRunStatus, AutomationRunStep,
    AutomationRunStepStatus, RequestId, VibexSessionId, unix_timestamp_ms,
};
use vibex_ui::layout_workflow_flowchart;

use crate::locale::Locale;

const WORKFLOW_POLL_INTERVAL_TICKS: u8 = 10;

/// Inline text input mode inside the Workflows overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowInputMode {
    RunTask(String),
    ApprovalNote {
        run_id: AutomationRunId,
        session_id: VibexSessionId,
        permission_request_id: RequestId,
        approve: bool,
        note: String,
    },
}

/// Interactive state for `Overlay::Workflows`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuiWorkflowsOverlayState {
    pub graphs: Vec<AutomationGraph>,
    pub selected_graph: usize,
    pub runs: Vec<AutomationRun>,
    pub selected_run: usize,
    pub steps: Vec<AutomationRunStep>,
    pub selected_step: usize,
    pub focus_steps: bool,
    pub loading: bool,
    pub input_mode: Option<WorkflowInputMode>,
    pub status_line: Option<String>,
    pub poll_ticks: u8,
}

impl Default for TuiWorkflowsOverlayState {
    fn default() -> Self {
        Self {
            graphs: Vec::new(),
            selected_graph: 0,
            runs: Vec::new(),
            selected_run: 0,
            steps: Vec::new(),
            selected_step: 0,
            focus_steps: false,
            loading: true,
            input_mode: None,
            status_line: None,
            poll_ticks: WORKFLOW_POLL_INTERVAL_TICKS,
        }
    }
}

/// Result of handling a raw key inside `Overlay::Workflows`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuiWorkflowAction {
    None,
    Close,
    Refresh {
        graph_id: Option<AutomationGraphId>,
        run_id: Option<AutomationRunId>,
    },
    StartRun {
        graph_id: AutomationGraphId,
        input: String,
        retry_from_run_id: Option<AutomationRunId>,
    },
    CancelRun {
        run_id: AutomationRunId,
    },
    ResumeRun {
        run_id: AutomationRunId,
        note: Option<String>,
    },
    DecideApproval {
        run_id: AutomationRunId,
        session_id: VibexSessionId,
        permission_request_id: RequestId,
        approve: bool,
        note: String,
    },
    OpenSession {
        session_id: VibexSessionId,
    },
    CreateTemplate,
}

impl TuiWorkflowsOverlayState {
    pub fn selected_graph(&self) -> Option<&AutomationGraph> {
        self.graphs.get(self.selected_graph)
    }

    pub fn selected_run(&self) -> Option<&AutomationRun> {
        self.runs
            .get(self.selected_run)
            .or_else(|| self.runs.first())
    }

    pub fn latest_run(&self) -> Option<&AutomationRun> {
        self.runs.first()
    }

    pub fn has_active_run(&self) -> bool {
        self.latest_run().is_some_and(|r| {
            matches!(
                r.status,
                AutomationRunStatus::Queued
                    | AutomationRunStatus::Running
                    | AutomationRunStatus::WaitingForApproval
            )
        })
    }

    pub fn tick_poll_due(&mut self) -> bool {
        if !self.has_active_run() {
            self.poll_ticks = WORKFLOW_POLL_INTERVAL_TICKS;
            return false;
        }
        self.poll_ticks = self.poll_ticks.saturating_sub(1);
        if self.poll_ticks == 0 {
            self.poll_ticks = WORKFLOW_POLL_INTERVAL_TICKS;
            true
        } else {
            false
        }
    }

    pub fn apply_loaded(
        &mut self,
        graphs: Vec<AutomationGraph>,
        selected_graph_id: Option<AutomationGraphId>,
        runs: Vec<AutomationRun>,
        selected_run_id: Option<AutomationRunId>,
        steps: Vec<AutomationRunStep>,
    ) {
        self.loading = false;
        self.graphs = graphs;
        self.selected_graph = selected_graph_id
            .as_ref()
            .and_then(|gid| self.graphs.iter().position(|g| &g.id == gid))
            .unwrap_or_else(|| {
                if self.graphs.is_empty() {
                    0
                } else {
                    self.selected_graph.min(self.graphs.len() - 1)
                }
            });
        self.runs = runs;
        self.selected_run = selected_run_id
            .as_ref()
            .and_then(|rid| self.runs.iter().position(|r| &r.id == rid))
            .unwrap_or(0);
        self.steps = steps;
        let ordered_len = self.ordered_step_count();
        if ordered_len == 0 {
            self.selected_step = 0;
        } else if self.selected_step >= ordered_len {
            self.selected_step = ordered_len - 1;
        }
    }

    pub fn ordered_step_count(&self) -> usize {
        self.selected_graph().map(|g| g.nodes.len()).unwrap_or(0)
    }

    fn waiting_approval_step(&self) -> Option<(AutomationRunId, VibexSessionId, RequestId)> {
        let run = self.latest_run()?;
        if run.status != AutomationRunStatus::WaitingForApproval {
            return None;
        }
        let step = self.steps.iter().find(|s| {
            s.status == AutomationRunStepStatus::WaitingForApproval
                && s.permission_request_id.is_some()
                && s.session_id.is_some()
        })?;
        Some((
            run.id.clone(),
            step.session_id.clone()?,
            step.permission_request_id.clone()?,
        ))
    }

    fn selected_step_session_id(&self) -> Option<VibexSessionId> {
        let graph = self.selected_graph()?;
        let layout = layout_workflow_flowchart(graph, &self.steps, unix_timestamp_ms());
        let card = layout.nodes.get(self.selected_step)?;
        self.steps
            .iter()
            .filter(|s| s.node_id == card.node_id)
            .max_by_key(|s| (s.attempt, s.created_at_ms))
            .and_then(|s| s.session_id.clone())
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> TuiWorkflowAction {
        if let Some(mode) = self.input_mode.take() {
            return self.handle_input_key(mode, key);
        }

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => TuiWorkflowAction::Close,
            KeyCode::Tab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('h')
            | KeyCode::Char('l') => {
                if !self.graphs.is_empty() {
                    self.focus_steps = !self.focus_steps;
                }
                TuiWorkflowAction::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.focus_steps {
                    let count = self.ordered_step_count();
                    if count > 0 {
                        self.selected_step = (self.selected_step + 1) % count;
                    }
                    TuiWorkflowAction::None
                } else if !self.graphs.is_empty() {
                    self.selected_graph = (self.selected_graph + 1) % self.graphs.len();
                    self.selected_run = 0;
                    self.selected_step = 0;
                    self.loading = true;
                    TuiWorkflowAction::Refresh {
                        graph_id: self.selected_graph().map(|g| g.id.clone()),
                        run_id: None,
                    }
                } else {
                    TuiWorkflowAction::None
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.focus_steps {
                    let count = self.ordered_step_count();
                    if count > 0 {
                        self.selected_step = if self.selected_step == 0 {
                            count - 1
                        } else {
                            self.selected_step - 1
                        };
                    }
                    TuiWorkflowAction::None
                } else if !self.graphs.is_empty() {
                    self.selected_graph = if self.selected_graph == 0 {
                        self.graphs.len() - 1
                    } else {
                        self.selected_graph - 1
                    };
                    self.selected_run = 0;
                    self.selected_step = 0;
                    self.loading = true;
                    TuiWorkflowAction::Refresh {
                        graph_id: self.selected_graph().map(|g| g.id.clone()),
                        run_id: None,
                    }
                } else {
                    TuiWorkflowAction::None
                }
            }
            KeyCode::Char('[') => {
                if !self.runs.is_empty() && self.selected_run + 1 < self.runs.len() {
                    self.selected_run += 1;
                    self.loading = true;
                    TuiWorkflowAction::Refresh {
                        graph_id: self.selected_graph().map(|g| g.id.clone()),
                        run_id: self.runs.get(self.selected_run).map(|r| r.id.clone()),
                    }
                } else {
                    TuiWorkflowAction::None
                }
            }
            KeyCode::Char(']') => {
                if self.selected_run > 0 {
                    self.selected_run -= 1;
                    self.loading = true;
                    TuiWorkflowAction::Refresh {
                        graph_id: self.selected_graph().map(|g| g.id.clone()),
                        run_id: self.runs.get(self.selected_run).map(|r| r.id.clone()),
                    }
                } else {
                    TuiWorkflowAction::None
                }
            }
            KeyCode::Char('r') => {
                if self.selected_graph().is_some() {
                    self.input_mode = Some(WorkflowInputMode::RunTask(String::new()));
                }
                TuiWorkflowAction::None
            }
            KeyCode::Char('R') => {
                if let (Some(graph), Some(run)) = (self.selected_graph(), self.selected_run())
                    && matches!(
                        run.status,
                        AutomationRunStatus::Failed | AutomationRunStatus::Canceled
                    )
                {
                    return TuiWorkflowAction::StartRun {
                        graph_id: graph.id.clone(),
                        input: String::new(),
                        retry_from_run_id: Some(run.id.clone()),
                    };
                }
                TuiWorkflowAction::None
            }
            KeyCode::Char('x') => {
                if let Some(run) = self.latest_run()
                    && matches!(
                        run.status,
                        AutomationRunStatus::Queued
                            | AutomationRunStatus::Running
                            | AutomationRunStatus::WaitingForApproval
                    )
                {
                    return TuiWorkflowAction::CancelRun {
                        run_id: run.id.clone(),
                    };
                }
                TuiWorkflowAction::None
            }
            KeyCode::Char('a') => {
                if let Some((run_id, session_id, permission_request_id)) =
                    self.waiting_approval_step()
                {
                    return TuiWorkflowAction::DecideApproval {
                        run_id,
                        session_id,
                        permission_request_id,
                        approve: true,
                        note: String::new(),
                    };
                }
                TuiWorkflowAction::None
            }
            KeyCode::Char('d') => {
                if let Some((run_id, session_id, permission_request_id)) =
                    self.waiting_approval_step()
                {
                    self.input_mode = Some(WorkflowInputMode::ApprovalNote {
                        run_id,
                        session_id,
                        permission_request_id,
                        approve: false,
                        note: String::new(),
                    });
                }
                TuiWorkflowAction::None
            }
            KeyCode::Char('c') => {
                if let Some(run) = self.latest_run()
                    && run.status == AutomationRunStatus::WaitingForApproval
                {
                    return TuiWorkflowAction::ResumeRun {
                        run_id: run.id.clone(),
                        note: None,
                    };
                }
                TuiWorkflowAction::None
            }
            KeyCode::Enter | KeyCode::Char('o') => {
                if !self.focus_steps && key.code == KeyCode::Enter && !self.graphs.is_empty() {
                    self.focus_steps = true;
                    return TuiWorkflowAction::None;
                }
                if let Some(session_id) = self.selected_step_session_id() {
                    TuiWorkflowAction::OpenSession { session_id }
                } else {
                    TuiWorkflowAction::None
                }
            }
            KeyCode::Char('n') => TuiWorkflowAction::CreateTemplate,
            KeyCode::Char('g') => {
                self.loading = true;
                TuiWorkflowAction::Refresh {
                    graph_id: self.selected_graph().map(|g| g.id.clone()),
                    run_id: self.selected_run().map(|r| r.id.clone()),
                }
            }
            _ => TuiWorkflowAction::None,
        }
    }

    fn handle_input_key(
        &mut self,
        mut mode: WorkflowInputMode,
        key: KeyEvent,
    ) -> TuiWorkflowAction {
        match key.code {
            KeyCode::Esc => TuiWorkflowAction::None,
            KeyCode::Enter => match mode {
                WorkflowInputMode::RunTask(input) => {
                    if let Some(graph) = self.selected_graph() {
                        TuiWorkflowAction::StartRun {
                            graph_id: graph.id.clone(),
                            input,
                            retry_from_run_id: None,
                        }
                    } else {
                        TuiWorkflowAction::None
                    }
                }
                WorkflowInputMode::ApprovalNote {
                    run_id,
                    session_id,
                    permission_request_id,
                    approve,
                    note,
                } => TuiWorkflowAction::DecideApproval {
                    run_id,
                    session_id,
                    permission_request_id,
                    approve,
                    note,
                },
            },
            KeyCode::Backspace => {
                match &mut mode {
                    WorkflowInputMode::RunTask(text) => {
                        text.pop();
                    }
                    WorkflowInputMode::ApprovalNote { note, .. } => {
                        note.pop();
                    }
                }
                self.input_mode = Some(mode);
                TuiWorkflowAction::None
            }
            KeyCode::Char(ch) => {
                match &mut mode {
                    WorkflowInputMode::RunTask(text) => text.push(ch),
                    WorkflowInputMode::ApprovalNote { note, .. } => note.push(ch),
                }
                self.input_mode = Some(mode);
                TuiWorkflowAction::None
            }
            _ => {
                self.input_mode = Some(mode);
                TuiWorkflowAction::None
            }
        }
    }
}

pub fn render_tui_workflows_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TuiWorkflowsOverlayState,
    locale: Locale,
) {
    let width = area.width.saturating_sub(4).clamp(48, 118);
    let height = area.height.saturating_sub(4).clamp(14, 34);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let modal = Rect::new(x, y, width, height);

    frame.render_widget(Clear, modal);

    let title = format!(
        " {} ({}) ",
        locale.text("Workflows", "工作流", "工作流"),
        state.graphs.len()
    );
    let outer = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));
    let inner = outer.inner(modal);
    frame.render_widget(outer, modal);

    let footer_height = if state.input_mode.is_some() { 4 } else { 2 };
    let v_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(6), Constraint::Length(footer_height)])
        .split(inner);

    let body_area = v_chunks[0];
    let footer_area = v_chunks[1];

    if state.graphs.is_empty() {
        let msg = if state.loading {
            locale.text("Loading workflows…", "正在加载工作流…", "正在載入工作流…")
        } else {
            locale.text(
                "No workflows found. Press [n] to create a Feature Delivery Loop template.",
                "暂无工作流。按 [n] 一键创建「功能交付双 Agent 闭环」模板。",
                "暫無工作流。按 [n] 一鍵建立「功能交付雙 Agent 閉環」範本。",
            )
        };
        frame.render_widget(
            Paragraph::new(Line::from(msg)).wrap(Wrap { trim: true }),
            body_area,
        );
    } else {
        let h_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(36), Constraint::Percentage(64)])
            .split(body_area);

        // Left pane: Workflows list + Run history summary
        let mut left_lines: Vec<Line<'static>> = Vec::new();
        for (idx, g) in state.graphs.iter().enumerate() {
            let is_sel = idx == state.selected_graph;
            let prefix = if is_sel { "▸ " } else { "  " };
            let sched = if matches!(g.trigger, AutomationGraphTrigger::ScheduledTask(_)) {
                " ⏰"
            } else {
                ""
            };
            let style = if is_sel && !state.focus_steps {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else if is_sel {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            left_lines.push(Line::from(Span::styled(
                format!("{prefix}{} ({}){} ", g.title, g.nodes.len(), sched),
                style,
            )));
        }
        if !state.runs.is_empty() {
            left_lines.push(Line::from(""));
            left_lines.push(Line::from(Span::styled(
                locale.text(
                    "Runs ([ / ] to switch):",
                    "运行记录（[ / ] 切换）：",
                    "執行紀錄（[ / ] 切換）：",
                ),
                Style::default().fg(Color::DarkGray),
            )));
            for (idx, run) in state.runs.iter().take(6).enumerate() {
                let marker = if idx == state.selected_run {
                    "● "
                } else {
                    "  "
                };
                let (badge, color) = run_status_badge(run.status, locale);
                let goal = run
                    .input
                    .as_deref()
                    .map(|s| format!(" · {}", truncate_one_line(s, 18)))
                    .unwrap_or_default();
                left_lines.push(Line::from(vec![
                    Span::styled(marker.to_string(), Style::default().fg(Color::Cyan)),
                    Span::styled(badge.to_string(), Style::default().fg(color)),
                    Span::raw(goal),
                ]));
            }
        }
        let left_block = Block::default()
            .title(locale.text(" Workflows ", " 列表 ", " 列表 "))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(if !state.focus_steps {
                Color::Yellow
            } else {
                Color::DarkGray
            }));
        frame.render_widget(
            Paragraph::new(left_lines)
                .block(left_block)
                .wrap(Wrap { trim: false }),
            h_chunks[0],
        );

        // Right pane: Steps of selected workflow + approval banner
        let mut right_lines: Vec<Line<'static>> = Vec::new();
        if let Some(graph) = state.selected_graph() {
            let layout = layout_workflow_flowchart(graph, &state.steps, unix_timestamp_ms());
            if let Some(run) = state.selected_run() {
                let (badge, color) = run_status_badge(run.status, locale);
                right_lines.push(Line::from(vec![
                    Span::styled(
                        format!("{}: ", locale.text("Run", "运行", "執行")),
                        Style::default().fg(Color::DarkGray),
                    ),
                    Span::styled(
                        badge.to_string(),
                        Style::default().fg(color).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(
                        run.input
                            .as_deref()
                            .map(|s| format!("  {}", truncate_one_line(s, 42)))
                            .unwrap_or_default(),
                    ),
                ]));
                if run.status == AutomationRunStatus::WaitingForApproval {
                    right_lines.push(Line::from(Span::styled(
                        locale.text(
                            "  ⚠ Approval required: press [a] Approve or [d] Deny with feedback",
                            "  ⚠ 等待把关：按 [a] 批准继续，或按 [d] 填写修改意见打回",
                            "  ⚠ 等待把關：按 [a] 核准繼續，或按 [d] 填寫修改意見退回",
                        ),
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    )));
                }
                if let Some(err) = run.error_message.as_deref() {
                    right_lines.push(Line::from(Span::styled(
                        format!("  ✗ {}", truncate_one_line(err, 64)),
                        Style::default().fg(Color::Red),
                    )));
                }
                right_lines.push(Line::from(""));
            }

            for (idx, card) in layout.nodes.iter().enumerate() {
                let is_sel = state.focus_steps && idx == state.selected_step;
                let latest = state
                    .steps
                    .iter()
                    .filter(|s| s.node_id == card.node_id)
                    .max_by_key(|s| (s.attempt, s.created_at_ms));
                let (glyph, color) = step_glyph(latest.map(|s| s.status));
                let attempt_tag = latest
                    .filter(|s| s.attempt > 1)
                    .map(|s| format!(" #{}", s.attempt))
                    .unwrap_or_default();
                let prefix = if is_sel { "▸ " } else { "  " };
                let row_style = if is_sel {
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                right_lines.push(Line::from(vec![
                    Span::styled(prefix.to_string(), row_style),
                    Span::styled(format!("{glyph} "), Style::default().fg(color)),
                    Span::styled(format!("{}. {} ", idx + 1, card.title), row_style),
                    Span::styled(
                        format!(
                            "[{} · {}{attempt_tag}]",
                            kind_short(card.kind),
                            card.agent_id
                                .as_deref()
                                .or_else(|| card.provider_kind.map(|p| match p {
                                    vibex_core::ProviderKind::Claude => "Claude",
                                    vibex_core::ProviderKind::Codex => "Codex",
                                    vibex_core::ProviderKind::Acp => "ACP",
                                }))
                                .unwrap_or("System")
                        ),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]));

                if let Some(step) = latest {
                    if let Some(err) = step.error_message.as_deref() {
                        right_lines.push(Line::from(Span::styled(
                            format!("      ✗ {}", truncate_one_line(err, 60)),
                            Style::default().fg(Color::Red),
                        )));
                    } else if let Some(out) = step.output_summary.as_deref() {
                        right_lines.push(Line::from(Span::styled(
                            format!("      ↳ {}", truncate_one_line(out, 60)),
                            Style::default().fg(Color::Gray),
                        )));
                    }
                    if step.status == AutomationRunStepStatus::WaitingForApproval
                        && let Some(node) = graph.nodes.iter().find(|n| n.id == card.node_id)
                        && let AutomationNodeConfig::ApprovalGate(cfg) = &node.config
                    {
                        right_lines.push(Line::from(Span::styled(
                            format!("      ⚑ {}", truncate_one_line(&cfg.details, 60)),
                            Style::default().fg(Color::Yellow),
                        )));
                    }
                }
            }
        }
        let right_block = Block::default()
            .title(locale.text(" Steps ", " 步骤进度 ", " 步驟進度 "))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(if state.focus_steps {
                Color::Yellow
            } else {
                Color::DarkGray
            }));
        frame.render_widget(
            Paragraph::new(right_lines)
                .block(right_block)
                .wrap(Wrap { trim: false }),
            h_chunks[1],
        );
    }

    // Footer: inline input box or key hints + status line
    let mut footer_lines: Vec<Line<'static>> = Vec::new();
    if let Some(mode) = &state.input_mode {
        let (prompt, val) = match mode {
            WorkflowInputMode::RunTask(text) => (
                locale.text(
                    "Task goal (Enter to run, Esc to cancel): ",
                    "本次任务目标（Enter 启动，Esc 取消）：",
                    "本次任務目標（Enter 啟動，Esc 取消）：",
                ),
                text.as_str(),
            ),
            WorkflowInputMode::ApprovalNote { note, .. } => (
                locale.text(
                    "Revision feedback (Enter to deny/loop back, Esc to cancel): ",
                    "打回修改意见（Enter 提交，Esc 取消）：",
                    "退回修改意見（Enter 送出，Esc 取消）：",
                ),
                note.as_str(),
            ),
        };
        footer_lines.push(Line::from(vec![
            Span::styled(
                prompt.to_string(),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("{val}▌"), Style::default().fg(Color::White)),
        ]));
    } else {
        if let Some(status) = state.status_line.as_deref() {
            footer_lines.push(Line::from(Span::styled(
                status.to_string(),
                Style::default().fg(Color::Cyan),
            )));
        }
        footer_lines.push(Line::from(Span::styled(
            locale.text(
                "j/k move · Tab pane · r run · R retry · x stop · a approve · d deny · c resume · o session · n new · g refresh · Esc close",
                "j/k 移动 · Tab 切栏 · r 运行 · R 重试 · x 停止 · a 批准 · d 打回 · c 继续 · o 打开会话 · n 建模板 · g 刷新 · Esc 关闭",
                "j/k 移動 · Tab 切欄 · r 執行 · R 重試 · x 停止 · a 核准 · d 退回 · c 繼續 · o 開啟會話 · n 建範本 · g 重新整理 · Esc 關閉",
            ),
            Style::default().fg(Color::DarkGray),
        )));
    }
    frame.render_widget(Paragraph::new(footer_lines), footer_area);
}

fn run_status_badge(status: AutomationRunStatus, locale: Locale) -> (&'static str, Color) {
    match status {
        AutomationRunStatus::Queued => (locale.text("Queued", "排队中", "排隊中"), Color::Gray),
        AutomationRunStatus::Running => (locale.text("Running", "运行中", "執行中"), Color::Cyan),
        AutomationRunStatus::WaitingForApproval => {
            (locale.text("Approval", "待审批", "待審批"), Color::Yellow)
        }
        AutomationRunStatus::Succeeded => {
            (locale.text("Succeeded", "已完成", "已完成"), Color::Green)
        }
        AutomationRunStatus::Failed => (locale.text("Failed", "失败", "失敗"), Color::Red),
        AutomationRunStatus::Canceled => {
            (locale.text("Canceled", "已取消", "已取消"), Color::DarkGray)
        }
        AutomationRunStatus::Recovered => {
            (locale.text("Recovered", "已恢复", "已恢復"), Color::Yellow)
        }
    }
}

fn step_glyph(status: Option<AutomationRunStepStatus>) -> (&'static str, Color) {
    match status {
        None | Some(AutomationRunStepStatus::Queued) => ("○", Color::DarkGray),
        Some(AutomationRunStepStatus::Running) => ("◉", Color::Cyan),
        Some(AutomationRunStepStatus::WaitingForApproval) => ("⚑", Color::Yellow),
        Some(AutomationRunStepStatus::Succeeded) => ("✓", Color::Green),
        Some(AutomationRunStepStatus::Failed) => ("✗", Color::Red),
        Some(AutomationRunStepStatus::Skipped) => ("↷", Color::DarkGray),
        Some(AutomationRunStepStatus::Canceled) => ("⊘", Color::DarkGray),
    }
}

fn kind_short(kind: AutomationNodeKind) -> &'static str {
    match kind {
        AutomationNodeKind::AgentPrompt => "Agent",
        AutomationNodeKind::ApprovalGate => "Gate",
        AutomationNodeKind::TerminalCheck => "Term",
        AutomationNodeKind::GitCheck => "Git",
        AutomationNodeKind::FileCheck => "File",
    }
}

fn truncate_one_line(text: &str, max_chars: usize) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    if first.chars().count() <= max_chars {
        first.to_string()
    } else {
        let mut s: String = first.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use vibex_core::{
        AutomationAgentPromptConfig, AutomationGraphStatus, AutomationNode, AutomationNodeId,
        AutomationRunStepId, AutomationRunTrigger, ProviderKind, WorkspaceMode,
    };

    fn sample_graph() -> AutomationGraph {
        let gid = AutomationGraphId::new();
        let nid = AutomationNodeId::new();
        AutomationGraph {
            id: gid.clone(),
            title: "Feature Loop".to_string(),
            description: None,
            project_id: None,
            workspace_id: None,
            workspace_root: ".".to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            provider_kind: Some(ProviderKind::Codex),
            provider_profile_id: None,
            trigger: AutomationGraphTrigger::Manual,
            status: AutomationGraphStatus::Active,
            version: 1,
            nodes: vec![AutomationNode {
                id: nid,
                graph_id: gid,
                kind: AutomationNodeKind::AgentPrompt,
                title: "Build".to_string(),
                config: AutomationNodeConfig::AgentPrompt(AutomationAgentPromptConfig {
                    prompt_template: "Implement".to_string(),
                    provider_kind: Some(ProviderKind::Codex),
                    provider_profile_id: None,
                    runtime_selection: None,
                    safety: None,
                    workspace_root: None,
                    workspace_mode: None,
                }),
                position: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            }],
            edges: Vec::new(),
            created_at_ms: 1,
            updated_at_ms: 1,
            deleted_at_ms: None,
        }
    }

    #[test]
    fn workflow_overlay_runs_with_inline_task_input_and_approves() {
        let graph = sample_graph();
        let run_id = AutomationRunId::new();
        let sess_id = VibexSessionId::new();
        let perm_id = RequestId::new();
        let mut state = TuiWorkflowsOverlayState::default();
        state.apply_loaded(
            vec![graph.clone()],
            Some(graph.id.clone()),
            vec![AutomationRun {
                id: run_id.clone(),
                graph_id: graph.id.clone(),
                status: AutomationRunStatus::WaitingForApproval,
                trigger: AutomationRunTrigger::Manual,
                scheduled_task_id: None,
                session_id: Some(sess_id.clone()),
                input: Some("Ship OAuth".to_string()),
                started_at_ms: Some(10),
                ended_at_ms: None,
                error_code: None,
                error_message: None,
                redacted_diagnostics: Vec::new(),
                created_at_ms: 10,
                updated_at_ms: 10,
            }],
            Some(run_id.clone()),
            vec![AutomationRunStep {
                id: AutomationRunStepId::new(),
                run_id: run_id.clone(),
                node_id: graph.nodes[0].id.clone(),
                status: AutomationRunStepStatus::WaitingForApproval,
                session_id: Some(sess_id.clone()),
                permission_request_id: Some(perm_id.clone()),
                attempt: 1,
                output_summary: None,
                started_at_ms: Some(10),
                ended_at_ms: None,
                error_code: None,
                error_message: None,
                redacted_diagnostics: Vec::new(),
                created_at_ms: 10,
                updated_at_ms: 10,
            }],
        );

        // Press 'a' -> direct approve action
        let act = state.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert_eq!(
            act,
            TuiWorkflowAction::DecideApproval {
                run_id: run_id.clone(),
                session_id: sess_id,
                permission_request_id: perm_id,
                approve: true,
                note: String::new(),
            }
        );

        // Press 'r', type "Fix bug", press Enter -> StartRun
        let _ = state.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        for ch in "Fix bug".chars() {
            let _ = state.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        let started = state.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            started,
            TuiWorkflowAction::StartRun {
                graph_id: graph.id,
                input: "Fix bug".to_string(),
                retry_from_run_id: None,
            }
        );
    }
}
