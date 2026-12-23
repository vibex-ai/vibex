use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use vibex_core::{
    AgentDelegationId, AgentEventRawExtension, AgentMessagePhase, AgentSession, AgentSessionState,
    CommandPayload, ElicitationRequestStatus, GoalAction, GoalChangeKind, GoalSnapshot,
    PermissionRequestStatus, PlanStepPayload, PlanStepStatus, RetryPhase, TimelineItem,
    TimelineItemKind, TimelinePayload, TimelineTurnStart, ToolCallPayload, ToolCallStatus,
    UiSurfaceStatus, VibexSessionId, unix_timestamp_ms,
};

use crate::{ReasoningDisplayMode, SidebarState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentSidebarRowKind {
    /// A user-created folder holding projects, sessions or other folders.
    Folder,
    Project,
    Session,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSidebarRow {
    pub id: String,
    pub kind: AgentSidebarRowKind,
    pub project_id: String,
    pub workspace_id: String,
    pub session_id: Option<VibexSessionId>,
    pub label: String,
    pub depth: u8,
    pub pinned: bool,
    pub selected: bool,
    pub collapsed: bool,
    pub state: Option<AgentSessionState>,
    /// The folder this row sits in, when it sits in one. Two rows are siblings
    /// only when this matches, which is what a reorder acts on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// Whether this row is a session a delegated task created rather than one
    /// the reader started. A child row hangs under the session that delegated
    /// it and is never a navigation root of its own.
    #[serde(default)]
    pub delegated: bool,
    /// How many direct child sessions the row's session owns.
    ///
    /// Only a client that reads the ownership tree can answer this; a
    /// projection that never asked carries zero, which is also what every
    /// heading carries — a branch is a property of a session, not of a folder.
    #[serde(default)]
    pub child_count: usize,
}

pub fn project_sidebar_rows(
    sessions: &[AgentSession],
    state: &SidebarState,
    query: &str,
) -> Vec<AgentSidebarRow> {
    let query = query.trim().to_lowercase();
    let mut groups = BTreeMap::<(String, String), Vec<&AgentSession>>::new();
    for session in sessions
        .iter()
        .filter(|session| session.deleted_at_ms.is_none())
    {
        groups
            .entry((
                session.workspace_id.to_string(),
                session.project_id.to_string(),
            ))
            .or_default()
            .push(session);
    }

    let order = state
        .row_order
        .iter()
        .enumerate()
        .map(|(index, id)| (id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let mut rows = Vec::new();
    for ((workspace_id, project_id), mut project_sessions) in groups {
        project_sessions.sort_by_key(|session| {
            (
                !state.pinned_ids.contains(session.id.as_str()),
                order
                    .get(session.id.as_str())
                    .copied()
                    .unwrap_or(usize::MAX),
                std::cmp::Reverse(session.last_message_at_ms),
                session.id.as_str(),
            )
        });
        let project_label = project_sessions
            .first()
            .and_then(|session| {
                std::path::Path::new(&session.workspace_root)
                    .file_name()
                    .and_then(|name| name.to_str())
            })
            .filter(|label| !label.is_empty())
            .unwrap_or("Workspace")
            .to_string();
        let project_matches = query.is_empty() || project_label.to_lowercase().contains(&query);
        let visible_sessions = project_sessions
            .iter()
            .copied()
            .filter(|session| {
                project_matches
                    || session.title.to_lowercase().contains(&query)
                    || session.workspace_root.to_lowercase().contains(&query)
            })
            .collect::<Vec<_>>();
        if visible_sessions.is_empty() {
            continue;
        }
        let collapsed = state.collapsed_ids.contains(&project_id);
        rows.push(AgentSidebarRow {
            id: format!("project:{project_id}"),
            kind: AgentSidebarRowKind::Project,
            project_id: project_id.clone(),
            workspace_id: workspace_id.clone(),
            session_id: None,
            label: project_label,
            depth: 0,
            pinned: false,
            selected: false,
            collapsed,
            state: None,
            parent_id: None,
            delegated: false,
            child_count: 0,
        });
        if !collapsed || !query.is_empty() {
            rows.extend(visible_sessions.into_iter().map(|session| AgentSidebarRow {
                id: format!("session:{}", session.id.as_str()),
                kind: AgentSidebarRowKind::Session,
                project_id: project_id.clone(),
                workspace_id: workspace_id.clone(),
                session_id: Some(session.id.clone()),
                label: session.title.clone(),
                depth: 1,
                pinned: state.pinned_ids.contains(session.id.as_str()),
                selected: state.selected_ids.contains(session.id.as_str()),
                collapsed: false,
                // The row reports what the session's Agent is doing, which for
                // a terminal session is its observation rather than whether its
                // session row is open. Emitting the lifecycle state here left
                // every terminal row in the phone and TUI lists reading idle
                // while the CLI inside it worked or waited.
                state: Some(session.display_state()),
                parent_id: None,
                delegated: false,
                child_count: 0,
            }));
        }
    }
    rows
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineRowKind {
    UserMessage,
    AgentMessage,
    Reasoning,
    Plan,
    ToolCall,
    Command,
    FileOperation,
    WebSearch,
    TodoUpdate,
    Collaboration,
    ImageGeneration,
    GitNotice,
    SystemNotice,
    PermissionRequest,
    PermissionResolution,
    ElicitationRequest,
    ElicitationResolution,
    UiSurface,
    UiSurfaceAction,
    Retry,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineRow {
    pub id: String,
    pub kind: TimelineRowKind,
    pub item_ids: Vec<String>,
    pub turn_id: Option<String>,
    pub turn_item_count: usize,
    pub turn_failed: bool,
    pub turn_pending_permission: bool,
    pub conclusion: bool,
    pub first_sequence: i64,
    pub last_sequence: i64,
    /// When this row's newest item was written, in Unix milliseconds.
    ///
    /// A row is stamped with the moment it last said something rather than with
    /// the moment it started, so a streamed answer carries the time it finished
    /// and a growing thought the time of its newest token. Zero when no item
    /// stands behind the row — a client projecting one of its own, or a row
    /// built before the timeline had anything to say.
    #[serde(default)]
    pub timestamp_ms: i64,
    pub title: String,
    pub body: String,
    pub streaming: bool,
    pub collapsible: bool,
    pub pending_permission: bool,
    pub failed: bool,
    pub runtime_attribution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    /// The subagent this row's work belongs to, as an opaque reference: it
    /// equals the [`Self::subagent_ref`] of the row that launched it. `None`
    /// for the main conversation and for Agents that do not report subagents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_parent_ref: Option<String>,
    /// Set on a row that launched a subagent (Claude Code's `Agent`/`Task`):
    /// the reference that subagent's own rows carry as their parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineTurnPreview {
    pub turn_id: String,
    pub row_index: usize,
    pub title: String,
    pub item_count: usize,
    pub failed: bool,
    pub pending_permission: bool,
}

pub fn timeline_turn_previews(rows: &[TimelineRow]) -> Vec<TimelineTurnPreview> {
    let mut seen = BTreeSet::new();
    rows.iter()
        .enumerate()
        .filter_map(|(row_index, row)| {
            let turn_id = row.turn_id.as_ref()?;
            seen.insert(turn_id.clone()).then(|| TimelineTurnPreview {
                turn_id: turn_id.clone(),
                row_index,
                title: row.title.clone(),
                item_count: row.turn_item_count,
                failed: row.turn_failed,
                pending_permission: row.turn_pending_permission,
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineConversationTurn {
    pub id: String,
    pub user_row: Option<TimelineRow>,
    pub process_rows: Vec<TimelineRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub process_activity_groups: Vec<TimelineProcessActivityGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub process_activity_groups_with_commands: Vec<TimelineProcessActivityGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub process_activity_groups_with_file_operations: Vec<TimelineProcessActivityGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub process_activity_groups_with_commands_and_file_operations:
        Vec<TimelineProcessActivityGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_status: Option<String>,
    pub conclusion_row: Option<TimelineRow>,
    pub runtime_attribution: Option<String>,
    pub complete: bool,
    /// A later turn already exists in the conversation, so this turn can never
    /// receive more output. A queued message that was steered into the running
    /// turn, or one that interrupted it, splits the conversation here: the
    /// superseded turn keeps its rows but must stop reading as live.
    #[serde(default)]
    pub superseded: bool,
    pub failed: bool,
    pub pending_permission: bool,
    pub item_count: usize,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    /// The rows of each subagent this turn launched, keyed by the launching
    /// row's [`TimelineRow::subagent_ref`] and in timeline order.
    ///
    /// Empty unless a surface asked for nesting ([`nest_subagent_rows`]): a
    /// surface that does not draw subagent cards keeps every row in
    /// `process_rows`, where it always was.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub subagent_rows: BTreeMap<String, Vec<TimelineRow>>,
}

impl TimelineConversationTurn {
    /// Every row of the turn: the user's, the process rows, the rows nested
    /// under subagent cards, and the conclusion.
    pub fn rows(&self) -> impl Iterator<Item = &TimelineRow> {
        self.user_row
            .iter()
            .chain(self.process_rows.iter())
            .chain(self.subagent_rows.values().flatten())
            .chain(self.conclusion_row.iter())
    }

    /// The rows drawn inside the card `launch` opens, its subagents' cards
    /// included, or none when `launch` launched no subagent.
    pub fn subagent_descendants(&self, launch: &TimelineRow) -> Vec<&TimelineRow> {
        let mut descendants = Vec::new();
        let mut pending = launch
            .subagent_ref
            .as_deref()
            .map(|subagent_ref| (subagent_ref, 1))
            .into_iter()
            .collect::<Vec<_>>();
        while let Some((subagent_ref, depth)) = pending.pop() {
            for row in self.subagent_rows.get(subagent_ref).into_iter().flatten() {
                descendants.push(row);
                if depth < SUBAGENT_NESTING_LIMIT
                    && let Some(child) = row.subagent_ref.as_deref()
                {
                    pending.push((child, depth + 1));
                }
            }
        }
        descendants
    }

    /// The references of the subagent cards a nested row sits inside, the
    /// innermost first; empty for a row the turn draws on its own.
    pub fn enclosing_subagent_cards(&self, row: &TimelineRow) -> Vec<String> {
        let mut cards = Vec::new();
        let mut inner_id = row.id.as_str();
        let mut parent = row.subagent_parent_ref.as_deref();
        while let Some(subagent_ref) = parent {
            let holds_inner = self
                .subagent_rows
                .get(subagent_ref)
                .is_some_and(|rows| rows.iter().any(|nested| nested.id == inner_id));
            if !holds_inner || cards.len() >= SUBAGENT_NESTING_LIMIT {
                break;
            }
            cards.push(subagent_ref.to_string());
            // The card's own launch sits inside another card when one holds it.
            let Some(launch) = self
                .rows()
                .find(|launch| launch.subagent_ref.as_deref() == Some(subagent_ref))
            else {
                break;
            };
            inner_id = launch.id.as_str();
            parent = launch.subagent_parent_ref.as_deref();
        }
        cards
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineProcessActivityGroup {
    pub id: String,
    pub start_row: usize,
    pub end_row: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPlanProjection {
    pub sequence: i64,
    pub turn_anchor_sequence: i64,
    pub title: String,
    pub steps: Vec<PlanStepPayload>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveCollaborationProjection {
    pub sequence: i64,
    pub action: String,
    pub status: vibex_core::ToolCallStatus,
    pub summary: String,
    pub agent_label: Option<String>,
    /// When the work's first row was written, in Unix milliseconds, so a
    /// list can say how long it has been running.
    #[serde(default)]
    pub started_at_ms: i64,
}

/// Provider-neutral metadata for a product-managed child Agent card. The
/// timeline keeps the authoritative collaboration item; this projection keeps
/// GPUI callers from parsing payloads locally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineDelegationProjection {
    pub delegation_id: AgentDelegationId,
    pub child_session_id: VibexSessionId,
    pub action: String,
    pub status: ToolCallStatus,
    pub summary: String,
    pub agent_label: Option<String>,
}

/// Returns the latest managed-child metadata represented by a timeline row.
/// Provider-native collaboration rows deliberately return `None` because they
/// do not carry a durable child session identity.
pub fn timeline_row_delegation(
    row: &TimelineRow,
    items: &[TimelineItem],
) -> Option<TimelineDelegationProjection> {
    if row.kind != TimelineRowKind::Collaboration {
        return None;
    }
    let item = items
        .iter()
        .filter(|item| row.item_ids.iter().any(|id| id == item.id.as_str()))
        .max_by_key(|item| item.sequence)?;
    let TimelinePayload::Collaboration(collaboration) = &item.payload else {
        return None;
    };
    Some(TimelineDelegationProjection {
        delegation_id: collaboration.delegation_id.clone()?,
        child_session_id: collaboration.child_session_id.clone()?,
        action: collaboration.action.clone(),
        status: collaboration.status,
        summary: collaboration.summary.clone(),
        agent_label: collaboration.agent_label.clone(),
    })
}

pub fn has_managed_child_agent_delegations(items: &[TimelineItem]) -> bool {
    items.iter().any(|item| {
        matches!(
            &item.payload,
            TimelinePayload::Collaboration(collaboration)
                if collaboration.delegation_id.is_some() && collaboration.child_session_id.is_some()
        )
    })
}

impl AgentPlanProjection {
    pub fn completed_step_count(&self) -> usize {
        self.steps
            .iter()
            .filter(|step| step.status == PlanStepStatus::Completed)
            .count()
    }

    pub fn current_step_number(&self) -> usize {
        self.steps
            .iter()
            .position(|step| step.status == PlanStepStatus::Running)
            .or_else(|| {
                self.steps
                    .iter()
                    .position(|step| step.status == PlanStepStatus::Failed)
            })
            .or_else(|| {
                self.steps
                    .iter()
                    .position(|step| step.status == PlanStepStatus::Pending)
            })
            .map(|index| index + 1)
            .unwrap_or(self.steps.len())
    }

    pub fn is_complete(&self) -> bool {
        !self.steps.is_empty()
            && self
                .steps
                .iter()
                .all(|step| step.status == PlanStepStatus::Completed)
    }
}

/// An Agent-predicted next user input tied to the session's newest user turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PredictedSessionInput {
    pub item_id: String,
    pub text: String,
}

/// Extracts the latest Agent-predicted next user input tied to the session's
/// newest user message.
///
/// Tying each prediction notice to its turn's user message item id expires old
/// suggestions automatically as soon as the user sends a new message.
pub fn predicted_session_input_from_items(items: &[TimelineItem]) -> Option<PredictedSessionInput> {
    let latest_user_id = items
        .iter()
        .filter(|item| item.kind == TimelineItemKind::UserMessage)
        .max_by_key(|item| item.sequence)
        .map(|item| item.id.as_str())?;

    items
        .iter()
        .filter_map(|item| {
            let TimelinePayload::SystemNotice(notice) = &item.payload else {
                return None;
            };
            let target = item
                .provider_correlation_id
                .as_deref()?
                .strip_prefix(vibex_core::VIBEX_USE_PREDICTED_INPUT_CORRELATION_PREFIX)?;
            if target != latest_user_id {
                return None;
            }
            let text = notice.message.trim();
            (!text.is_empty()).then(|| {
                (
                    item.sequence,
                    PredictedSessionInput {
                        item_id: item.id.to_string(),
                        text: text.to_string(),
                    },
                )
            })
        })
        .max_by_key(|(sequence, _)| *sequence)
        .map(|(_, prediction)| prediction)
}

pub fn current_agent_plan(items: &[TimelineItem]) -> Option<AgentPlanProjection> {
    let turn_anchor_sequence = items
        .iter()
        .rev()
        .find(|item| item.kind == TimelineItemKind::UserMessage)
        .map(|item| item.sequence)
        .unwrap_or_default();

    items
        .iter()
        .rev()
        .take_while(|item| item.sequence > turn_anchor_sequence)
        .find_map(|item| {
            let (title, steps) = match &item.payload {
                TimelinePayload::Plan(plan) => (&plan.title, &plan.steps),
                TimelinePayload::TodoUpdate(todo) => (&todo.title, &todo.items),
                _ => return None,
            };
            (!steps.is_empty()).then(|| AgentPlanProjection {
                sequence: item.sequence,
                turn_anchor_sequence,
                title: title.clone(),
                steps: steps.clone(),
            })
        })
}

/// The goal state a session timeline currently stands on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveGoal {
    pub goal: GoalSnapshot,
    /// Control vocabulary the live adapter advertised with this snapshot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<GoalAction>,
}

/// Latest goal recorded on a session timeline, or `None` when the session has
/// no goal or the provider cleared it.
///
/// Goal changes are event-sourced timeline items; the composer goal bar folds
/// them last-wins instead of reading a mutable session field.
pub fn current_active_goal(items: &[TimelineItem]) -> Option<ActiveGoal> {
    for item in items.iter().rev() {
        let TimelinePayload::Goal(payload) = &item.payload else {
            continue;
        };
        match payload.change {
            GoalChangeKind::Snapshot => {
                return payload.goal.clone().map(|goal| ActiveGoal {
                    goal,
                    actions: payload.actions.clone(),
                });
            }
            GoalChangeKind::Cleared => return None,
            GoalChangeKind::ControlRequested | GoalChangeKind::ControlFailed => continue,
        }
    }
    None
}

pub fn active_collaborations(items: &[TimelineItem]) -> Vec<ActiveCollaborationProjection> {
    let mut latest_by_identity = BTreeMap::<String, ActiveCollaborationProjection>::new();
    for item in items {
        let TimelinePayload::Collaboration(collaboration) = &item.payload else {
            continue;
        };
        let identity = item.provider_correlation_id.clone().unwrap_or_else(|| {
            format!(
                "{}:{}",
                collaboration.action,
                collaboration.agent_label.as_deref().unwrap_or_default()
            )
        });
        let started_at_ms = latest_by_identity
            .get(&identity)
            .map_or(item.timestamp_ms, |previous| previous.started_at_ms);
        latest_by_identity.insert(
            identity,
            ActiveCollaborationProjection {
                sequence: item.sequence,
                action: collaboration.action.clone(),
                status: collaboration.status,
                summary: collaboration.summary.clone(),
                agent_label: collaboration.agent_label.clone(),
                started_at_ms,
            },
        );
    }
    let mut active = latest_by_identity
        .into_values()
        .filter(|collaboration| {
            matches!(
                collaboration.status,
                vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
            )
        })
        .collect::<Vec<_>>();
    active.sort_by_key(|collaboration| collaboration.sequence);
    active
}

/// Concatenates the trailing run of streaming reasoning deltas. Agents emit
/// thought chunks as individual timeline items, so the in-flight status is the
/// accumulated run rather than the most recent fragment; joining the deltas
/// keeps the pending indicator stable while a thinking stream grows.
///
/// Only the leading whitespace is trimmed: the tail has to stay verbatim so a
/// consumer can extend the accumulation by appending the next chunk instead of
/// rescanning the whole run, which is what keeps thinking streams off a
/// quadratic reprojection path.
fn accumulated_streaming_reasoning(items: &[&TimelineItem]) -> Option<String> {
    let mut chunks: Vec<&str> = Vec::new();
    for item in items.iter().rev() {
        // A subagent's thinking is its own; it is drawn under its subagent,
        // never as what the turn itself is thinking.
        if item.subagent_parent_ref().is_some() {
            continue;
        }
        match &item.payload {
            TimelinePayload::Reasoning(reasoning) if !reasoning.is_final => {
                chunks.push(&reasoning.text);
            }
            _ => break,
        }
    }
    let accumulated = chunks.into_iter().rev().collect::<String>();
    let accumulated = accumulated.trim_start();
    (!accumulated.trim_end().is_empty()).then(|| accumulated.to_string())
}

/// The wall-clock anchor a projected turn counts its "worked for" time from.
///
/// Timeline items carry the authoritative start. A turn without a usable one —
/// the synthesized pending turn before its first item lands, or an item that
/// never got a timestamp — anchors to the moment the projection is built.
/// Keeping the epoch (`0`) here made a brand-new session flash a pending header
/// reading "worked for 497217h", which is just the current time minus 1970.
fn turn_started_at_ms(timestamp_ms: Option<i64>) -> i64 {
    timestamp_ms
        .filter(|timestamp_ms| *timestamp_ms > 0)
        .unwrap_or_else(unix_timestamp_ms)
}

pub fn timeline_conversation_turns(
    items: &[TimelineItem],
    session_state: Option<AgentSessionState>,
    pending_turn_active: bool,
) -> Vec<TimelineConversationTurn> {
    timeline_conversation_turns_with_reasoning_mode(
        items,
        session_state,
        pending_turn_active,
        ReasoningDisplayMode::LatestAtBottom,
    )
}

/// Projects conversation turns with an explicit reasoning presentation mode.
/// The legacy `timeline_conversation_turns` adapter intentionally retains the
/// compact bottom-indicator behavior for callers that do not have a UI
/// preference available.
pub fn timeline_conversation_turns_with_reasoning_mode(
    items: &[TimelineItem],
    session_state: Option<AgentSessionState>,
    pending_turn_active: bool,
    reasoning_display_mode: ReasoningDisplayMode,
) -> Vec<TimelineConversationTurn> {
    timeline_conversation_turns_with_leading_turn_start(
        items,
        session_state,
        pending_turn_active,
        reasoning_display_mode,
        None,
    )
}

/// Projects conversation turns, dating the leading one from the read that cut
/// the window rather than from the rows that survived the cut.
///
/// A window is cut from its newest end, so the turn it opens inside holds only
/// that turn's tail: the projection's own anchor — the turn's user item, or its
/// first response item — is below the window, and a header built from whatever
/// row did survive the cut would count from the middle of the turn and move
/// every time a page landed. `leading_turn_start` is that turn's own first row,
/// as the read that produced the window found it; it is `None` when the window
/// opens on a turn boundary, which is the ordinary case.
pub fn timeline_conversation_turns_with_leading_turn_start(
    items: &[TimelineItem],
    session_state: Option<AgentSessionState>,
    pending_turn_active: bool,
    reasoning_display_mode: ReasoningDisplayMode,
    leading_turn_start: Option<TimelineTurnStart>,
) -> Vec<TimelineConversationTurn> {
    let visible_items = items
        .iter()
        .filter(|item| {
            if item.kind == TimelineItemKind::SystemNotice
                && !vibex_core::is_agent_initiated_turn_notice(item)
            {
                return false;
            }
            match &item.payload {
                TimelinePayload::UserMessage(message) => {
                    !vibex_core::is_hidden_system_user_message(message)
                }
                TimelinePayload::AgentMessage(message) => {
                    !vibex_core::is_bot_quiet_reply(&message.text)
                }
                _ => true,
            }
        })
        .collect::<Vec<_>>();
    let mut rows_by_turn = BTreeMap::<String, Vec<TimelineRow>>::new();
    for row in timeline_rows_from_refs(&visible_items) {
        if let Some(turn_id) = row.turn_id.clone() {
            rows_by_turn.entry(turn_id).or_default().push(row);
        }
    }
    let grouped_turns = crate::timeline::timeline_turn_refs(visible_items.iter().copied());
    let last_turn_index = grouped_turns.len().checked_sub(1);
    let provider_turn_finished = matches!(
        session_state,
        Some(
            AgentSessionState::Idle
                | AgentSessionState::Error
                | AgentSessionState::Closed
                | AgentSessionState::Archived
        )
    );
    let mut turns = grouped_turns
        .into_iter()
        .enumerate()
        .map(|(index, turn)| {
            let turn_id = turn
                .user_item
                .as_ref()
                .map(|item| format!("turn:{}", item.id))
                .or_else(|| {
                    turn.response_items
                        .first()
                        .map(|item| format!("turn:continuation:{}", item.id))
                })
                .unwrap_or_else(|| format!("turn:{index}"));
            let mut turn_rows = rows_by_turn.remove(&turn_id).unwrap_or_default();
            let user_row_index = turn_rows
                .iter()
                .position(|row| row.kind == TimelineRowKind::UserMessage);
            let user_row = user_row_index.map(|row_index| turn_rows.remove(row_index));
            let runtime_attribution = consistent_row_runtime_attribution(&turn_rows);
            let provider_finished_for_turn =
                provider_turn_finished && last_turn_index == Some(index);
            // A turn that a later turn already follows is finished for display
            // purposes even when it never produced a terminal item: the user
            // steered a queued message into it, or interrupted it to resend.
            // Only the last turn can still be live, so anything before it must
            // stop streaming, stop counting time, and drop its live indicator.
            let superseded = last_turn_index.is_some_and(|last| index < last);
            let settled_for_turn = provider_finished_for_turn || superseded;
            let conclusion_item =
                find_conversation_turn_conclusion(&turn.response_items, provider_finished_for_turn);
            let conclusion_item_id = conclusion_item.map(|item| item.id.to_string());
            let conclusion_row_index = conclusion_item_id.as_ref().and_then(|conclusion_id| {
                turn_rows
                    .iter()
                    .position(|row| row.item_ids.iter().any(|item_id| item_id == conclusion_id))
            });
            let mut conclusion_row =
                conclusion_row_index.map(|row_index| turn_rows.remove(row_index));
            if let Some(row) = conclusion_row.as_mut() {
                row.conclusion = true;
                if settled_for_turn {
                    row.streaming = false;
                }
            }
            let live_status = accumulated_streaming_reasoning(&turn.response_items);
            let trailing_reasoning_item_ids = turn
                .response_items
                .iter()
                .rev()
                .take_while(|item| {
                    matches!(
                        &item.payload,
                        TimelinePayload::Reasoning(reasoning) if !reasoning.is_final
                    )
                })
                .map(|item| item.id.to_string())
                .collect::<BTreeSet<_>>();
            let final_agent_item_ids = turn
                .response_items
                .iter()
                .filter(|item| is_final_agent_message(item))
                .map(|item| item.id.to_string())
                .collect::<BTreeSet<_>>();
            let has_terminal_response = turn
                .response_items
                .iter()
                .any(|item| is_final_agent_message(item) || is_turn_boundary_error(item));
            let complete = has_terminal_response || provider_finished_for_turn;
            if reasoning_display_mode == ReasoningDisplayMode::Timeline {
                for row in &mut turn_rows {
                    if row.kind == TimelineRowKind::Reasoning {
                        row.streaming = !complete
                            && !superseded
                            && row
                                .item_ids
                                .iter()
                                .any(|item_id| trailing_reasoning_item_ids.contains(item_id));
                    }
                }
            }
            // A subagent's thinking never reaches the turn's live status, so
            // its rows stay, under its card, whatever the display mode.
            turn_rows.retain(|row| {
                !(reasoning_display_mode == ReasoningDisplayMode::LatestAtBottom
                    && row.kind == TimelineRowKind::Reasoning
                    && row.streaming
                    && row.subagent_parent_ref.is_none())
                    && row.kind != TimelineRowKind::PermissionResolution
                    && row.kind != TimelineRowKind::ElicitationResolution
                    && row.kind != TimelineRowKind::UiSurfaceAction
                    && !matches!(
                        row.kind,
                        TimelineRowKind::Plan | TimelineRowKind::TodoUpdate
                    )
                    && !row
                        .item_ids
                        .iter()
                        .any(|item_id| final_agent_item_ids.contains(item_id))
            });
            if settled_for_turn {
                for row in &mut turn_rows {
                    if row.kind == TimelineRowKind::AgentMessage {
                        row.streaming = false;
                    }
                }
            }
            if complete || superseded {
                for row in &mut turn_rows {
                    if row.kind == TimelineRowKind::Reasoning && row.subagent_parent_ref.is_some() {
                        row.streaming = false;
                    }
                }
            }
            // A message a provider narrates as chunks is one body to the reader.
            //
            // The chunks are separate durable rows: a provider gives a whole
            // batch of them one sequence, and thinking rows interleave between
            // them — rows a display mode may have just dropped. Folding only
            // what was adjacent before that drop therefore still showed the
            // stream's own boundaries: one short line per chunk, sometimes cut
            // mid-word. The run is folded again here, over what the reader will
            // actually see, and only when both rows are the same kind of message
            // and the later one carries the same sequence, which is the shape a
            // provider's own chunking leaves behind.
            let mut coalesced: Vec<TimelineRow> = Vec::with_capacity(turn_rows.len());
            for row in turn_rows {
                let merges = coalesced.last().is_some_and(|previous: &TimelineRow| {
                    previous.kind == TimelineRowKind::AgentMessage
                        && row.kind == TimelineRowKind::AgentMessage
                        && previous.conclusion == row.conclusion
                        && previous.last_sequence == row.first_sequence
                        && previous.runtime_attribution == row.runtime_attribution
                        && previous.subagent_parent_ref == row.subagent_parent_ref
                });
                if merges && let Some(previous) = coalesced.last_mut() {
                    previous.body.push_str(&row.body);
                    previous.last_sequence = row.last_sequence.max(previous.last_sequence);
                    previous.streaming = previous.streaming || row.streaming;
                    for item_id in &row.item_ids {
                        record_row_item_id(&mut previous.item_ids, item_id);
                    }
                    continue;
                }
                coalesced.push(row);
            }
            let turn_rows = coalesced;

            // The rows arrive already folded by `timeline_rows_from_refs`: a
            // run of updates for one operation is one row before any client
            // sees it, so a turn only has to order what it is given.
            let process_activity_groups = timeline_process_activity_groups(&turn_rows);
            let process_activity_groups_with_commands =
                timeline_process_activity_groups_with_commands(&turn_rows);
            let process_activity_groups_with_file_operations =
                timeline_process_activity_groups_with_file_operations(&turn_rows);
            let process_activity_groups_with_commands_and_file_operations =
                timeline_process_activity_groups_with_commands_and_file_operations(&turn_rows);
            let live_status = (!complete && !superseded).then_some(live_status).flatten();
            // A turn starts at its user item, and a continuation at its first
            // response item. A legacy item may carry no timestamp at all, so
            // take the first one that can actually anchor the header.
            let started_at_ms = turn_started_at_ms(
                [turn.user_item, turn.response_items.first().copied()]
                    .into_iter()
                    .flatten()
                    .map(|item| item.timestamp_ms)
                    .find(|timestamp_ms| *timestamp_ms > 0),
            );
            let ended_at_ms = if complete {
                turn.response_items
                    .last()
                    .map(|item| item.timestamp_ms)
                    .or_else(|| conclusion_item.map(|item| item.timestamp_ms))
            } else {
                conclusion_item
                    .map(|item| item.timestamp_ms)
                    .or_else(|| turn.response_items.last().map(|item| item.timestamp_ms))
            };
            TimelineConversationTurn {
                id: turn_id,
                user_row,
                process_rows: turn_rows,
                process_activity_groups,
                process_activity_groups_with_commands,
                process_activity_groups_with_file_operations,
                process_activity_groups_with_commands_and_file_operations,
                live_status,
                conclusion_row,
                runtime_attribution,
                complete,
                superseded,
                failed: turn.failed,
                pending_permission: !turn.pending_permission_ids.is_empty(),
                item_count: usize::from(turn.user_item.is_some()) + turn.response_items.len(),
                started_at_ms,
                ended_at_ms,
                subagent_rows: BTreeMap::new(),
            }
        })
        .collect::<Vec<_>>();

    // The leading turn has no opening row to count from — that is what a window
    // cut inside a turn means — so its header is dated from the read that cut
    // it. Only the first turn can be that one, and only while it is missing its
    // own first row; once the rows below the window are read back in, the row
    // itself supplies the same anchor, so the number does not move.
    if let Some(head) = leading_turn_start
        && let Some(leading) = turns.first_mut()
        && leading.user_row.is_none()
        && head.timestamp_ms > 0
    {
        leading.started_at_ms = leading.started_at_ms.min(head.timestamp_ms);
    }

    let last_turn = turns.last();
    let should_show_pending_turn = session_state == Some(AgentSessionState::Running)
        && (turns.is_empty()
            || (pending_turn_active && last_turn.is_some_and(|turn| turn.complete && turn.failed)));
    if should_show_pending_turn {
        let last_item = visible_items.last().copied();
        turns.push(TimelineConversationTurn {
            id: format!(
                "turn:pending:{}",
                last_item
                    .map(|item| item.sequence.to_string())
                    .unwrap_or_else(|| "empty".into())
            ),
            user_row: None,
            process_rows: Vec::new(),
            process_activity_groups: Vec::new(),
            process_activity_groups_with_commands: Vec::new(),
            process_activity_groups_with_file_operations: Vec::new(),
            process_activity_groups_with_commands_and_file_operations: Vec::new(),
            live_status: None,
            conclusion_row: None,
            runtime_attribution: None,
            complete: false,
            superseded: false,
            failed: false,
            pending_permission: false,
            item_count: 0,
            // The pending turn owns no items, so it has no item timestamp to
            // start from until its first response arrives.
            started_at_ms: turn_started_at_ms(last_item.map(|item| item.timestamp_ms)),
            ended_at_ms: None,
            subagent_rows: BTreeMap::new(),
        });
    }
    turns
}

/// How deep subagent cards nest: a subagent's subagent is one level more. A
/// row whose chain of launches runs deeper stays among the turn's own rows.
pub const SUBAGENT_NESTING_LIMIT: usize = 8;

/// Moves each subagent's rows under the row that launched it.
///
/// A row whose [`TimelineRow::subagent_parent_ref`] names a launching row of
/// the same turn leaves `process_rows` for [`TimelineConversationTurn::subagent_rows`],
/// and the activity groups are recomputed over what stays. A subagent's own
/// subagents nest the same way, one level per launch. A row whose launcher is
/// not in the turn (a resumed subagent, a window cut above the launch) stays
/// where it is, so nothing the timeline holds is ever hidden. The same holds
/// for a launch that names itself or its own descendant as its parent: such a
/// chain never reaches a card the turn draws, so its rows stay in place.
pub fn nest_subagent_rows(turn: &mut TimelineConversationTurn) {
    // Each launch's reference and the subagent that launched it, if any.
    let mut launchers = BTreeMap::<String, Option<String>>::new();
    for row in turn
        .process_rows
        .iter()
        .chain(turn.conclusion_row.iter())
        .chain(turn.subagent_rows.values().flatten())
    {
        if let Some(subagent_ref) = row.subagent_ref.as_ref() {
            launchers
                .entry(subagent_ref.clone())
                .or_insert_with(|| row.subagent_parent_ref.clone());
        }
    }
    // A launch is drawn when its chain of parents ends at the main
    // conversation without a loop and within the nesting the desktop draws.
    let drawn = |subagent_ref: &str| {
        let mut current = subagent_ref;
        let mut seen = BTreeSet::new();
        loop {
            if !seen.insert(current) || seen.len() > SUBAGENT_NESTING_LIMIT {
                return false;
            }
            match launchers.get(current) {
                Some(Some(parent)) if launchers.contains_key(parent) => current = parent,
                Some(_) => return true,
                None => return false,
            }
        }
    };
    let nests_under = |row: &TimelineRow| {
        row.subagent_parent_ref
            .as_deref()
            .filter(|parent| drawn(parent))
            .map(str::to_string)
    };
    if launchers.is_empty()
        || !turn
            .process_rows
            .iter()
            .any(|row| nests_under(row).is_some())
    {
        return;
    }
    let rows = std::mem::take(&mut turn.process_rows);
    for row in rows {
        match nests_under(&row) {
            Some(parent) => {
                turn.subagent_rows.entry(parent).or_default().push(row);
            }
            _ => turn.process_rows.push(row),
        }
    }
    turn.process_activity_groups = timeline_process_activity_groups(&turn.process_rows);
    turn.process_activity_groups_with_commands =
        timeline_process_activity_groups_with_commands(&turn.process_rows);
    turn.process_activity_groups_with_file_operations =
        timeline_process_activity_groups_with_file_operations(&turn.process_rows);
    turn.process_activity_groups_with_commands_and_file_operations =
        timeline_process_activity_groups_with_commands_and_file_operations(&turn.process_rows);
}

/// The newest timeline item behind `row`, found by sequence in `items`, which
/// is in sequence order like every timeline window.
fn timeline_row_newest_item<'a>(
    row: &TimelineRow,
    items: &'a [TimelineItem],
) -> Option<&'a TimelineItem> {
    let end = items.partition_point(|item| item.sequence <= row.last_sequence);
    items[..end]
        .iter()
        .rev()
        .take_while(|item| item.sequence >= row.first_sequence)
        .find(|item| {
            row.item_ids
                .iter()
                .any(|id| id.as_str() == item.id.as_str())
        })
}

const COMMAND_DESCRIPTION_INPUT_KEYS: &[&str] = &[
    "description",
    "Description",
    "toolSummary",
    "tool_summary",
    "toolAction",
    "tool_action",
];

const COMMAND_DESCRIPTION_META_KEYS: &[&str] =
    &["description", "tool_summary", "tool_action", "prompt"];

/// Human-readable intent description carried alongside an invocation, if any.
///
/// Agents attach a short intent summary either inside `raw_input` (e.g.
/// Claude/DeepSeek `description`, Antigravity `toolSummary`/`toolAction`) or in
/// `raw_extension.meta` (`description`/`prompt`).
pub fn extension_description(
    raw_extension: Option<&AgentEventRawExtension>,
    fallback_input: Option<&str>,
) -> Option<String> {
    if let Some(description) = input_json_string(
        raw_extension,
        fallback_input,
        COMMAND_DESCRIPTION_INPUT_KEYS,
    ) {
        return Some(description);
    }
    let meta = &raw_extension?.meta;
    COMMAND_DESCRIPTION_META_KEYS.iter().find_map(|key| {
        meta.get(*key)
            .map(String::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    })
}

/// Human-readable intent description carried alongside a command execution, if any.
pub fn command_description(command: &CommandPayload) -> Option<String> {
    extension_description(command.raw_extension.as_ref(), None)
        .map(|description| single_line_whitespace(&description))
        .filter(|description| !description.is_empty())
}

fn input_json_string(
    raw_extension: Option<&AgentEventRawExtension>,
    fallback_input: Option<&str>,
    keys: &[&str],
) -> Option<String> {
    let candidates = [
        raw_extension.and_then(|extension| extension.raw_input.as_deref()),
        raw_extension
            .and_then(|extension| extension.full_detail.as_deref())
            .and_then(|detail| detail.raw_input.as_deref()),
        fallback_input,
    ];
    for source in candidates.into_iter().flatten() {
        if source.trim().is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(source) else {
            continue;
        };
        if let Some(found) = keys.iter().find_map(|key| {
            value
                .get(*key)?
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        }) {
            return Some(found);
        }
    }
    None
}

fn single_line_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_command_tool_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.starts_with("mcp__") {
        return false;
    }
    let normalized = trimmed.to_ascii_lowercase();
    let bare = normalized
        .strip_prefix("client_")
        .or_else(|| normalized.strip_prefix("acp_"))
        .or_else(|| normalized.strip_prefix("developer__"))
        .unwrap_or(normalized.as_str());
    matches!(
        bare,
        "command"
            | "command_execution"
            | "execute"
            | "exec"
            | "exec_command"
            | "execute_code"
            | "shell"
            | "shell_command"
            | "run_shell_command"
            | "run_command"
            | "terminal"
            | "bash"
            | "powershell"
    )
}

fn is_command_tool_call(tool: &ToolCallPayload) -> bool {
    is_command_tool_name(&tool.tool_name)
        || tool
            .raw_extension
            .as_ref()
            .and_then(|extension| extension.meta.get(vibex_core::CLAUDE_TOOL_NAME_META_KEY))
            .is_some_and(|name| is_command_tool_name(name))
}

fn is_command_activity_row(row: &TimelineRow, items: &[TimelineItem]) -> bool {
    if row.kind == TimelineRowKind::Command {
        return true;
    }
    timeline_row_newest_item(row, items).is_some_and(|item| match &item.payload {
        TimelinePayload::Command(_) => true,
        TimelinePayload::ToolCall(tool) => is_command_tool_call(tool),
        _ => false,
    })
}

fn fallback_activity_label(primary: &str, row_title: &str) -> Option<String> {
    let primary = primary.trim();
    if !primary.is_empty() {
        return Some(primary.to_string());
    }
    let title = row_title.trim();
    (!title.is_empty()).then(|| title.to_string())
}

/// What a reader calls the activity `row` stands for: the tool call's own
/// title, the command's intent description, the file, rather than the
/// provider's tool kind or a raw shell command line.
///
/// Command rows (and command-executing tool calls) return their human-readable
/// description when present and an empty string otherwise, so raw shell lines
/// do not surface in compact status bars.
pub fn timeline_row_activity_label(row: &TimelineRow, items: &[TimelineItem]) -> String {
    let label = match timeline_row_newest_item(row, items).map(|item| &item.payload) {
        Some(TimelinePayload::Command(command)) => command_description(command),
        Some(TimelinePayload::ToolCall(tool)) if is_command_tool_call(tool) => {
            extension_description(tool.raw_extension.as_ref(), tool.input_summary.as_deref())
                .map(|description| single_line_whitespace(&description))
                .filter(|description| !description.is_empty())
        }
        Some(TimelinePayload::ToolCall(tool)) => fallback_activity_label(&tool.summary, &row.title),
        Some(TimelinePayload::FileOperation(file)) => {
            fallback_activity_label(&file.summary, &row.title)
        }
        Some(TimelinePayload::WebSearch(search)) => {
            fallback_activity_label(&search.query, &row.title)
        }
        Some(TimelinePayload::Collaboration(collaboration)) => {
            fallback_activity_label(&collaboration.summary, &row.title)
        }
        _ if row.kind == TimelineRowKind::Command => None,
        _ => fallback_activity_label("", &row.title),
    };
    label
        .map(|label| {
            label
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(160)
                .collect()
        })
        .unwrap_or_default()
}

/// What a subagent card states about its subagent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubagentCardFacts {
    /// The subagent type (`Explore`, a custom agent's name, ...).
    pub subagent_type: Option<String>,
    /// What the main conversation asked it to do.
    pub description: Option<String>,
    /// Totals Claude Code reported when the subagent finished.
    pub total_tokens: Option<u64>,
    pub duration_ms: Option<u64>,
    pub tool_use_count: Option<u64>,
    /// Calls the turn shows under the card so far.
    pub nested_tool_count: usize,
    /// The newest nested row, for a running card's "current step".
    pub current_step: Option<String>,
}

/// Reads the facts of the subagent `row` launched, from its timeline items and
/// the rows nested under it.
pub fn subagent_card_facts(
    row: &TimelineRow,
    items: &[TimelineItem],
    nested: &[TimelineRow],
) -> SubagentCardFacts {
    let launch_item = timeline_row_newest_item(row, items);
    let meta = |key: &str| launch_item.and_then(|item| item.event_meta_value(key));
    let number = |key: &str| meta(key).and_then(|value| value.parse::<u64>().ok());
    let launch_tool = launch_item.and_then(|item| match &item.payload {
        TimelinePayload::ToolCall(tool) => Some(tool),
        _ => None,
    });
    // A long prompt cuts the recorded input short of valid JSON; the call's
    // title and the scalar type key still name the subagent then.
    let raw_input = launch_tool
        .and_then(|tool| tool.raw_extension.as_ref())
        .and_then(|extension| extension.raw_input.as_deref())
        .and_then(|input| serde_json::from_str::<serde_json::Value>(input).ok());
    let input_text = |key: &str| {
        raw_input
            .as_ref()
            .and_then(|input| input.get(key))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let tool_rows = nested
        .iter()
        .filter(|nested| is_subagent_tool_row(nested.kind))
        .count();
    SubagentCardFacts {
        subagent_type: meta(vibex_core::CLAUDE_SUBAGENT_TYPE_META_KEY)
            .map(str::to_string)
            .or_else(|| input_text("subagent_type")),
        description: input_text("description").or_else(|| {
            launch_tool
                .map(|tool| tool.summary.trim())
                .filter(|summary| !summary.is_empty())
                .map(str::to_string)
        }),
        total_tokens: number(vibex_core::CLAUDE_AGENT_TOTAL_TOKENS_META_KEY),
        duration_ms: number(vibex_core::CLAUDE_AGENT_DURATION_MS_META_KEY),
        tool_use_count: number(vibex_core::CLAUDE_AGENT_TOOL_USE_COUNT_META_KEY),
        nested_tool_count: tool_rows,
        current_step: nested
            .iter()
            .rev()
            .find(|nested| is_subagent_tool_row(nested.kind))
            .map(|nested| timeline_row_activity_label(nested, items))
            .filter(|title| !title.trim().is_empty()),
    }
}

/// Whether `row` is a row of the session's background task list (see
/// [`vibex_core::BACKGROUND_TASK_COLLABORATION_ACTION`]). Such a row stays
/// open while its work runs, which is not what the turn itself is doing.
fn is_background_task_row(row: &TimelineRow, items: &[TimelineItem]) -> bool {
    row.kind == TimelineRowKind::Collaboration
        && timeline_row_newest_item(row, items).is_some_and(|item| {
            matches!(
                &item.payload,
                TimelinePayload::Collaboration(collaboration)
                    if collaboration.action == vibex_core::BACKGROUND_TASK_COLLABORATION_ACTION
            )
        })
}

fn is_subagent_tool_row(kind: TimelineRowKind) -> bool {
    matches!(
        kind,
        TimelineRowKind::ToolCall
            | TimelineRowKind::Command
            | TimelineRowKind::FileOperation
            | TimelineRowKind::WebSearch
            | TimelineRowKind::Collaboration
            | TimelineRowKind::ImageGeneration
    )
}

/// What a running turn is waiting on, in priority order.
///
/// One reason for every surface: the request a person has to answer first,
/// then a retry, then the subagents and background agents holding the turn
/// open, then the tool that is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnWaitReason {
    /// A permission card is waiting for an answer.
    Approval { title: String },
    /// The provider is waiting to retry a model request.
    Retry { title: String, detail: String },
    /// Subagents of this turn are still working.
    Subagents { count: usize, latest: String },
    /// Work the Agent sent to the background holds the turn open.
    BackgroundTasks { count: usize, latest: String },
    /// A tool call is running.
    Tool { title: String },
}

/// The one reason a running `turn` is still open, if the timeline says.
///
/// `background_tasks` reads the session's running background-task rows (see
/// [`active_collaborations`]); it is only called when nothing in the turn
/// itself is running, which is how a turn held open by background subagents
/// reads. The turn's own background-task rows never count as a running tool,
/// and running shell commands are omitted so neither command descriptions nor
/// raw command lines appear in the status bar above the composer.
pub fn turn_wait_reason(
    turn: &TimelineConversationTurn,
    items: &[TimelineItem],
    background_tasks: impl FnOnce() -> Vec<ActiveCollaborationProjection>,
) -> Option<TurnWaitReason> {
    if turn.complete || turn.superseded {
        return None;
    }
    let rows = turn
        .process_rows
        .iter()
        .chain(turn.subagent_rows.values().flatten())
        .collect::<Vec<_>>();
    if turn.pending_permission
        && let Some(row) = rows.iter().rev().find(|row| row.pending_permission)
    {
        if is_command_activity_row(row, items) {
            return None;
        }
        let title = timeline_row_activity_label(row, items);
        return (!title.is_empty()).then_some(TurnWaitReason::Approval { title });
    }
    if let Some(row) = turn
        .process_rows
        .iter()
        .rev()
        .find(|row| row.kind == TimelineRowKind::Retry && row.streaming)
    {
        return Some(TurnWaitReason::Retry {
            title: row.title.clone(),
            detail: row.body.clone(),
        });
    }
    let running_subagents = turn
        .process_rows
        .iter()
        .filter(|row| row.subagent_ref.is_some() && row.streaming)
        .collect::<Vec<_>>();
    if let Some(latest) = running_subagents.last() {
        return Some(TurnWaitReason::Subagents {
            count: running_subagents.len(),
            latest: timeline_row_activity_label(latest, items),
        });
    }
    if let Some(row) = turn.process_rows.iter().rev().find(|row| {
        is_subagent_tool_row(row.kind) && row.streaming && !is_background_task_row(row, items)
    }) {
        if is_command_activity_row(row, items) {
            return None;
        }
        let title = timeline_row_activity_label(row, items);
        return (!title.is_empty()).then_some(TurnWaitReason::Tool { title });
    }
    // Background work only explains a turn that shows nothing else going on:
    // while the model writes or thinks, that is what the turn is doing.
    let busy = turn.live_status.is_some()
        || turn
            .conclusion_row
            .as_ref()
            .is_some_and(|row| row.streaming)
        || turn
            .process_rows
            .iter()
            .any(|row| row.streaming && !is_background_task_row(row, items));
    if busy {
        return None;
    }
    let background_tasks = background_tasks();
    let held_by = background_tasks
        .iter()
        .filter(|task| task.action == vibex_core::BACKGROUND_TASK_COLLABORATION_ACTION)
        .collect::<Vec<_>>();
    held_by
        .last()
        .map(|latest| TurnWaitReason::BackgroundTasks {
            count: held_by.len(),
            latest: latest.summary.clone(),
        })
}

pub fn timeline_process_activity_groups(rows: &[TimelineRow]) -> Vec<TimelineProcessActivityGroup> {
    timeline_process_activity_groups_matching(rows, false, false)
}

pub fn timeline_process_activity_groups_with_commands(
    rows: &[TimelineRow],
) -> Vec<TimelineProcessActivityGroup> {
    timeline_process_activity_groups_matching(rows, true, false)
}

pub fn timeline_process_activity_groups_with_file_operations(
    rows: &[TimelineRow],
) -> Vec<TimelineProcessActivityGroup> {
    timeline_process_activity_groups_matching(rows, false, true)
}

pub fn timeline_process_activity_groups_with_commands_and_file_operations(
    rows: &[TimelineRow],
) -> Vec<TimelineProcessActivityGroup> {
    timeline_process_activity_groups_matching(rows, true, true)
}

fn timeline_process_activity_groups_matching(
    rows: &[TimelineRow],
    include_commands: bool,
    include_file_operations: bool,
) -> Vec<TimelineProcessActivityGroup> {
    let mut groups = Vec::new();
    let mut group_start = None;

    for (index, row) in rows.iter().enumerate() {
        // A subagent's launch is its own card, like a managed child's, and is
        // never folded into a run of tool lines.
        if (is_process_activity_row(row.kind)
            && !row.id.starts_with("delegation:")
            && row.subagent_ref.is_none())
            || (include_commands && row.kind == TimelineRowKind::Command)
            || (include_file_operations && row.kind == TimelineRowKind::FileOperation)
        {
            group_start.get_or_insert(index);
            continue;
        }
        if let Some(start_row) = group_start.take()
            && index.saturating_sub(start_row) > 1
        {
            groups.push(TimelineProcessActivityGroup {
                id: format!("activity-group:{}", rows[start_row].id),
                start_row,
                end_row: index,
            });
        }
    }

    if let Some(start_row) = group_start
        && rows.len().saturating_sub(start_row) > 1
    {
        groups.push(TimelineProcessActivityGroup {
            id: format!("activity-group:{}", rows[start_row].id),
            start_row,
            end_row: rows.len(),
        });
    }

    groups
}

fn is_process_activity_row(kind: TimelineRowKind) -> bool {
    matches!(
        kind,
        TimelineRowKind::ToolCall
            | TimelineRowKind::WebSearch
            | TimelineRowKind::TodoUpdate
            | TimelineRowKind::Collaboration
            | TimelineRowKind::Retry
    )
}

fn consistent_row_runtime_attribution(rows: &[TimelineRow]) -> Option<String> {
    let mut attribution = None::<String>;
    for candidate in rows {
        let Some(candidate) = candidate.runtime_attribution.as_ref() else {
            continue;
        };
        if attribution
            .as_ref()
            .is_some_and(|existing| existing != candidate)
        {
            return None;
        }
        attribution.get_or_insert_with(|| candidate.clone());
    }
    attribution
}

/// Fold the repeated updates of one operation into the row it opened.
///
/// A provider narrates one operation as a run of items — a tool call streams
/// its growing input, a terminal-backed command its output — and every update
/// is its own timeline item. They are one operation, so they are one row: the
/// newest update supplies the text, the row keeps the place and the first
/// sequence it opened at, and every item it stands for stays addressable
/// through `item_ids`. Without this a streamed tool call draws one row per
/// chunk, which is a wall of half-parsed JSON rather than a call.
///
/// The turn is part of the key. Identity is only unique inside one turn, and a
/// later turn may reuse an id (a provider that numbers its calls from one), so
/// a row that belongs to a turn is only ever folded with its own.
fn compact_process_rows(rows: Vec<TimelineRow>, items: &[&TimelineItem]) -> Vec<TimelineRow> {
    // Both tables are keyed by borrowed text: the projection runs on every
    // streaming update over a timeline that can hold tens of thousands of
    // items, and owning a `String` per item per table cost more than the fold
    // that built the rows in the first place.
    let items_by_id = items
        .iter()
        .copied()
        .map(|item| (item.id.as_str(), item))
        .collect::<HashMap<_, _>>();
    let mut compacted = Vec::<TimelineRow>::new();
    let mut index_by_key = HashMap::<(Option<String>, String), usize>::new();
    for mut row in rows {
        let key = row.item_ids.iter().rev().find_map(|item_id| {
            items_by_id
                .get(item_id.as_str())
                .and_then(|item| item.process_compaction_key())
        });
        let Some(key) = key else {
            compacted.push(row);
            continue;
        };
        let scoped_key = (row.turn_id.clone(), key);
        let Some(existing_index) = index_by_key.get(&scoped_key).copied() else {
            index_by_key.insert(scoped_key, compacted.len());
            compacted.push(row);
            continue;
        };
        let existing = &mut compacted[existing_index];
        let mut item_ids = std::mem::take(&mut existing.item_ids);
        for item_id in std::mem::take(&mut row.item_ids) {
            record_row_item_id(&mut item_ids, item_id.as_str());
        }
        row.id = existing.id.clone();
        row.item_ids = item_ids;
        row.first_sequence = existing.first_sequence;
        *existing = row;
    }
    compacted
}

fn find_conversation_turn_conclusion<'a>(
    items: &[&'a TimelineItem],
    provider_turn_finished: bool,
) -> Option<&'a TimelineItem> {
    // An answer that reached the reader is the turn's conclusion even when a
    // boundary error followed it. The error is the reason the turn stopped, not
    // what it produced: naming the error here removed the answer from the turn
    // altogether (every final agent row is dropped from the process rows
    // below), so a turn that answered and then failed showed only its failure.
    // The error remains a process row, where the reader can open it.
    if let Some((_, message)) = select_agent_message(items, true) {
        return Some(message);
    }
    let latest_error = items
        .iter()
        .copied()
        .enumerate()
        .rev()
        .find(|(_, item)| is_turn_boundary_error(item));
    if let Some((_, error)) = latest_error {
        return Some(error);
    }
    let streaming_agent_message = select_streaming_agent_message(items);
    let fallback_agent_message = provider_turn_finished
        .then(|| select_agent_message(items, false))
        .flatten();
    streaming_agent_message
        .or(fallback_agent_message)
        .map(|(_, message)| message)
}

fn select_streaming_agent_message<'a>(
    items: &[&'a TimelineItem],
) -> Option<(usize, &'a TimelineItem)> {
    let (index, item) = items.iter().copied().enumerate().next_back()?;
    matches!(
        item.payload,
        TimelinePayload::AgentMessageDelta(ref delta)
            if delta.phase == Some(AgentMessagePhase::FinalAnswer)
    )
    .then_some((index, item))
}

fn select_agent_message<'a>(
    items: &[&'a TimelineItem],
    final_only: bool,
) -> Option<(usize, &'a TimelineItem)> {
    let candidates = items
        .iter()
        .copied()
        .enumerate()
        .filter_map(|(index, item)| {
            let text = agent_message_text(item)?;
            let eligible = if final_only {
                is_final_agent_message(item)
            } else {
                matches!(
                    item.payload,
                    TimelinePayload::AgentMessageDelta(ref delta)
                        if delta.phase != Some(AgentMessagePhase::Commentary)
                )
            };
            if text.trim().is_empty() || !eligible {
                return None;
            }
            Some((index, item, text))
        })
        .collect::<Vec<_>>();
    let mut selected = candidates.last().copied()?;
    for candidate in candidates.iter().rev().skip(1) {
        let selected_text = selected.2.trim();
        let candidate_text = candidate.2.trim();
        if !candidate_text.is_empty()
            && selected_text.len() > candidate_text.len()
            && selected_text.ends_with(candidate_text)
        {
            selected = *candidate;
        }
    }
    Some((selected.0, selected.1))
}

fn agent_message_text(item: &TimelineItem) -> Option<&str> {
    match &item.payload {
        TimelinePayload::AgentMessageDelta(message) => Some(&message.text_delta),
        TimelinePayload::AgentMessage(message) => Some(&message.text),
        _ => None,
    }
}

fn is_final_agent_message(item: &TimelineItem) -> bool {
    matches!(
        &item.payload,
        TimelinePayload::AgentMessage(message) if message.is_final
    )
}

fn is_turn_boundary_error(item: &TimelineItem) -> bool {
    item.kind == TimelineItemKind::Error && item.provider_correlation_id.is_none()
}

const RECONNECT_PROGRESS_PREFIX: &str = "Reconnecting... ";

fn compact_reconnect_progress_text(text: &str) -> String {
    if !text.contains(RECONNECT_PROGRESS_PREFIX) {
        return text.to_string();
    }

    let mut compacted = String::with_capacity(text.len());
    let mut latest_progress = None;
    for paragraph in text.split_inclusive("\n\n") {
        let content = paragraph.strip_suffix("\n\n").unwrap_or(paragraph);
        if is_reconnect_progress_paragraph(content) {
            latest_progress = Some(paragraph);
            continue;
        }
        if let Some(progress) = latest_progress.take() {
            compacted.push_str(progress);
        }
        compacted.push_str(paragraph);
    }
    if let Some(progress) = latest_progress {
        compacted.push_str(progress);
    }
    compacted
}

fn is_reconnect_progress_paragraph(paragraph: &str) -> bool {
    let Some(counter) = paragraph.trim().strip_prefix(RECONNECT_PROGRESS_PREFIX) else {
        return false;
    };
    let Some((attempt, total)) = counter.split_once('/') else {
        return false;
    };
    let (Ok(attempt), Ok(total)) = (attempt.parse::<u32>(), total.parse::<u32>()) else {
        return false;
    };
    attempt > 0 && attempt <= total
}

/// A merged row only needs stable endpoints. The inclusive sequence range
/// represents intermediate chunks without retaining one heap String per token.
fn record_row_item_id(item_ids: &mut Vec<String>, item_id: &str) {
    match item_ids.len() {
        0 => item_ids.push(item_id.to_string()),
        1 if item_ids[0] != item_id => item_ids.push(item_id.to_string()),
        1 => {}
        _ if item_ids.last().is_none_or(|last| last != item_id) => {
            item_ids.truncate(2);
            item_ids[1] = item_id.to_string();
        }
        _ => {}
    }
}

/// Fold one more item into the row it continues.
///
/// Every merge site closes the row's sequence range over the item it just
/// absorbed, and every one of them moves the row's clock to that item: the two
/// travel together, so they are recorded together.
fn record_row_item(row: &mut TimelineRow, item: &TimelineItem) {
    record_row_item_id(&mut row.item_ids, item.id.as_str());
    row.last_sequence = item.sequence;
    row.timestamp_ms = item.timestamp_ms;
}

pub fn timeline_rows(items: &[TimelineItem]) -> Vec<TimelineRow> {
    let item_refs = items.iter().collect::<Vec<_>>();
    timeline_rows_from_refs(&item_refs)
}

/// The id of one Agent message row, completed by the item that opened it.
///
/// A provider message is not a row. An interleaved thought or tool call ends the
/// row the message's next chunk would have joined, and a chunk and the final
/// answer carry different phases, so one message can open several rows. The
/// correlation id alone therefore names the message and not the row, and row ids
/// are element ids in the clients: two rows sharing one share a single element,
/// which left the later row's Markdown fragments unable to reclaim their shaped
/// text and painted its inline-code backgrounds without their glyphs. The
/// opening item's sequence makes the id unique, and it stays put as the row
/// grows.
fn agent_message_row_id(correlation: &str, item: &TimelineItem) -> String {
    format!("agent:{correlation}:{}", item.sequence)
}

/// The id of one tool-call row.
///
/// A tool call reports more than once — started, progress, completed — and each
/// report is a row of its own, so the call's own id cannot name a row. The
/// sequence of the item that opened the row completes it, for the same reason
/// [`agent_message_row_id`] carries one.
/// A transcript copy of a Claude step the ACP wire already delivered.
///
/// The Claude transcript tail used to re-emit every JSONL record as a tool
/// call: prompts, replies and thinking under synthetic `claude_*` names, and
/// each `tool_use` under its real name with the fixed title
/// "Claude tool call". Only background work is new information.
pub fn is_claude_transcript_echo(tool: &ToolCallPayload) -> bool {
    matches!(
        tool.tool_name.as_str(),
        "claude_prompt" | "claude_message" | "claude_thinking" | "claude_tool"
    ) || tool.summary == "Claude tool call"
}

fn tool_call_row_id(tool_call_id: &str, item: &TimelineItem) -> String {
    format!("tool:{tool_call_id}:{}", item.sequence)
}

/// Whether `item` continues the same speaker as `row`: the main conversation,
/// or one and the same subagent. A subagent's words never fold into the main
/// conversation's row, nor into another subagent's.
fn same_subagent(row: &TimelineRow, item: &TimelineItem) -> bool {
    row.subagent_parent_ref.as_deref() == item.subagent_parent_ref()
}

fn timeline_rows_from_refs(items: &[&TimelineItem]) -> Vec<TimelineRow> {
    let resolved_permission_ids = items
        .iter()
        .filter_map(|item| match &item.payload {
            TimelinePayload::PermissionResolution(resolution) => {
                Some(resolution.request_id.as_str())
            }
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let resolved_elicitation_ids = items
        .iter()
        .filter_map(|item| match &item.payload {
            TimelinePayload::ElicitationResolution(resolution) => {
                Some(resolution.request_id.as_str())
            }
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let settled_ui_surface_ids = items
        .iter()
        .filter_map(|item| match &item.payload {
            TimelinePayload::UiSurfaceAction(action) => Some(action.surface_id.as_str()),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let mut rows = Vec::<TimelineRow>::new();
    for item in items.iter().copied() {
        let correlation = item
            .correlation_id
            .as_ref()
            .map(ToString::to_string)
            .or_else(|| item.provider_correlation_id.clone());
        match &item.payload {
            TimelinePayload::AgentMessageDelta(delta) => {
                let final_answer = delta.phase == Some(AgentMessagePhase::FinalAnswer);
                let key = correlation
                    .as_deref()
                    .map(|value| agent_message_row_id(value, item))
                    .unwrap_or_else(|| format!("agent-delta:{}", item.id));
                if let Some(previous) = rows.last_mut().filter(|row| {
                    row.kind == TimelineRowKind::AgentMessage
                        && row.streaming
                        && row.conclusion == final_answer
                        && runtime_attribution_is_compatible(row, item)
                        && same_subagent(row, item)
                }) {
                    previous.body.push_str(&delta.text_delta);
                    if delta.text_delta.contains(RECONNECT_PROGRESS_PREFIX) {
                        previous.body = compact_reconnect_progress_text(&previous.body);
                    }
                    record_row_item(previous, item);
                    merge_runtime_attribution(previous, item);
                } else {
                    rows.push(TimelineRow {
                        id: key,
                        kind: TimelineRowKind::AgentMessage,
                        item_ids: vec![item.id.to_string()],
                        turn_id: None,
                        turn_item_count: 0,
                        turn_failed: false,
                        turn_pending_permission: false,
                        conclusion: final_answer,
                        first_sequence: item.sequence,
                        last_sequence: item.sequence,
                        timestamp_ms: item.timestamp_ms,
                        title: "Agent".into(),
                        body: delta.text_delta.clone(),
                        streaming: true,
                        collapsible: false,
                        pending_permission: false,
                        failed: false,
                        runtime_attribution: runtime_attribution(item),
                        file_path: None,
                        subagent_parent_ref: item.subagent_parent_ref().map(str::to_string),
                        subagent_ref: None,
                    });
                }
            }
            TimelinePayload::AgentMessage(message) => {
                if vibex_core::is_bot_quiet_reply(&message.text) {
                    continue;
                }
                let message_text = compact_reconnect_progress_text(&message.text);
                let key = correlation
                    .as_deref()
                    .map(|value| agent_message_row_id(value, item))
                    .unwrap_or_else(|| format!("agent:{}", item.id));
                if let Some(previous) = rows.last_mut().filter(|row| {
                    row.kind == TimelineRowKind::AgentMessage
                        && row.streaming
                        && runtime_attribution_is_compatible(row, item)
                        && same_subagent(row, item)
                }) {
                    previous.body = message_text;
                    record_row_item(previous, item);
                    previous.streaming = !message.is_final;
                    merge_runtime_attribution(previous, item);
                } else {
                    rows.push(simple_row(
                        item,
                        key,
                        TimelineRowKind::AgentMessage,
                        "Agent",
                        message_text,
                        !message.is_final,
                        false,
                    ));
                }
            }
            TimelinePayload::UserMessage(message) => {
                if vibex_core::is_hidden_system_user_message(message) {
                    continue;
                }
                rows.push(simple_row(
                    item,
                    format!("user:{}", item.id),
                    TimelineRowKind::UserMessage,
                    "You",
                    message.text.clone(),
                    false,
                    false,
                ));
            }
            TimelinePayload::Reasoning(reasoning) => {
                if !reasoning.is_final
                    && let Some(previous) = rows.last_mut().filter(|row| {
                        row.kind == TimelineRowKind::Reasoning
                            && row.streaming
                            && runtime_attribution_is_compatible(row, item)
                            && same_subagent(row, item)
                    })
                {
                    previous.body.push_str(&reasoning.text);
                    record_row_item(previous, item);
                    merge_runtime_attribution(previous, item);
                } else {
                    rows.push(simple_row(
                        item,
                        format!("reasoning:{}", item.id),
                        TimelineRowKind::Reasoning,
                        "Reasoning",
                        reasoning.text.clone(),
                        !reasoning.is_final,
                        true,
                    ));
                }
            }
            TimelinePayload::Plan(plan) => rows.push(simple_row(
                item,
                format!("plan:{}", item.id),
                TimelineRowKind::Plan,
                plan.title.clone(),
                plan.steps
                    .iter()
                    .map(|step| format!("{:?}: {}", step.status, step.title))
                    .collect::<Vec<_>>()
                    .join("\n"),
                false,
                true,
            )),
            // Goal state feeds the composer goal bar, not the transcript.
            TimelinePayload::Goal(_) => {}
            // Sessions recorded before the transcript tail stopped echoing
            // the wire keep those copies on disk; they are not drawn.
            TimelinePayload::ToolCall(tool) if is_claude_transcript_echo(tool) => {}
            TimelinePayload::ToolCall(tool) => {
                let mut row = simple_row(
                    item,
                    tool_call_row_id(&tool.tool_call_id, item),
                    TimelineRowKind::ToolCall,
                    tool.tool_name.clone(),
                    tool.output_summary
                        .clone()
                        .or_else(|| tool.input_summary.clone())
                        .unwrap_or_else(|| tool.summary.clone()),
                    matches!(
                        tool.status,
                        vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
                    ),
                    true,
                );
                // A subagent card states how its subagent ended.
                if row.subagent_ref.is_some() {
                    row.failed = tool.status == vibex_core::ToolCallStatus::Failed;
                }
                rows.push(row);
            }
            TimelinePayload::Command(command) => rows.push(simple_row(
                item,
                format!("command:{}", item.id),
                TimelineRowKind::Command,
                command.command.clone(),
                command.output_summary.clone().unwrap_or_default(),
                command.status == vibex_core::CommandStatus::Started,
                true,
            )),
            TimelinePayload::FileOperation(operation) => {
                let mut row = simple_row(
                    item,
                    format!("file:{}", item.id),
                    TimelineRowKind::FileOperation,
                    format!("{:?} {}", operation.operation, operation.path),
                    operation.summary.clone(),
                    false,
                    true,
                );
                row.file_path = Some(operation.path.clone());
                rows.push(row);
            }
            TimelinePayload::WebSearch(search) => rows.push(simple_row(
                item,
                format!("web:{}", item.id),
                TimelineRowKind::WebSearch,
                search.query.clone(),
                search.result_summary.clone().unwrap_or_default(),
                matches!(
                    search.status,
                    vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
                ),
                true,
            )),
            TimelinePayload::TodoUpdate(todo) => rows.push(simple_row(
                item,
                format!("todo:{}", item.id),
                TimelineRowKind::TodoUpdate,
                todo.title.clone(),
                todo.items
                    .iter()
                    .map(|step| format!("{:?}: {}", step.status, step.title))
                    .collect::<Vec<_>>()
                    .join("\n"),
                false,
                true,
            )),
            TimelinePayload::Collaboration(collaboration) => {
                let key = collaboration
                    .delegation_id
                    .as_ref()
                    .map(|id| format!("delegation:{id}"))
                    .unwrap_or_else(|| format!("collaboration:{}", item.id));
                if collaboration.delegation_id.is_some()
                    && let Some(previous) = rows.iter_mut().find(|row| row.id == key)
                {
                    previous.title = collaboration
                        .agent_label
                        .clone()
                        .unwrap_or_else(|| collaboration.action.clone());
                    previous.body = collaboration.summary.clone();
                    previous.streaming = matches!(
                        collaboration.status,
                        ToolCallStatus::Started | ToolCallStatus::Progress
                    );
                    previous.failed = matches!(collaboration.status, ToolCallStatus::Failed);
                    record_row_item(previous, item);
                } else {
                    let mut row = simple_row(
                        item,
                        key,
                        TimelineRowKind::Collaboration,
                        collaboration
                            .agent_label
                            .clone()
                            .unwrap_or_else(|| collaboration.action.clone()),
                        collaboration.summary.clone(),
                        matches!(
                            collaboration.status,
                            ToolCallStatus::Started | ToolCallStatus::Progress
                        ),
                        true,
                    );
                    row.failed = matches!(collaboration.status, ToolCallStatus::Failed);
                    rows.push(row);
                }
            }
            TimelinePayload::ImageGeneration(image) => rows.push(simple_row(
                item,
                format!("image:{}", item.id),
                TimelineRowKind::ImageGeneration,
                "Image generation",
                image.summary.clone(),
                matches!(
                    image.status,
                    vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
                ),
                true,
            )),
            TimelinePayload::GitNotice(notice) => rows.push(simple_row(
                item,
                format!("git:{}", item.id),
                TimelineRowKind::GitNotice,
                "Git",
                notice.summary.clone(),
                false,
                false,
            )),
            TimelinePayload::SystemNotice(notice) => {
                if item.provider_correlation_id.as_deref().is_some_and(|id| {
                    id.starts_with(vibex_core::VIBEX_USE_PREDICTED_INPUT_CORRELATION_PREFIX)
                        || id.starts_with(vibex_core::BOT_NOOP_CORRELATION_PREFIX)
                }) {
                    continue;
                }
                rows.push(simple_row(
                    item,
                    format!("system:{}", item.id),
                    TimelineRowKind::SystemNotice,
                    format!("{:?}", notice.level),
                    notice.message.clone(),
                    false,
                    false,
                ));
            }
            TimelinePayload::PermissionRequest(request) => {
                let mut row = simple_row(
                    item,
                    format!("permission:{}", request.id),
                    TimelineRowKind::PermissionRequest,
                    request.title.clone(),
                    request
                        .details
                        .iter()
                        .map(|detail| format!("{}: {}", detail.label, detail.value))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    false,
                    true,
                );
                row.pending_permission = request.status == PermissionRequestStatus::Pending
                    && !resolved_permission_ids.contains(request.id.as_str());
                rows.push(row);
            }
            TimelinePayload::PermissionResolution(resolution) => {
                // Who answered is part of the record. A parent Agent may answer
                // its own child's card, and a reader looking at an approved
                // command has to be able to tell that from their own approval —
                // otherwise the transcript claims they allowed something they
                // never saw.
                let body = match resolution.responder.as_ref() {
                    Some(vibex_core::ApprovalResponder::ParentAgent { .. }) => {
                        format!("{:?} · answered by the owning Agent", resolution.response)
                    }
                    Some(vibex_core::ApprovalResponder::Operator {
                        principal_id,
                        label,
                    }) => {
                        format!(
                            "{:?} · answered by operator {} ({})",
                            resolution.response, label, principal_id
                        )
                    }
                    Some(vibex_core::ApprovalResponder::Human) | None => {
                        format!("{:?}", resolution.response)
                    }
                };
                rows.push(simple_row(
                    item,
                    format!("permission-resolution:{}", resolution.request_id),
                    TimelineRowKind::PermissionResolution,
                    "Permission resolved",
                    body,
                    false,
                    false,
                ))
            }
            TimelinePayload::ElicitationRequest(request) => {
                let mut body = request.message.clone();
                if let Some(description) = request.description.as_deref()
                    && !description.trim().is_empty()
                    && description.trim() != request.message.trim()
                {
                    if !body.is_empty() {
                        body.push('\n');
                    }
                    body.push_str(description);
                }
                let mut row = simple_row(
                    item,
                    format!("elicitation:{}", request.id),
                    TimelineRowKind::ElicitationRequest,
                    request
                        .title
                        .clone()
                        .unwrap_or_else(|| "Input requested".to_string()),
                    body,
                    false,
                    true,
                );
                row.pending_permission = request.status == ElicitationRequestStatus::Pending
                    && !resolved_elicitation_ids.contains(request.id.as_str());
                rows.push(row);
            }
            TimelinePayload::ElicitationResolution(resolution) => rows.push(simple_row(
                item,
                format!("elicitation-resolution:{}", resolution.request_id),
                TimelineRowKind::ElicitationResolution,
                "Input request resolved",
                format!("{:?}", resolution.action),
                false,
                false,
            )),
            TimelinePayload::UiSurface(surface) => {
                let key = format!("ui-surface:{}", surface.surface_id);
                let is_waiting = surface.status == UiSurfaceStatus::Waiting
                    && !settled_ui_surface_ids.contains(surface.surface_id.as_str());
                let is_streaming = surface.status == UiSurfaceStatus::Streaming;
                if let Some(previous) = rows.iter_mut().find(|row| row.id == key) {
                    previous.title = surface.title.clone();
                    previous.body = surface.fallback_markdown.clone();
                    previous.streaming = is_streaming;
                    previous.pending_permission = is_waiting;
                    record_row_item(previous, item);
                    merge_runtime_attribution(previous, item);
                } else {
                    let mut row = simple_row(
                        item,
                        key,
                        TimelineRowKind::UiSurface,
                        surface.title.clone(),
                        surface.fallback_markdown.clone(),
                        is_streaming,
                        false,
                    );
                    row.pending_permission = is_waiting;
                    rows.push(row);
                }
            }
            TimelinePayload::UiSurfaceAction(action) => {
                let key = format!("ui-surface:{}", action.surface_id);
                if let Some(previous) = rows.iter_mut().find(|row| row.id == key) {
                    previous.pending_permission = false;
                    previous.streaming = false;
                    record_row_item(previous, item);
                }
                rows.push(simple_row(
                    item,
                    format!("ui-surface-action:{}", action.surface_id),
                    TimelineRowKind::UiSurfaceAction,
                    "UI action recorded",
                    action.summary.clone(),
                    false,
                    false,
                ));
            }
            TimelinePayload::Retry(retry) => {
                let key = correlation
                    .as_deref()
                    .map(|value| format!("retry:{value}"))
                    .unwrap_or_else(|| format!("retry:{}", item.id));
                let (title, body, streaming) = retry_row_text(retry);
                if let Some(previous) = rows.iter_mut().find(|row| row.id == key) {
                    previous.title = title;
                    previous.body = body;
                    previous.streaming = streaming;
                    record_row_item(previous, item);
                    merge_runtime_attribution(previous, item);
                } else {
                    rows.push(simple_row(
                        item,
                        key,
                        TimelineRowKind::Retry,
                        title,
                        body,
                        streaming,
                        false,
                    ));
                }
            }
            TimelinePayload::Error(error) => {
                let mut row = simple_row(
                    item,
                    format!("error:{}", item.id),
                    TimelineRowKind::Error,
                    error.code.clone(),
                    error.message.clone(),
                    false,
                    true,
                );
                row.failed = true;
                rows.push(row);
            }
        }
    }
    decorate_turn_metadata(&mut rows, items);
    // One operation is one row in every projection, so the folding happens
    // here rather than only where a client asks for turns.
    compact_process_rows(rows, items)
}

pub fn timeline_agent_message_count_after_sequence(
    items: &[TimelineItem],
    previous_end_sequence: Option<i64>,
) -> usize {
    let start = previous_end_sequence
        .map(|sequence| {
            items
                .partition_point(|item| item.sequence <= sequence)
                .saturating_sub(1)
        })
        .unwrap_or(0);
    timeline_rows(&items[start..])
        .into_iter()
        .filter(|row| {
            row.kind == TimelineRowKind::AgentMessage
                && !row.body.trim().is_empty()
                && previous_end_sequence.is_none_or(|sequence| row.first_sequence > sequence)
        })
        .count()
}

/// One turn's metadata together with the sequence span its items occupy.
///
/// The span is what lets a row find its turn without an item-id lookup table:
/// a row is stamped with the sequence of its first item, and turns partition
/// the timeline in order, so the row's turn is the one whose span contains it.
struct TurnRowSpan {
    first_sequence: i64,
    last_sequence: i64,
    id: String,
    metadata: TurnRowMetadata,
}

#[derive(Default)]
struct TurnRowMetadata {
    item_count: usize,
    failed: bool,
    pending_permission: bool,
    conclusion_item_id: Option<String>,
}

fn decorate_turn_metadata(rows: &mut [TimelineRow], items: &[&TimelineItem]) {
    let mut spans = Vec::<TurnRowSpan>::new();
    for (index, turn) in crate::timeline::timeline_turn_refs(items.iter().copied())
        .into_iter()
        .enumerate()
    {
        let turn_id = turn
            .user_item
            .as_ref()
            .map(|item| format!("turn:{}", item.id))
            .or_else(|| {
                turn.response_items
                    .first()
                    .map(|item| format!("turn:continuation:{}", item.id))
            })
            .unwrap_or_else(|| format!("turn:{index}"));
        let Some(first_sequence) = turn
            .user_item
            .map(|item| item.sequence)
            .or_else(|| turn.response_items.first().map(|item| item.sequence))
        else {
            continue;
        };
        let last_sequence = turn
            .response_items
            .last()
            .map(|item| item.sequence)
            .unwrap_or(first_sequence);
        spans.push(TurnRowSpan {
            first_sequence,
            last_sequence,
            id: turn_id,
            metadata: TurnRowMetadata {
                item_count: usize::from(turn.user_item.is_some()) + turn.response_items.len(),
                failed: turn.failed,
                pending_permission: !turn.pending_permission_ids.is_empty(),
                conclusion_item_id: turn.conclusion_item_id,
            },
        });
    }

    for row in rows {
        // The row belongs to the turn whose span holds its first item. A row
        // that starts before every span — an announcement the runtime wrote
        // ahead of the first request — keeps no turn, exactly as it did when
        // the association went through an item-id map.
        let index = spans.partition_point(|span| span.last_sequence < row.first_sequence);
        let Some(span) = spans.get(index) else {
            continue;
        };
        if row.first_sequence < span.first_sequence {
            continue;
        }
        row.turn_id = Some(span.id.clone());
        row.turn_item_count = span.metadata.item_count;
        row.turn_failed = span.metadata.failed;
        row.turn_pending_permission = span.metadata.pending_permission;
        row.conclusion = span
            .metadata
            .conclusion_item_id
            .as_ref()
            .is_some_and(|conclusion_id| row.item_ids.iter().any(|id| id == conclusion_id));
    }
}

fn simple_row(
    item: &TimelineItem,
    id: String,
    kind: TimelineRowKind,
    title: impl Into<String>,
    body: String,
    streaming: bool,
    collapsible: bool,
) -> TimelineRow {
    TimelineRow {
        id,
        kind,
        item_ids: vec![item.id.to_string()],
        turn_id: None,
        turn_item_count: 0,
        turn_failed: false,
        turn_pending_permission: false,
        conclusion: false,
        first_sequence: item.sequence,
        last_sequence: item.sequence,
        timestamp_ms: item.timestamp_ms,
        title: title.into(),
        body,
        streaming,
        collapsible,
        pending_permission: false,
        failed: false,
        runtime_attribution: runtime_attribution(item),
        file_path: None,
        subagent_parent_ref: item.subagent_parent_ref().map(str::to_string),
        subagent_ref: item.subagent_ref().map(str::to_string),
    }
}

fn retry_row_text(retry: &vibex_core::AgentRetryPayload) -> (String, String, bool) {
    let phase_title = match retry.phase {
        RetryPhase::Started => "Retrying",
        RetryPhase::Recovered => "Retry recovered",
        RetryPhase::Exhausted => "Retry exhausted",
    };
    let attempt = match (retry.attempt, retry.max_attempts) {
        (Some(attempt), Some(max)) => format!("attempt {attempt}/{max}"),
        (Some(attempt), None) => format!("attempt {attempt}"),
        _ => String::new(),
    };
    let title = if attempt.is_empty() {
        phase_title.to_string()
    } else {
        format!("{phase_title} ({attempt})")
    };
    let delay = retry
        .delay_ms
        .filter(|delay| *delay > 0)
        .map(|delay| format!("waiting {}s", delay.div_ceil(1000)));
    let body = [
        attempt,
        delay.unwrap_or_default(),
        retry.reason.clone().unwrap_or_default(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" - ");
    (title, body, retry.phase == RetryPhase::Started)
}

fn runtime_attribution(item: &TimelineItem) -> Option<String> {
    item.execution_attribution.as_ref().map(|attribution| {
        format!(
            "{} · {} · {}",
            attribution.agent_label, attribution.auth_source_label, attribution.model_label
        )
    })
}

fn runtime_attribution_is_compatible(row: &TimelineRow, item: &TimelineItem) -> bool {
    match (&row.runtime_attribution, runtime_attribution(item)) {
        (Some(existing), Some(incoming)) => existing == &incoming,
        _ => true,
    }
}

fn merge_runtime_attribution(row: &mut TimelineRow, item: &TimelineItem) {
    if row.runtime_attribution.is_none() {
        row.runtime_attribution = runtime_attribution(item);
    }
}

/// Where the reading position sits, as content rather than as a pixel offset.
///
/// A turn's id is not a stable identity across a window change: it is derived
/// from whichever row the projection saw first — `turn:{user item}` when the
/// turn's own message is in the window, `turn:continuation:{first response
/// item}` when the window opens inside the turn. An older page that reaches
/// back to that message renames the turn the reader is looking at, so an anchor
/// keyed only by id stops resolving exactly when a page lands, and the offset it
/// stood in for is lost. The sequence range is the turn's own content and
/// survives the rename, which is what makes it the anchor's identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineAnchorSpan {
    pub first_sequence: i64,
    pub last_sequence: i64,
}

impl TimelineAnchorSpan {
    /// How many sequences the span and a turn's own range share.
    ///
    /// A window that loses the leading rows of a turn narrows the turn's range
    /// but still overlaps the recorded one, and a turn that only grew keeps
    /// every sequence it had. Scoring by overlap therefore picks the same turn
    /// in either direction, while two different turns never score against each
    /// other because their ranges are disjoint.
    pub fn overlap(&self, first_sequence: i64, last_sequence: i64) -> i64 {
        let start = self.first_sequence.max(first_sequence);
        let end = self.last_sequence.min(last_sequence);
        (end - start + 1).max(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineFollowState {
    pub following_bottom: bool,
    pub unread_count: u32,
    /// The turn id the anchor was captured against.
    ///
    /// Tried first: an id that still resolves names the turn exactly, and that
    /// is the common case. It is not authoritative, because a page landing can
    /// rename the turn out from under it; [`Self::anchor_span`] is what resolves
    /// the reader's place when it does.
    pub anchor_row_id: Option<String>,
    /// The sequence range of the anchored turn, which outlives its id.
    pub anchor_span: Option<TimelineAnchorSpan>,
    pub anchor_offset_px: i32,
}

impl Default for TimelineFollowState {
    fn default() -> Self {
        Self {
            following_bottom: true,
            unread_count: 0,
            anchor_row_id: None,
            anchor_span: None,
            anchor_offset_px: 0,
        }
    }
}

impl TimelineFollowState {
    pub fn content_appended(&mut self, count: usize) {
        if !self.following_bottom {
            self.unread_count = self.unread_count.saturating_add(count as u32);
        }
    }

    pub fn set_following_bottom(&mut self, following: bool) {
        self.following_bottom = following;
        if following {
            self.unread_count = 0;
            self.anchor_row_id = None;
            self.anchor_span = None;
            self.anchor_offset_px = 0;
        }
    }

    pub fn preserve_anchor(&mut self, row_id: impl Into<String>, offset_px: i32) {
        self.following_bottom = false;
        self.anchor_row_id = Some(row_id.into());
        self.anchor_span = None;
        self.anchor_offset_px = offset_px;
    }

    /// Records the reader's place by both names: the id that resolves exactly
    /// while it still exists, and the sequence range that resolves after a
    /// window change renames the turn.
    pub fn preserve_anchor_at(
        &mut self,
        row_id: impl Into<String>,
        span: TimelineAnchorSpan,
        offset_px: i32,
    ) {
        self.preserve_anchor(row_id, offset_px);
        self.anchor_span = Some(span);
    }

    /// Whether a reading position has been captured at all.
    pub fn has_anchor(&self) -> bool {
        self.anchor_row_id.is_some() || self.anchor_span.is_some()
    }
}

pub fn pending_permission_ids(items: &[TimelineItem]) -> BTreeSet<String> {
    let mut pending = BTreeSet::new();
    for item in items {
        match &item.payload {
            TimelinePayload::PermissionRequest(request)
                if request.status == PermissionRequestStatus::Pending =>
            {
                pending.insert(request.id.to_string());
            }
            TimelinePayload::PermissionResolution(resolution) => {
                pending.remove(resolution.request_id.as_str());
            }
            TimelinePayload::ElicitationRequest(request)
                if request.status == ElicitationRequestStatus::Pending =>
            {
                pending.insert(request.id.to_string());
            }
            TimelinePayload::ElicitationResolution(resolution) => {
                pending.remove(resolution.request_id.as_str());
            }
            TimelinePayload::UiSurface(surface) => {
                if surface.status == UiSurfaceStatus::Waiting {
                    pending.insert(surface.surface_id.to_string());
                } else {
                    pending.remove(surface.surface_id.as_str());
                }
            }
            TimelinePayload::UiSurfaceAction(action) => {
                pending.remove(action.surface_id.as_str());
            }
            _ => {}
        }
    }
    pending
}

pub fn timeline_kind_coverage(items: &[TimelineItem]) -> Vec<TimelineItemKind> {
    let mut kinds = Vec::new();
    for item in items {
        if !kinds.contains(&item.kind) {
            kinds.push(item.kind);
        }
    }
    kinds
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vibex_core::{
        AgentDelegationId, AgentId, AgentMessageDeltaPayload, AgentMessagePayload,
        AgentRetryPayload, AgentSessionSafety, CollaborationPayload, FileOperationPayload,
        PlanPayload, ProjectId, ReasoningPayload, RetryKind, RetryPhase, TimelineItemId,
        TimelineRedactionState, TimelineSource, TodoUpdatePayload, ToolCallPayload, ToolCallStatus,
        TurnExecutionAttributionView, UserMessagePayload, WorkspaceId, WorkspaceMode,
    };

    fn session(id: &str, project: &str, title: &str, updated_at_ms: i64) -> AgentSession {
        AgentSession {
            id: VibexSessionId::parse(id).unwrap(),
            title: title.into(),
            project_id: ProjectId::parse(project).unwrap(),
            workspace_id: WorkspaceId::parse(format!("workspace_{project}")).unwrap(),
            workspace_root: format!("/work/{project}"),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 0,
            updated_at_ms,
            last_message_at_ms: updated_at_ms,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        }
    }

    fn item(sequence: i64, correlation: Option<&str>, payload: TimelinePayload) -> TimelineItem {
        TimelineItem {
            id: TimelineItemId::parse(format!("timeline_{sequence}")).unwrap(),
            session_id: VibexSessionId::parse("session_current").unwrap(),
            sequence,
            timestamp_ms: sequence,
            source: TimelineSource::Agent,
            kind: payload.kind(),
            correlation_id: correlation.map(|value| value.parse().unwrap()),
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload,
        }
    }

    fn retry_item(
        sequence: i64,
        provider_correlation_id: &str,
        phase: RetryPhase,
        attempt: Option<u32>,
        max_attempts: Option<u32>,
        reason: Option<&str>,
    ) -> TimelineItem {
        let mut item = item(
            sequence,
            None,
            TimelinePayload::Retry(AgentRetryPayload {
                kind: RetryKind::ModelRequest,
                phase,
                attempt,
                max_attempts,
                delay_ms: None,
                reason: reason.map(str::to_string),
            }),
        );
        item.source = TimelineSource::Provider;
        item.provider_correlation_id = Some(provider_correlation_id.to_string());
        item
    }

    #[test]
    fn timeline_presentation_borrows_lossless_file_snapshots() {
        let original = item(
            1,
            None,
            TimelinePayload::FileOperation(FileOperationPayload {
                operation: vibex_core::FileOperationKind::Edit,
                path: "apps/desktop/src/app.rs".into(),
                summary: "Edited app.rs".into(),
                old_text: Some("a".repeat(1_000_000)),
                new_text: Some("b".repeat(1_000_000)),
                patch: None,
                raw_extension: Some(vibex_core::AgentEventRawExtension::new(
                    Vec::new(),
                    Some("raw input that is not rendered".into()),
                    None,
                    Vec::new(),
                    std::collections::BTreeMap::new(),
                    false,
                )),
            }),
        );

        let projected = timeline_conversation_turns(
            std::slice::from_ref(&original),
            Some(AgentSessionState::Idle),
            false,
        );
        let TimelinePayload::FileOperation(original_file) = &original.payload else {
            panic!("expected original file operation");
        };
        assert_eq!(
            original_file.old_text.as_ref().map(String::len),
            Some(1_000_000)
        );
        assert_eq!(
            original_file.new_text.as_ref().map(String::len),
            Some(1_000_000)
        );
        let projected_file = &projected[0].process_rows[0];
        assert_eq!(
            projected_file.file_path.as_deref(),
            Some(original_file.path.as_str())
        );
        assert_eq!(projected_file.body, original_file.summary);
    }

    #[test]
    fn synthesized_pending_turn_counts_from_now_not_from_the_unix_epoch() {
        let before = unix_timestamp_ms();

        // A brand-new session is running before any item lands. The pending
        // header must count from the projection, not from 1970.
        let pending = timeline_conversation_turns(&[], Some(AgentSessionState::Running), true);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, "turn:pending:empty");
        assert!(!pending[0].complete);
        assert!(
            pending[0].started_at_ms >= before,
            "an item-less pending turn must start when it is projected"
        );

        // An item without a usable timestamp cannot anchor the header either.
        let mut untimed = item(
            1,
            None,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "hi".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        );
        untimed.timestamp_ms = 0;
        let turns = timeline_conversation_turns(
            std::slice::from_ref(&untimed),
            Some(AgentSessionState::Running),
            false,
        );
        assert_eq!(turns.len(), 1);
        assert!(
            turns[0].started_at_ms >= before,
            "an untimed item must not anchor the turn to the Unix epoch"
        );

        // A real timestamp still wins.
        let timed = item(
            7,
            None,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "hi".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        );
        let turns = timeline_conversation_turns(
            std::slice::from_ref(&timed),
            Some(AgentSessionState::Running),
            false,
        );
        assert_eq!(turns[0].started_at_ms, 7);
    }

    #[test]
    fn sidebar_projection_preserves_collapse_while_search_reveals_matches() {
        let sessions = vec![
            session("session_a", "project_a", "Alpha", 1),
            session("session_b", "project_a", "Beta", 2),
        ];
        let mut state = SidebarState::default();
        state.collapsed_ids.insert("project_a".into());
        assert_eq!(project_sidebar_rows(&sessions, &state, "").len(), 1);
        let rows = project_sidebar_rows(&sessions, &state, "beta");
        assert_eq!(rows.len(), 2);
        assert!(state.collapsed_ids.contains("project_a"));
        assert_eq!(rows[1].session_id.as_ref().unwrap().as_str(), "session_b");
    }

    #[test]
    fn streaming_delta_and_final_message_reconcile_into_one_stable_row() {
        let rows = timeline_rows(&[
            item(
                1,
                Some("correlation_turn_a"),
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "hel".into(),
                    chunk_index: 0,
                    phase: None,
                }),
            ),
            item(
                2,
                Some("correlation_turn_a"),
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "lo".into(),
                    chunk_index: 1,
                    phase: None,
                }),
            ),
            item(
                3,
                Some("correlation_turn_a"),
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "hello".into(),
                    is_final: true,
                }),
            ),
        ]);
        assert_eq!(rows.len(), 1);
        // The row is named for the message and the item that opened it, so a
        // message split across rows cannot hand two of them one id.
        assert_eq!(rows[0].id, "agent:correlation_turn_a:1");
        assert_eq!(rows[0].body, "hello");
        assert!(!rows[0].streaming);
        assert_eq!(rows[0].item_ids.len(), 2);
        assert!(rows[0].conclusion);
        assert_eq!(rows[0].turn_item_count, 3);
        // The row is stamped with the item that closed it, not the one that
        // opened it: a client drawing the row's clock shows when the answer
        // finished arriving.
        assert_eq!(rows[0].timestamp_ms, 3);
    }

    #[test]
    fn a_single_item_row_carries_that_item_s_clock() {
        let rows = timeline_rows(&[item(
            7,
            None,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "a question".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        )]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, TimelineRowKind::UserMessage);
        assert_eq!(rows[0].timestamp_ms, 7);
    }

    #[test]
    fn unread_message_count_tracks_agent_rows_instead_of_timeline_items() {
        let mut items = vec![item(
            1,
            None,
            TimelinePayload::Reasoning(ReasoningPayload {
                text: "thinking".into(),
                is_final: false,
            }),
        )];
        assert_eq!(timeline_agent_message_count_after_sequence(&items, None), 0);

        items.push(item(
            2,
            Some("correlation_turn_a"),
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "hel".into(),
                chunk_index: 0,
                phase: None,
            }),
        ));
        assert_eq!(
            timeline_agent_message_count_after_sequence(&items, Some(1)),
            1
        );

        items.push(item(
            3,
            Some("correlation_turn_a"),
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "lo".into(),
                chunk_index: 1,
                phase: None,
            }),
        ));
        items.push(item(
            4,
            Some("correlation_turn_a"),
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "hello".into(),
                is_final: true,
            }),
        ));
        assert_eq!(
            timeline_agent_message_count_after_sequence(&items, Some(2)),
            0
        );

        items.push(item(
            5,
            None,
            TimelinePayload::Reasoning(ReasoningPayload {
                text: "more thinking".into(),
                is_final: true,
            }),
        ));
        assert_eq!(
            timeline_agent_message_count_after_sequence(&items, Some(4)),
            0
        );

        items.push(item(
            6,
            Some("correlation_turn_b"),
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "done".into(),
                is_final: true,
            }),
        ));
        assert_eq!(
            timeline_agent_message_count_after_sequence(&items, Some(5)),
            1
        );
    }

    #[test]
    fn streamed_tool_call_updates_fold_into_one_row() {
        let mut items = vec![item(
            1,
            None,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Inspect".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        )];
        // A provider narrates one tool call as a run of updates: the same call
        // id, a growing payload, started -> progress -> completed.
        for (sequence, input, status) in [
            (2, r#"{"arguments":""}"#, ToolCallStatus::Started),
            (3, r#"{"arguments":"{\"command"}"#, ToolCallStatus::Progress),
            (4, r#"{"command":"ls -la"}"#, ToolCallStatus::Completed),
        ] {
            items.push(item(
                sequence,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "call-1".into(),
                    tool_name: "execute".into(),
                    status,
                    summary: "ls -la".into(),
                    input_summary: Some(input.into()),
                    output_summary: None,
                    raw_extension: None,
                }),
            ));
        }

        let rows = timeline_rows(&items);
        let tools = rows
            .iter()
            .filter(|row| row.kind == TimelineRowKind::ToolCall)
            .collect::<Vec<_>>();

        assert_eq!(tools.len(), 1);
        // The folded row keeps the name of the update that opened it, so a call
        // reported in two turns cannot hand both rows one id.
        assert_eq!(tools[0].id, "tool:call-1:2");
        assert_eq!(tools[0].body, r#"{"command":"ls -la"}"#);
        assert!(!tools[0].streaming);
        assert_eq!(tools[0].first_sequence, 2);
        assert_eq!(tools[0].last_sequence, 4);
        assert_eq!(tools[0].item_ids, vec!["timeline_2", "timeline_4"]);

        // The Turn projection reads the same folded row rather than folding the
        // same items a second time into a different count.
        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), false);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].process_rows.len(), 1);
        assert_eq!(turns[0].process_rows[0].id, "tool:call-1:2");
    }

    #[test]
    fn the_same_tool_call_id_in_two_turns_stays_two_rows() {
        let turn = |sequence: i64, call: &str, text: &str| {
            item(
                sequence,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: call.into(),
                    tool_name: "execute".into(),
                    status: ToolCallStatus::Completed,
                    summary: text.into(),
                    input_summary: Some(text.into()),
                    output_summary: None,
                    raw_extension: None,
                }),
            )
        };
        let items = vec![
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "First".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            turn(2, "call-1", "first"),
            item(
                3,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Second".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            turn(4, "call-1", "second"),
        ];

        let rows = timeline_rows(&items);
        let tools = rows
            .iter()
            .filter(|row| row.kind == TimelineRowKind::ToolCall)
            .collect::<Vec<_>>();

        assert_eq!(tools.len(), 2);
        assert_ne!(tools[0].turn_id, tools[1].turn_id);
        assert_eq!(tools[0].body, "first");
        assert_eq!(tools[1].body, "second");
        // Both reports name the same call, so only the item that opened each row
        // tells them apart; sharing an id would share a client element.
        assert_ne!(tools[0].id, tools[1].id);
    }

    /// One provider message can open more than one row: a thought or tool call
    /// between its chunks ends the row the next chunk would have joined. Those
    /// rows are separate rows of one message, so the message's own correlation
    /// alone cannot name them — and row ids are element ids in the clients, where
    /// two rows sharing one lost the text of the later row's Markdown.
    #[test]
    fn a_message_split_by_an_interleaved_thought_opens_rows_with_distinct_ids() {
        let delta = |sequence: i64, text: &str| {
            item(
                sequence,
                Some("correlation_turn_a"),
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: text.into(),
                    chunk_index: sequence as u32,
                    phase: None,
                }),
            )
        };
        let items = vec![
            delta(1, "First half"),
            item(
                2,
                Some("correlation_turn_a"),
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "a thought".into(),
                    is_final: true,
                }),
            ),
            delta(3, " second half"),
        ];

        let rows = timeline_rows(&items);
        let messages = rows
            .iter()
            .filter(|row| row.kind == TimelineRowKind::AgentMessage)
            .collect::<Vec<_>>();

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].body, "First half");
        assert_eq!(messages[1].body, " second half");
        assert_ne!(messages[0].id, messages[1].id);
        assert_eq!(messages[0].id, "agent:correlation_turn_a:1");
        assert_eq!(messages[1].id, "agent:correlation_turn_a:3");
    }

    /// The clients key a row's elements and its retained Markdown by row id, so
    /// a turn that reports the same message or the same tool call more than once
    /// must still hand every row an id of its own. This walks a turn that does
    /// both, through both projections, because the turn projection folds and
    /// re-keys rows on its way out.
    #[test]
    fn every_projected_row_of_a_repeating_turn_carries_a_unique_id() {
        let tool = |sequence: i64, status: ToolCallStatus| {
            item(
                sequence,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "call-1".into(),
                    tool_name: "execute".into(),
                    status,
                    summary: "ls -la".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            )
        };
        let delta = |sequence: i64, text: &str| {
            item(
                sequence,
                Some("correlation_turn_a"),
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: text.into(),
                    chunk_index: sequence as u32,
                    phase: None,
                }),
            )
        };
        let items = vec![
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Inspect".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            tool(2, ToolCallStatus::Started),
            tool(3, ToolCallStatus::Progress),
            tool(4, ToolCallStatus::Completed),
            delta(5, "First half"),
            item(
                6,
                Some("correlation_turn_a"),
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "a thought".into(),
                    is_final: true,
                }),
            ),
            delta(7, " second half"),
            // The same call reported again, in a turn of its own, keeps a row.
            item(
                8,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Again".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            tool(9, ToolCallStatus::Completed),
        ];

        let assert_unique = |ids: Vec<String>| {
            let mut seen = BTreeSet::new();
            for id in ids {
                assert!(seen.insert(id.clone()), "two rows are named {id}");
            }
        };

        assert_unique(
            timeline_rows(&items)
                .into_iter()
                .map(|row| row.id)
                .collect(),
        );
        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);
        assert_unique(
            turns
                .iter()
                .flat_map(|turn| {
                    turn.user_row
                        .iter()
                        .chain(turn.process_rows.iter())
                        .chain(turn.conclusion_row.iter())
                })
                .map(|row| row.id.clone())
                .collect(),
        );
    }

    #[test]
    fn reconnect_progress_replaces_the_previous_attempt_in_stream_and_final_text() {
        let mut items = (1_u32..=5)
            .map(|attempt| {
                item(
                    i64::from(attempt),
                    None,
                    TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                        text_delta: format!("Reconnecting... {attempt}/5\n\n"),
                        chunk_index: attempt - 1,
                        phase: None,
                    }),
                )
            })
            .collect::<Vec<_>>();

        let rows = timeline_rows(&items);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, "Reconnecting... 5/5\n\n");
        assert_eq!(rows[0].item_ids.len(), 2);
        assert_eq!(rows[0].turn_item_count, 5);

        items.push(item(
            6,
            None,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: concat!(
                    "Reconnecting... 1/5\n\n",
                    "Reconnecting... 2/5\n\n",
                    "Reconnecting... 3/5\n\n",
                    "Reconnecting... 4/5\n\n",
                    "Reconnecting... 5/5\n\n",
                    "unexpected status 404 Not Found\n\n",
                )
                .into(),
                is_final: true,
            }),
        ));

        let rows = timeline_rows(&items);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].body,
            "Reconnecting... 5/5\n\nunexpected status 404 Not Found\n\n"
        );
        assert_eq!(rows[0].item_ids.len(), 2);
        assert_eq!(rows[0].turn_item_count, 6);
        assert!(!rows[0].streaming);
    }

    #[test]
    fn adjacent_stream_chunks_merge_without_a_shared_correlation_and_final_replaces_body() {
        let rows = timeline_rows(&[
            item(
                1,
                None,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "I am ".into(),
                    chunk_index: 0,
                    phase: None,
                }),
            ),
            item(
                2,
                Some("correlation_provider_chunk_2"),
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "Cod".into(),
                    chunk_index: 1,
                    phase: None,
                }),
            ),
            item(
                3,
                Some("correlation_provider_chunk_3"),
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "ex".into(),
                    chunk_index: 2,
                    phase: None,
                }),
            ),
            item(
                4,
                Some("correlation_provider_final"),
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "I am Codex".into(),
                    is_final: true,
                }),
            ),
        ]);

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "agent-delta:timeline_1");
        assert_eq!(rows[0].body, "I am Codex");
        assert_eq!(rows[0].item_ids.len(), 2);
        assert_eq!(rows[0].turn_item_count, 4);
        assert_eq!(rows[0].first_sequence, 1);
        assert_eq!(rows[0].last_sequence, 4);
        assert!(!rows[0].streaming);
    }

    #[test]
    fn stream_compaction_stops_at_attribution_and_event_boundaries() {
        let mut first = item(
            1,
            None,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "first".into(),
                chunk_index: 0,
                phase: None,
            }),
        );
        first.execution_attribution = Some(TurnExecutionAttributionView {
            agent_label: "Codex".into(),
            auth_source_label: "Profile A".into(),
            auth_source: None,
            model_label: "Model A".into(),
        });
        let mut second = item(
            2,
            None,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "second".into(),
                chunk_index: 1,
                phase: None,
            }),
        );
        second.execution_attribution = Some(TurnExecutionAttributionView {
            agent_label: "Codex".into(),
            auth_source_label: "Profile B".into(),
            auth_source: None,
            model_label: "Model B".into(),
        });
        let rows = timeline_rows(&[
            first,
            second,
            item(
                3,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "boundary".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                4,
                None,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "third".into(),
                    chunk_index: 2,
                    phase: None,
                }),
            ),
        ]);

        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].body, "first");
        assert_eq!(rows[1].body, "second");
        assert_eq!(rows[2].kind, TimelineRowKind::UserMessage);
        assert_eq!(rows[3].body, "third");
    }

    #[test]
    fn adjacent_non_final_reasoning_chunks_merge_without_correlation() {
        let rows = timeline_rows(&[
            item(
                1,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "inspect ".into(),
                    is_final: false,
                }),
            ),
            item(
                2,
                Some("correlation_reasoning_chunk_2"),
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "state".into(),
                    is_final: false,
                }),
            ),
        ]);

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body, "inspect state");
        assert_eq!(rows[0].item_ids.len(), 2);
        assert!(rows[0].streaming);
    }

    #[test]
    fn streaming_reasoning_becomes_live_status_instead_of_process_history() {
        let mut items = vec![
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Inspect the workspace".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "Planning targeted extraction".into(),
                    is_final: false,
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tool_read".into(),
                    tool_name: "read".into(),
                    status: ToolCallStatus::Completed,
                    summary: "Read files".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
            item(
                4,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "Evaluating ".into(),
                    is_final: false,
                }),
            ),
            item(
                5,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "persistence strategy".into(),
                    is_final: false,
                }),
            ),
        ];

        let active = timeline_conversation_turns(&items, Some(AgentSessionState::Running), false);
        assert_eq!(active.len(), 1);
        // Consecutive thought deltas accumulate instead of flashing the latest
        // fragment; the run stops at the tool call boundary.
        assert_eq!(
            active[0].live_status.as_deref(),
            Some("Evaluating persistence strategy")
        );
        assert_eq!(active[0].process_rows.len(), 1);
        assert_eq!(active[0].process_rows[0].kind, TimelineRowKind::ToolCall);

        items.push(item(
            6,
            None,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "Done".into(),
                is_final: true,
            }),
        ));
        let completed = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);
        assert!(completed[0].complete);
        assert!(completed[0].live_status.is_none());
        assert_eq!(completed[0].process_rows.len(), 1);
        assert_eq!(completed[0].process_rows[0].kind, TimelineRowKind::ToolCall);
    }

    #[test]
    fn live_status_accumulates_only_the_trailing_streaming_run() {
        // The reasoning before the tool call is finished history, so only the
        // deltas after it join the live status.
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Investigate".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "Earlier segment".into(),
                    is_final: false,
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tool_read".into(),
                    tool_name: "read".into(),
                    status: ToolCallStatus::Completed,
                    summary: "Read files".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
            item(
                4,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "Fresh ".into(),
                    is_final: false,
                }),
            ),
            item(
                5,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "segment".into(),
                    is_final: false,
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), false);
        assert_eq!(turns[0].live_status.as_deref(), Some("Fresh segment"));
    }

    #[test]
    fn timeline_reasoning_mode_keeps_history_and_marks_only_the_trailing_run_live() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Investigate".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "First thought ".into(),
                    is_final: false,
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "run".into(),
                    is_final: false,
                }),
            ),
            item(
                4,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tool_read".into(),
                    tool_name: "read".into(),
                    status: ToolCallStatus::Completed,
                    summary: "Read files".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
            item(
                5,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "Second thought".into(),
                    is_final: false,
                }),
            ),
        ];

        let turns = timeline_conversation_turns_with_reasoning_mode(
            &items,
            Some(AgentSessionState::Running),
            false,
            ReasoningDisplayMode::Timeline,
        );
        let rows = &turns[0].process_rows;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].kind, TimelineRowKind::Reasoning);
        assert!(!rows[0].streaming);
        assert_eq!(rows[0].body, "First thought run");
        assert_eq!(rows[1].kind, TimelineRowKind::ToolCall);
        assert_eq!(rows[2].kind, TimelineRowKind::Reasoning);
        assert!(rows[2].streaming);
        assert_eq!(turns[0].live_status.as_deref(), Some("Second thought"));

        let mut after_event = items.to_vec();
        after_event.push(item(
            6,
            None,
            TimelinePayload::ToolCall(ToolCallPayload {
                tool_call_id: "tool_write".into(),
                tool_name: "write".into(),
                status: ToolCallStatus::Started,
                summary: "Write files".into(),
                input_summary: None,
                output_summary: None,
                raw_extension: None,
            }),
        ));
        let turns = timeline_conversation_turns_with_reasoning_mode(
            &after_event,
            Some(AgentSessionState::Running),
            false,
            ReasoningDisplayMode::Timeline,
        );
        let rows = &turns[0].process_rows;
        assert_eq!(rows[2].kind, TimelineRowKind::Reasoning);
        assert!(!rows[2].streaming);
        assert!(turns[0].live_status.is_none());
    }

    /// A window cut inside a turn dates that turn from the read, not from the
    /// row that happened to survive the cut.
    #[test]
    fn a_leading_turn_without_its_first_row_is_dated_by_the_read() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "long question".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "working".into(),
                    is_final: false,
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "still working".into(),
                    is_final: false,
                }),
            ),
            item(
                4,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "next question".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                5,
                None,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "answer".into(),
                    is_final: true,
                }),
            ),
        ];
        // The budget ran out inside the first turn, so the window holds only its
        // tail; the read that cut it reports where that turn begins.
        let window = &items[1..];
        let head = TimelineTurnStart {
            sequence: 1,
            timestamp_ms: 1,
        };
        let placed = timeline_conversation_turns_with_leading_turn_start(
            window,
            Some(AgentSessionState::Idle),
            false,
            ReasoningDisplayMode::Timeline,
            Some(head),
        );
        assert!(placed[0].user_row.is_none());
        assert_eq!(
            placed[0].started_at_ms, head.timestamp_ms,
            "the header counts from the turn's own first row"
        );
        // The turn above it carries its own opening row and is left alone.
        assert!(placed[1].user_row.is_some());
        assert_eq!(placed[1].started_at_ms, 4);

        // Without the read's anchor the same window can only count from the row
        // it holds — which is the number that moved as pages landed.
        let unplaced = timeline_conversation_turns_with_leading_turn_start(
            window,
            Some(AgentSessionState::Idle),
            false,
            ReasoningDisplayMode::Timeline,
            None,
        );
        assert_eq!(unplaced[0].started_at_ms, 2);
        assert!(unplaced[0].started_at_ms > head.timestamp_ms);
    }

    #[test]
    fn live_status_keeps_the_complete_long_stream() {
        let long_prefix = "x".repeat(4_064);
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Think long".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: long_prefix,
                    is_final: false,
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "最新思考".into(),
                    is_final: false,
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), false);
        let status = turns[0].live_status.as_deref().expect("live status");
        assert_eq!(status.chars().count(), 4_064 + "最新思考".chars().count());
        assert!(status.starts_with('x'));
        assert!(status.ends_with("最新思考"));
    }

    #[test]
    fn final_reasoning_keeps_its_historical_process_row() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Explain".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "Published reasoning".into(),
                    is_final: true,
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "Answer".into(),
                    is_final: true,
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);

        assert_eq!(turns[0].process_rows.len(), 1);
        assert_eq!(turns[0].process_rows[0].kind, TimelineRowKind::Reasoning);
        assert_eq!(turns[0].process_rows[0].body, "Published reasoning");
    }

    #[test]
    fn a_message_streamed_as_chunks_reads_as_one_body() {
        // The shape a provider leaves behind, read back from a real session: the
        // chunks of one message share a sequence, and thinking rows sit between
        // them. The reading display mode drops those rows, so a fold that only
        // looked at what was adjacent before the drop showed the stream's own
        // boundaries — one short line per chunk.
        let mut items = vec![
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "question".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "前半".into(),
                    chunk_index: 0,
                    phase: None,
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::Reasoning(vibex_core::ReasoningPayload {
                    text: "thinking between the chunks".into(),
                    is_final: false,
                }),
            ),
            item(
                4,
                None,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "后半".into(),
                    chunk_index: 1,
                    phase: None,
                }),
            ),
        ];
        // The chunks carry one sequence, as the provider's batch does.
        items[3].sequence = 2;
        items[3].id = TimelineItemId::parse("timeline_chunk_1").unwrap();

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), false);
        let rows = &turns[0].process_rows;
        assert_eq!(
            rows.len(),
            1,
            "the chunks are one body once the hidden thought is gone: {rows:?}"
        );
        assert_eq!(rows[0].kind, TimelineRowKind::AgentMessage);
        assert_eq!(rows[0].body, "前半后半");
    }

    #[test]
    fn idle_reasoning_only_turn_clears_live_status_and_completes() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Inspect".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "Inspecting files".into(),
                    is_final: false,
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);

        assert!(turns[0].complete);
        assert!(turns[0].live_status.is_none());
        assert!(turns[0].process_rows.is_empty());
        assert!(turns[0].conclusion_row.is_none());
    }

    #[test]
    fn turn_superseded_by_a_later_message_keeps_its_process_without_live_status() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "first".into(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "Working on the first request".into(),
                    is_final: false,
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "steered into the queue".into(),
                    ..Default::default()
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), false);

        assert_eq!(turns.len(), 2);
        // The later message superseded the first turn, which can never receive
        // another item. It must stop reading as live even though it has no
        // terminal response of its own.
        assert!(turns[0].superseded);
        assert!(!turns[0].complete);
        assert!(turns[0].live_status.is_none());
        assert_eq!(turns[0].ended_at_ms, Some(2));
        assert!(!turns[1].superseded);

        // The reasoning mode that keeps process rows must keep the work the
        // superseded turn already did — it is the only record of what the
        // queued message replaced — but that row must not read as streaming.
        let timeline_turns = timeline_conversation_turns_with_reasoning_mode(
            &items,
            Some(AgentSessionState::Running),
            false,
            ReasoningDisplayMode::Timeline,
        );
        assert_eq!(timeline_turns[0].process_rows.len(), 1);
        assert!(!timeline_turns[0].process_rows[0].streaming);
    }

    fn claude_tool_item(
        sequence: i64,
        tool_call_id: &str,
        summary: &str,
        status: ToolCallStatus,
        raw_input: Option<serde_json::Value>,
        meta: &[(&str, &str)],
    ) -> TimelineItem {
        let mut item = item(
            sequence,
            None,
            TimelinePayload::ToolCall(ToolCallPayload {
                tool_call_id: tool_call_id.into(),
                tool_name: "think".into(),
                status,
                summary: summary.into(),
                input_summary: None,
                output_summary: None,
                raw_extension: Some(vibex_core::AgentEventRawExtension::new(
                    Vec::new(),
                    raw_input.map(|input| input.to_string()),
                    None,
                    Vec::new(),
                    meta.iter()
                        .map(|(key, value)| (key.to_string(), value.to_string()))
                        .collect(),
                    false,
                )),
            }),
        );
        item.source = TimelineSource::Provider;
        item
    }

    fn subagent_delta(sequence: i64, subagent_ref: &str, text: &str) -> TimelineItem {
        let mut item = item(
            sequence,
            None,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: text.into(),
                chunk_index: 0,
                phase: Some(AgentMessagePhase::Commentary),
            }),
        );
        item.provider_correlation_id = Some(vibex_core::claude_subagent_message_correlation_id(
            subagent_ref,
            None,
        ));
        item
    }

    /// A Claude subagent's call and words carry its reference; its words are
    /// never folded into the main conversation's, nor chosen as the answer; a
    /// surface that nests moves them under the launching call.
    fn subagent_turn_items(launch_status: ToolCallStatus) -> Vec<TimelineItem> {
        let launch_meta: Vec<(&str, &str)> = if launch_status == ToolCallStatus::Completed {
            vec![
                (vibex_core::CLAUDE_SUBAGENT_REF_META_KEY, "ref_a"),
                (vibex_core::CLAUDE_SUBAGENT_TYPE_META_KEY, "Explore"),
                (vibex_core::CLAUDE_AGENT_TOTAL_TOKENS_META_KEY, "34500"),
                (vibex_core::CLAUDE_AGENT_DURATION_MS_META_KEY, "62000"),
                (vibex_core::CLAUDE_AGENT_TOOL_USE_COUNT_META_KEY, "12"),
            ]
        } else {
            vec![(vibex_core::CLAUDE_SUBAGENT_REF_META_KEY, "ref_a")]
        };
        vec![
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Map the protocol".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "Let me look. ".into(),
                    chunk_index: 0,
                    phase: None,
                }),
            ),
            subagent_delta(3, "ref_a", "I will read the envelope first."),
            claude_tool_item(
                4,
                "call_agent",
                "Explore the protocol",
                launch_status,
                Some(json!({ "description": "Explore the protocol", "subagent_type": "Explore" })),
                &launch_meta,
            ),
            claude_tool_item(
                5,
                "call_read",
                "Read protocol.rs",
                ToolCallStatus::Completed,
                None,
                &[(vibex_core::CLAUDE_PARENT_TOOL_USE_ID_META_KEY, "ref_a")],
            ),
            subagent_delta(6, "ref_a", "The protocol has three layers."),
            item(
                7,
                None,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "Done.".into(),
                    chunk_index: 1,
                    phase: None,
                }),
            ),
        ]
    }

    #[test]
    fn subagent_words_stay_their_own_and_never_become_the_answer() {
        let items = subagent_turn_items(ToolCallStatus::Completed);
        let rows = timeline_rows(&items);
        let main = rows
            .iter()
            .find(|row| row.body.starts_with("Let me look."))
            .expect("the main conversation's row");
        assert_eq!(main.body, "Let me look. ", "no subagent text folded in");
        assert_eq!(main.subagent_parent_ref, None);
        let subagent = rows
            .iter()
            .find(|row| row.body.contains("envelope"))
            .expect("the subagent's row");
        assert_eq!(subagent.subagent_parent_ref.as_deref(), Some("ref_a"));
        let launch = rows
            .iter()
            .find(|row| row.subagent_ref.is_some())
            .expect("the launching row");
        assert_eq!(launch.subagent_ref.as_deref(), Some("ref_a"));

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);
        let conclusion = turns[0].conclusion_row.as_ref().expect("an answer");
        assert!(
            !conclusion.body.contains("three layers"),
            "the subagent's words are never the answer: {:?}",
            conclusion.body
        );
        assert!(turns[0].subagent_rows.is_empty(), "nesting is opt-in");
    }

    #[test]
    fn nesting_moves_a_subagent_s_rows_under_its_launch_and_reads_its_totals() {
        let items = subagent_turn_items(ToolCallStatus::Completed);
        let mut turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);
        let before = turns[0].process_rows.len();
        nest_subagent_rows(&mut turns[0]);
        let nested = turns[0].subagent_rows.get("ref_a").expect("nested rows");
        assert_eq!(nested.len(), 3, "two words rows and one call");
        assert_eq!(turns[0].process_rows.len(), before - 3);
        assert!(
            turns[0]
                .process_rows
                .iter()
                .all(|row| row.subagent_parent_ref.is_none())
        );

        let launch = turns[0]
            .process_rows
            .iter()
            .find(|row| row.subagent_ref.is_some())
            .unwrap();
        let facts = subagent_card_facts(launch, &items, nested);
        assert_eq!(facts.subagent_type.as_deref(), Some("Explore"));
        assert_eq!(facts.description.as_deref(), Some("Explore the protocol"));
        assert_eq!(facts.total_tokens, Some(34_500));
        assert_eq!(facts.duration_ms, Some(62_000));
        assert_eq!(facts.tool_use_count, Some(12));
        assert_eq!(facts.nested_tool_count, 1);
        assert_eq!(facts.current_step.as_deref(), Some("Read protocol.rs"));

        // Nesting twice changes nothing.
        let once = turns[0].clone();
        nest_subagent_rows(&mut turns[0]);
        assert_eq!(turns[0], once);
    }

    #[test]
    fn a_running_turn_says_it_waits_on_its_subagent() {
        let mut items = subagent_turn_items(ToolCallStatus::Started);
        items.truncate(6);
        let mut turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), true);
        let turn = turns.last_mut().unwrap();
        nest_subagent_rows(turn);
        assert_eq!(
            turn_wait_reason(turn, &items, Vec::new),
            Some(TurnWaitReason::Subagents {
                count: 1,
                latest: "Explore the protocol".into(),
            })
        );

        // Without a running subagent or tool, background work holding the
        // turn open is the reason, even though its own row is in the turn
        // and still open.
        let mut quiet = items[..1].to_vec();
        quiet.push(background_task_item(2, "task-a", ToolCallStatus::Started));
        let turns = timeline_conversation_turns(&quiet, Some(AgentSessionState::Running), true);
        assert!(
            turns.last().unwrap().process_rows[0].streaming,
            "the task's row is open while it runs"
        );
        assert_eq!(
            turn_wait_reason(turns.last().unwrap(), &quiet, || active_collaborations(
                &quiet
            )),
            Some(TurnWaitReason::BackgroundTasks {
                count: 1,
                latest: "npm run dev".into(),
            })
        );
        // While the model writes, that is what the turn is doing, and the
        // task list is not even read.
        let mut writing = items[..2].to_vec();
        writing.push(background_task_item(3, "task-a", ToolCallStatus::Started));
        let turns = timeline_conversation_turns(&writing, Some(AgentSessionState::Running), true);
        assert_eq!(
            turn_wait_reason(turns.last().unwrap(), &writing, || {
                panic!("the task list is only read when the turn shows nothing else")
            }),
            None
        );
    }

    fn background_task_item(sequence: i64, task: &str, status: ToolCallStatus) -> TimelineItem {
        let mut item = item(
            sequence,
            None,
            TimelinePayload::Collaboration(vibex_core::CollaborationPayload {
                action: vibex_core::BACKGROUND_TASK_COLLABORATION_ACTION.into(),
                status,
                summary: "npm run dev".into(),
                agent_label: Some("Background command".into()),
                delegation_id: None,
                child_session_id: None,
                raw_extension: None,
            }),
        );
        item.provider_correlation_id = Some(format!("claude-task:{task}"));
        item
    }

    /// A model retry is named even when a later row, such as a background
    /// task's, landed after it.
    #[test]
    fn a_retry_is_named_even_when_it_is_not_the_last_row() {
        let items = vec![
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Map the protocol".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            retry_item(2, "retry-1", RetryPhase::Started, Some(1), Some(3), None),
            background_task_item(3, "task-a", ToolCallStatus::Started),
        ];
        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), true);
        assert!(matches!(
            turn_wait_reason(turns.last().unwrap(), &items, Vec::new),
            Some(TurnWaitReason::Retry { .. })
        ));
    }

    #[test]
    fn running_command_wait_reason_omits_command_description_and_raw_command() {
        let user = item(
            1,
            None,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Run clippy".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        );

        let mut meta = BTreeMap::new();
        meta.insert("description".to_string(), "Run targeted clippy".to_string());
        let described_by_meta = vec![
            user.clone(),
            item(
                2,
                None,
                TimelinePayload::Command(CommandPayload {
                    command: "mkdir -p ~/tmp && \\\ncargo clippy".into(),
                    cwd: None,
                    status: vibex_core::CommandStatus::Started,
                    exit_code: None,
                    output_summary: None,
                    raw_extension: Some(AgentEventRawExtension::new(
                        Vec::new(),
                        Some(r#"{"CommandLine":"mkdir -p ~/tmp && \\\ncargo clippy"}"#.into()),
                        None,
                        Vec::new(),
                        meta,
                        false,
                    )),
                }),
            ),
        ];
        let turns =
            timeline_conversation_turns(&described_by_meta, Some(AgentSessionState::Running), true);
        let turn = turns.last().unwrap();
        assert_eq!(
            timeline_row_activity_label(&turn.process_rows[0], &described_by_meta),
            "Run targeted clippy"
        );
        assert_eq!(
            turn_wait_reason(turn, &described_by_meta, || {
                panic!("a running command does not fall through to background tasks")
            }),
            None
        );

        let described_by_input = vec![
            user.clone(),
            item(
                2,
                None,
                TimelinePayload::Command(CommandPayload {
                    command: "mkdir -p ~/tmp && \\\ncargo clippy".into(),
                    cwd: None,
                    status: vibex_core::CommandStatus::Started,
                    exit_code: None,
                    output_summary: None,
                    raw_extension: Some(AgentEventRawExtension::new(
                        Vec::new(),
                        Some(
                            r#"{"CommandLine":"mkdir -p ~/tmp && \\\ncargo clippy","toolSummary":"Prepare temp dir and lint"}"#
                                .into(),
                        ),
                        None,
                        Vec::new(),
                        BTreeMap::new(),
                        false,
                    )),
                }),
            ),
        ];
        let turns = timeline_conversation_turns(
            &described_by_input,
            Some(AgentSessionState::Running),
            true,
        );
        let turn = turns.last().unwrap();
        assert_eq!(
            timeline_row_activity_label(&turn.process_rows[0], &described_by_input),
            "Prepare temp dir and lint"
        );
        assert_eq!(turn_wait_reason(turn, &described_by_input, Vec::new), None);

        let mut truncated_ext = AgentEventRawExtension::new(
            Vec::new(),
            Some(r#"{"CommandLine":"mkdir -p ~/tmp && ...(truncated)"#.into()),
            None,
            Vec::new(),
            BTreeMap::new(),
            true,
        );
        truncated_ext.full_detail = Some(Box::new(vibex_core::AgentEventFullDetail {
            raw_input: Some(
                r#"{"CommandLine":"mkdir -p ~/tmp && cargo clippy","toolAction":"Running clippy checks"}"#
                    .into(),
            ),
            raw_output: None,
            display_output: None,
            diffs: Vec::new(),
            truncated: false,
        }));
        let described_by_full_detail = vec![
            user.clone(),
            item(
                2,
                None,
                TimelinePayload::Command(CommandPayload {
                    command: "mkdir -p ~/tmp && cargo clippy".into(),
                    cwd: None,
                    status: vibex_core::CommandStatus::Started,
                    exit_code: None,
                    output_summary: None,
                    raw_extension: Some(truncated_ext),
                }),
            ),
        ];
        let turns = timeline_conversation_turns(
            &described_by_full_detail,
            Some(AgentSessionState::Running),
            true,
        );
        let turn = turns.last().unwrap();
        assert_eq!(
            timeline_row_activity_label(&turn.process_rows[0], &described_by_full_detail),
            "Running clippy checks"
        );
        assert_eq!(
            turn_wait_reason(turn, &described_by_full_detail, Vec::new),
            None
        );

        let undescribed = vec![
            user,
            item(
                2,
                None,
                TimelinePayload::Command(CommandPayload {
                    command: "mkdir -p ~/tmp && \\\ncargo clippy".into(),
                    cwd: None,
                    status: vibex_core::CommandStatus::Started,
                    exit_code: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
            background_task_item(3, "task-a", ToolCallStatus::Started),
        ];
        let turns =
            timeline_conversation_turns(&undescribed, Some(AgentSessionState::Running), true);
        let turn = turns.last().unwrap();
        assert_eq!(
            timeline_row_activity_label(&turn.process_rows[0], &undescribed),
            ""
        );
        assert_eq!(
            turn_wait_reason(turn, &undescribed, || {
                panic!("a running command does not fall through to background tasks")
            }),
            None
        );
    }

    #[test]
    fn running_command_tool_call_wait_reason_omits_command_description_and_raw_command() {
        let user = item(
            1,
            None,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Check workspace".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        );

        let mut claude_meta = BTreeMap::new();
        claude_meta.insert(
            vibex_core::CLAUDE_TOOL_NAME_META_KEY.to_string(),
            "Bash".to_string(),
        );
        let described = vec![
            user.clone(),
            item(
                2,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "call-1".into(),
                    tool_name: "execute".into(),
                    status: ToolCallStatus::Started,
                    summary: "mkdir -p ~/tmp && \\\ncargo test".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: Some(AgentEventRawExtension::new(
                        Vec::new(),
                        Some(
                            r#"{"command":"mkdir -p ~/tmp && cargo test","description":"Run desktop-model tests"}"#
                                .into(),
                        ),
                        None,
                        Vec::new(),
                        claude_meta.clone(),
                        false,
                    )),
                }),
            ),
        ];
        let turns = timeline_conversation_turns(&described, Some(AgentSessionState::Running), true);
        let turn = turns.last().unwrap();
        assert_eq!(
            timeline_row_activity_label(&turn.process_rows[0], &described),
            "Run desktop-model tests"
        );
        assert_eq!(turn_wait_reason(turn, &described, Vec::new), None);

        let undescribed = vec![
            user.clone(),
            item(
                2,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "call-2".into(),
                    tool_name: "execute".into(),
                    status: ToolCallStatus::Started,
                    summary: "mkdir -p ~/tmp && \\\ncargo test".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: Some(AgentEventRawExtension::new(
                        Vec::new(),
                        Some(r#"{"command":"mkdir -p ~/tmp && cargo test"}"#.into()),
                        None,
                        Vec::new(),
                        claude_meta,
                        false,
                    )),
                }),
            ),
        ];
        let turns =
            timeline_conversation_turns(&undescribed, Some(AgentSessionState::Running), true);
        assert_eq!(
            turn_wait_reason(turns.last().unwrap(), &undescribed, Vec::new),
            None
        );

        let non_command = vec![
            user,
            item(
                2,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "call-3".into(),
                    tool_name: "read_file".into(),
                    status: ToolCallStatus::Started,
                    summary: "Read protocol.rs".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
        ];
        let turns =
            timeline_conversation_turns(&non_command, Some(AgentSessionState::Running), true);
        assert_eq!(
            turn_wait_reason(turns.last().unwrap(), &non_command, Vec::new),
            Some(TurnWaitReason::Tool {
                title: "Read protocol.rs".into(),
            })
        );
    }

    /// A subagent's thinking is drawn under its card in every display mode;
    /// only the main conversation's thinking moves to the live status.
    #[test]
    fn subagent_thinking_survives_the_latest_at_bottom_mode() {
        let mut items = subagent_turn_items(ToolCallStatus::Started);
        items.truncate(5);
        let mut thought = item(
            6,
            None,
            TimelinePayload::Reasoning(vibex_core::ReasoningPayload {
                text: "Start with the envelope.".into(),
                is_final: false,
            }),
        );
        thought.provider_correlation_id = Some(vibex_core::claude_subagent_message_correlation_id(
            "ref_a", None,
        ));
        items.push(thought);
        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), true);
        let turn = turns.last().unwrap();
        let row = turn
            .process_rows
            .iter()
            .find(|row| row.kind == TimelineRowKind::Reasoning)
            .expect("the subagent's thinking keeps its row");
        assert_eq!(row.subagent_parent_ref.as_deref(), Some("ref_a"));
        assert!(row.streaming);
        assert_eq!(turn.live_status, None, "it is not the turn's own thinking");

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);
        let row = turns[0]
            .process_rows
            .iter()
            .find(|row| row.kind == TimelineRowKind::Reasoning)
            .expect("a settled turn keeps it too");
        assert!(!row.streaming, "and it no longer streams");
    }

    /// A failed subagent's card reads as failed, and a prompt long enough to
    /// cut its recorded input short still leaves the card its task.
    #[test]
    fn a_failed_subagent_with_a_long_prompt_keeps_its_status_and_task() {
        let mut items = subagent_turn_items(ToolCallStatus::Failed);
        let TimelinePayload::ToolCall(tool) = &mut items[3].payload else {
            panic!("the launching call");
        };
        let extension = tool.raw_extension.as_mut().unwrap();
        extension.raw_input =
            Some(r#"{"description":"Explore the protocol","prompt":"Read every"#.into());
        extension.meta.insert(
            vibex_core::CLAUDE_SUBAGENT_TYPE_META_KEY.into(),
            "Explore".into(),
        );
        let raw_input = extension.raw_input.clone().unwrap();
        assert!(serde_json::from_str::<serde_json::Value>(&raw_input).is_err());

        let mut turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);
        nest_subagent_rows(&mut turns[0]);
        let launch = turns[0]
            .process_rows
            .iter()
            .find(|row| row.subagent_ref.is_some())
            .unwrap();
        assert!(launch.failed);
        let nested = turns[0].subagent_rows.get("ref_a").unwrap();
        let facts = subagent_card_facts(launch, &items, nested);
        assert_eq!(facts.subagent_type.as_deref(), Some("Explore"));
        assert_eq!(facts.description.as_deref(), Some("Explore the protocol"));
    }

    /// A turn's helpers reach the rows nested under its cards: every row,
    /// the rows a card draws, and the cards around a nested row.
    #[test]
    fn nested_rows_stay_reachable_from_their_turn() {
        let mut items = subagent_turn_items(ToolCallStatus::Completed);
        items.push(claude_tool_item(
            8,
            "call_inner",
            "Plan the layers",
            ToolCallStatus::Completed,
            None,
            &[
                (vibex_core::CLAUDE_PARENT_TOOL_USE_ID_META_KEY, "ref_a"),
                (vibex_core::CLAUDE_SUBAGENT_REF_META_KEY, "ref_b"),
            ],
        ));
        items.push(claude_tool_item(
            9,
            "call_grep",
            "Grep envelope",
            ToolCallStatus::Completed,
            None,
            &[(vibex_core::CLAUDE_PARENT_TOOL_USE_ID_META_KEY, "ref_b")],
        ));
        let mut turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);
        let flat = turns[0].rows().count();
        nest_subagent_rows(&mut turns[0]);
        let turn = &turns[0];
        assert_eq!(turn.rows().count(), flat, "nesting hides no row");

        let launch = turn
            .process_rows
            .iter()
            .find(|row| row.subagent_ref.as_deref() == Some("ref_a"))
            .unwrap();
        let descendants = turn.subagent_descendants(launch);
        assert_eq!(
            descendants.len(),
            turn.subagent_rows.values().map(Vec::len).sum::<usize>(),
            "the outer card draws its subagent's rows and its subagent's subagent's"
        );
        let grep = descendants
            .iter()
            .find(|row| row.first_sequence == 9)
            .expect("the inner subagent's call");
        assert_eq!(
            turn.enclosing_subagent_cards(grep),
            vec!["ref_b".to_string(), "ref_a".to_string()]
        );
        assert!(turn.enclosing_subagent_cards(launch).is_empty());
    }

    /// A launch that names itself, or its own descendant, as its parent never
    /// reaches a card the turn draws, so its rows stay among the turn's own.
    #[test]
    fn nesting_leaves_a_launch_loop_where_it_is() {
        let launch = |sequence: i64, call: &str, subagent_ref: &str, parent: &str| {
            claude_tool_item(
                sequence,
                call,
                call,
                ToolCallStatus::Completed,
                None,
                &[
                    (vibex_core::CLAUDE_SUBAGENT_REF_META_KEY, subagent_ref),
                    (vibex_core::CLAUDE_PARENT_TOOL_USE_ID_META_KEY, parent),
                ],
            )
        };
        let items = vec![
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Go".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            launch(2, "self", "ref_self", "ref_self"),
            launch(3, "ping", "ref_ping", "ref_pong"),
            launch(4, "pong", "ref_pong", "ref_ping"),
            claude_tool_item(
                5,
                "read",
                "Read",
                ToolCallStatus::Completed,
                None,
                &[(vibex_core::CLAUDE_PARENT_TOOL_USE_ID_META_KEY, "ref_ping")],
            ),
        ];
        let mut turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);
        let before = turns[0].process_rows.clone();
        nest_subagent_rows(&mut turns[0]);
        assert_eq!(turns[0].process_rows, before, "every row stays in view");
        assert!(turns[0].subagent_rows.is_empty());
    }

    #[test]
    fn conversation_turn_projection_keeps_user_and_one_combined_agent_conclusion() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Who are you?".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "I am ".into(),
                    chunk_index: 0,
                    phase: None,
                }),
            ),
            item(
                3,
                Some("correlation_chunk_3"),
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "Codex".into(),
                    chunk_index: 1,
                    phase: None,
                }),
            ),
            item(
                4,
                Some("correlation_final_4"),
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "I am Codex".into(),
                    is_final: true,
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);

        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].user_row.as_ref().unwrap().body, "Who are you?");
        assert!(turns[0].process_rows.is_empty());
        let conclusion = turns[0].conclusion_row.as_ref().unwrap();
        assert_eq!(conclusion.body, "I am Codex");
        assert_eq!(conclusion.item_ids.len(), 2);
        assert_eq!(conclusion.turn_item_count, 4);
        assert!(turns[0].complete);
    }

    #[test]
    fn a_failed_turn_keeps_the_answer_it_produced() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Fix the bug".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "call-1".into(),
                    tool_name: "read_file".into(),
                    status: ToolCallStatus::Completed,
                    summary: String::new(),
                    input_summary: Some("src/lib.rs".into()),
                    output_summary: Some("40 lines".into()),
                    raw_extension: None,
                }),
            ),
            item(
                3,
                Some("correlation_answer_3"),
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "The bug is fixed in src/lib.rs.".into(),
                    is_final: true,
                }),
            ),
            // A boundary error terminates the turn after the answer already
            // reached the reader. The failure is work, not the thing the turn
            // produced: the answer stays the conclusion and the error stays a
            // process row, where the fold can still reveal it.
            item(
                4,
                None,
                TimelinePayload::Error(vibex_core::TimelineErrorPayload {
                    code: "acp_rpc_error".into(),
                    message: "Internal error: turn failed: 502".into(),
                    recoverable: false,
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);

        assert_eq!(turns.len(), 1);
        assert!(turns[0].complete);
        assert!(turns[0].failed);
        let conclusion = turns[0]
            .conclusion_row
            .as_ref()
            .expect("the answer is the conclusion");
        assert_eq!(conclusion.kind, TimelineRowKind::AgentMessage);
        assert_eq!(conclusion.body, "The bug is fixed in src/lib.rs.");
        assert!(
            turns[0]
                .process_rows
                .iter()
                .any(|row| row.kind == TimelineRowKind::Error),
            "the failure must stay available with the turn's work"
        );
    }

    #[test]
    fn current_plan_uses_the_latest_provider_neutral_snapshot_in_the_active_turn() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Implement the feature".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::Plan(PlanPayload {
                    title: "Plan".into(),
                    steps: vec![
                        PlanStepPayload {
                            title: "Inspect".into(),
                            status: PlanStepStatus::Running,
                        },
                        PlanStepPayload {
                            title: "Implement".into(),
                            status: PlanStepStatus::Pending,
                        },
                    ],
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::TodoUpdate(TodoUpdatePayload {
                    title: "Implementation tasks".into(),
                    items: vec![
                        PlanStepPayload {
                            title: "Inspect".into(),
                            status: PlanStepStatus::Completed,
                        },
                        PlanStepPayload {
                            title: "Implement".into(),
                            status: PlanStepStatus::Running,
                        },
                    ],
                    raw_extension: None,
                }),
            ),
        ];

        let plan = current_agent_plan(&items).unwrap();

        assert_eq!(plan.sequence, 3);
        assert_eq!(plan.turn_anchor_sequence, 1);
        assert_eq!(plan.title, "Implementation tasks");
        assert_eq!(plan.completed_step_count(), 1);
        assert_eq!(plan.current_step_number(), 2);
        assert!(!plan.is_complete());
    }

    #[test]
    fn current_plan_resets_when_a_new_user_turn_starts() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::Plan(PlanPayload {
                    title: "Old plan".into(),
                    steps: vec![PlanStepPayload {
                        title: "Old step".into(),
                        status: PlanStepStatus::Running,
                    }],
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Start something else".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
        ];

        assert!(current_agent_plan(&items).is_none());
    }

    #[test]
    fn active_collaboration_projection_keeps_only_latest_running_identities() {
        let collaboration = |sequence, identity: &str, agent: &str, status| {
            let mut item = item(
                sequence,
                None,
                TimelinePayload::Collaboration(CollaborationPayload {
                    action: "spawn_agent".into(),
                    status,
                    summary: format!("{agent} {status:?}"),
                    agent_label: Some(agent.into()),
                    delegation_id: None,
                    child_session_id: None,
                    raw_extension: None,
                }),
            );
            item.provider_correlation_id = Some(identity.into());
            item
        };
        let items = [
            collaboration(1, "worker-a", "Reviewer", ToolCallStatus::Started),
            collaboration(2, "worker-b", "Builder", ToolCallStatus::Progress),
            collaboration(3, "worker-a", "Reviewer", ToolCallStatus::Completed),
        ];

        let active = active_collaborations(&items);

        assert_eq!(active.len(), 1);
        assert_eq!(active[0].agent_label.as_deref(), Some("Builder"));
        assert_eq!(active[0].sequence, 2);
        assert_eq!(active[0].status, ToolCallStatus::Progress);
    }

    #[test]
    fn managed_delegation_rows_coalesce_and_keep_the_child_session_projection() {
        let delegation_id = AgentDelegationId::new();
        let child_session_id = VibexSessionId::parse("session_child").unwrap();
        let collaboration = |sequence, status, summary: &str| {
            item(
                sequence,
                None,
                TimelinePayload::Collaboration(CollaborationPayload {
                    action: "delegate_to_agent".into(),
                    status,
                    summary: summary.into(),
                    agent_label: Some("Reviewer".into()),
                    delegation_id: Some(delegation_id.clone()),
                    child_session_id: Some(child_session_id.clone()),
                    raw_extension: None,
                }),
            )
        };
        let items = vec![
            collaboration(1, ToolCallStatus::Started, "Starting"),
            collaboration(2, ToolCallStatus::Completed, "Reviewed the changes"),
        ];

        let rows = timeline_rows(&items);

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, format!("delegation:{delegation_id}"));
        assert_eq!(rows[0].body, "Reviewed the changes");
        assert_eq!(rows[0].item_ids.len(), 2);
        let projection = timeline_row_delegation(&rows[0], &items).unwrap();
        assert_eq!(projection.delegation_id, delegation_id);
        assert_eq!(projection.child_session_id, child_session_id);
        assert_eq!(projection.status, ToolCallStatus::Completed);
        assert!(has_managed_child_agent_delegations(&items));
    }

    #[test]
    fn heavyweight_timeline_cards_do_not_collapse_into_activity_groups() {
        assert!(is_process_activity_row(TimelineRowKind::ToolCall));
        assert!(is_process_activity_row(TimelineRowKind::WebSearch));
        assert!(is_process_activity_row(TimelineRowKind::Collaboration));
        assert!(is_process_activity_row(TimelineRowKind::Retry));
        assert!(!is_process_activity_row(TimelineRowKind::Command));
        assert!(!is_process_activity_row(TimelineRowKind::FileOperation));
        assert!(!is_process_activity_row(TimelineRowKind::ImageGeneration));
    }

    #[test]
    fn retry_rows_coalesce_progress_into_one_dynamic_activity_line() {
        let items = vec![
            retry_item(
                1,
                "retry-turn-1",
                RetryPhase::Started,
                Some(1),
                Some(3),
                Some("provider returned 503"),
            ),
            retry_item(
                2,
                "retry-turn-1",
                RetryPhase::Started,
                Some(2),
                Some(3),
                Some("provider returned 502"),
            ),
            retry_item(
                3,
                "retry-turn-1",
                RetryPhase::Exhausted,
                Some(3),
                Some(3),
                Some("provider returned 500"),
            ),
        ];

        let rows = timeline_rows(&items);

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, TimelineRowKind::Retry);
        assert_eq!(rows[0].id, "retry:retry-turn-1");
        assert_eq!(rows[0].title, "Retry exhausted (attempt 3/3)");
        assert_eq!(rows[0].body, "attempt 3/3 - provider returned 500");
        assert!(!rows[0].streaming);
        assert_eq!(rows[0].first_sequence, 1);
        assert_eq!(rows[0].last_sequence, 3);
        assert_eq!(rows[0].item_ids, vec!["timeline_1", "timeline_3"]);
    }

    #[test]
    fn compact_activity_groups_can_include_commands() {
        let row = |id: &str, kind: TimelineRowKind| TimelineRow {
            id: id.into(),
            kind,
            item_ids: vec![id.into()],
            turn_id: Some("turn:compact-tools".into()),
            turn_item_count: 3,
            turn_failed: false,
            turn_pending_permission: false,
            conclusion: false,
            first_sequence: 1,
            last_sequence: 1,
            timestamp_ms: 0,
            title: id.into(),
            body: String::new(),
            streaming: false,
            collapsible: false,
            pending_permission: false,
            failed: false,
            runtime_attribution: None,
            file_path: None,
            subagent_parent_ref: None,
            subagent_ref: None,
        };
        let rows = vec![
            row("tool:read", TimelineRowKind::ToolCall),
            row("command:check", TimelineRowKind::Command),
            row("tool:search", TimelineRowKind::WebSearch),
        ];

        assert!(timeline_process_activity_groups(&rows).is_empty());
        assert_eq!(
            timeline_process_activity_groups_with_commands(&rows),
            vec![TimelineProcessActivityGroup {
                id: "activity-group:tool:read".into(),
                start_row: 0,
                end_row: 3,
            }]
        );
    }

    #[test]
    fn compact_activity_groups_cover_file_operation_display_modes() {
        let row = |id: &str, kind: TimelineRowKind| TimelineRow {
            id: id.into(),
            kind,
            item_ids: vec![id.into()],
            turn_id: Some("turn:compact-files".into()),
            turn_item_count: 4,
            turn_failed: false,
            turn_pending_permission: false,
            conclusion: false,
            first_sequence: 1,
            last_sequence: 1,
            timestamp_ms: 0,
            title: id.into(),
            body: String::new(),
            streaming: false,
            collapsible: false,
            pending_permission: false,
            failed: false,
            runtime_attribution: None,
            file_path: None,
            subagent_parent_ref: None,
            subagent_ref: None,
        };
        let rows = vec![
            row("tool:read", TimelineRowKind::ToolCall),
            row("file:edit", TimelineRowKind::FileOperation),
            row("command:check", TimelineRowKind::Command),
            row("tool:search", TimelineRowKind::WebSearch),
        ];

        assert!(timeline_process_activity_groups(&rows).is_empty());
        assert_eq!(
            timeline_process_activity_groups_with_commands(&rows),
            vec![TimelineProcessActivityGroup {
                id: "activity-group:command:check".into(),
                start_row: 2,
                end_row: 4,
            }]
        );
        assert_eq!(
            timeline_process_activity_groups_with_file_operations(&rows),
            vec![TimelineProcessActivityGroup {
                id: "activity-group:tool:read".into(),
                start_row: 0,
                end_row: 2,
            }]
        );
        assert_eq!(
            timeline_process_activity_groups_with_commands_and_file_operations(&rows),
            vec![TimelineProcessActivityGroup {
                id: "activity-group:tool:read".into(),
                start_row: 0,
                end_row: 4,
            }]
        );
    }

    #[test]
    fn conversation_turn_projection_moves_plan_rows_out_of_the_chat_flow() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Implement".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::Plan(PlanPayload {
                    title: "Plan".into(),
                    steps: vec![PlanStepPayload {
                        title: "Inspect".into(),
                        status: PlanStepStatus::Running,
                    }],
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::TodoUpdate(TodoUpdatePayload {
                    title: "Todo".into(),
                    items: vec![PlanStepPayload {
                        title: "Inspect".into(),
                        status: PlanStepStatus::Completed,
                    }],
                    raw_extension: None,
                }),
            ),
            item(
                4,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tool_read".into(),
                    tool_name: "read".into(),
                    status: ToolCallStatus::Completed,
                    summary: "Read files".into(),
                    input_summary: Some("src/lib.rs".into()),
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), false);

        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].process_rows.len(), 1);
        assert_eq!(turns[0].process_rows[0].kind, TimelineRowKind::ToolCall);
    }

    #[test]
    fn idle_delta_only_turn_keeps_user_row_and_projects_merged_fallback_conclusion() {
        let system_notice = |sequence: i64| {
            item(
                sequence,
                None,
                TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                    level: vibex_core::SystemNoticeLevel::Info,
                    message: "runtime state".into(),
                }),
            )
        };
        let items = [
            system_notice(1),
            system_notice(2),
            item(
                3,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "hi".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            system_notice(4),
            item(
                5,
                None,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "Hi. ".into(),
                    chunk_index: 0,
                    phase: None,
                }),
            ),
            item(
                6,
                Some("correlation_chunk_6"),
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "What are you working on?".into(),
                    chunk_index: 1,
                    phase: None,
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);

        assert_eq!(turns.len(), 1);
        assert_eq!(
            turns[0].user_row.as_ref().map(|row| row.body.as_str()),
            Some("hi")
        );
        assert_eq!(
            turns[0]
                .conclusion_row
                .as_ref()
                .map(|row| row.body.as_str()),
            Some("Hi. What are you working on?")
        );
        assert!(turns[0].process_rows.is_empty());
        assert!(turns[0].complete);
    }

    #[test]
    fn conversation_turn_projection_streams_conclusion_separately_from_process() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Continue".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tool_read".into(),
                    tool_name: "read".into(),
                    status: ToolCallStatus::Completed,
                    summary: "Read project files".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "I have applied the code change.".into(),
                    chunk_index: 0,
                    phase: Some(AgentMessagePhase::Commentary),
                }),
            ),
            item(
                4,
                Some("correlation_chunk_4"),
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "work ".into(),
                    chunk_index: 1,
                    phase: Some(AgentMessagePhase::FinalAnswer),
                }),
            ),
            item(
                5,
                Some("correlation_chunk_5"),
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "in progress".into(),
                    chunk_index: 2,
                    phase: Some(AgentMessagePhase::FinalAnswer),
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), false);

        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].process_rows.len(), 2);
        assert_eq!(turns[0].process_rows[0].kind, TimelineRowKind::ToolCall);
        assert_eq!(
            turns[0].process_rows[1].body,
            "I have applied the code change."
        );
        let conclusion = turns[0].conclusion_row.as_ref().unwrap();
        assert_eq!(conclusion.body, "work in progress");
        assert!(conclusion.streaming);
        assert!(conclusion.conclusion);
        assert!(!turns[0].complete);
    }

    #[test]
    fn agent_stream_before_later_process_activity_remains_in_process_history() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Continue".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "I will inspect first.".into(),
                    chunk_index: 0,
                    phase: Some(AgentMessagePhase::Commentary),
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tool_read".into(),
                    tool_name: "read".into(),
                    status: ToolCallStatus::Started,
                    summary: "Reading project files".into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), false);

        assert_eq!(turns.len(), 1);
        assert!(turns[0].conclusion_row.is_none());
        assert_eq!(turns[0].process_rows.len(), 2);
        assert_eq!(turns[0].process_rows[0].kind, TimelineRowKind::AgentMessage);
        assert_eq!(turns[0].process_rows[1].kind, TimelineRowKind::ToolCall);
    }

    #[test]
    fn commentary_at_the_running_turn_tail_remains_process_history() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Continue".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "The public commit is complete; I am checking status.".into(),
                    chunk_index: 0,
                    phase: Some(AgentMessagePhase::Commentary),
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), false);

        assert_eq!(turns.len(), 1);
        assert!(turns[0].conclusion_row.is_none());
        assert_eq!(turns[0].process_rows.len(), 1);
        assert_eq!(turns[0].process_rows[0].kind, TimelineRowKind::AgentMessage);
        assert!(turns[0].process_rows[0].streaming);
    }

    #[test]
    fn completed_commentary_only_turn_has_no_conclusion() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Continue".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "I am still checking the result.".into(),
                    chunk_index: 0,
                    phase: Some(AgentMessagePhase::Commentary),
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);

        assert_eq!(turns.len(), 1);
        assert!(turns[0].complete);
        assert!(turns[0].conclusion_row.is_none());
        assert_eq!(turns[0].process_rows.len(), 1);
        assert_eq!(turns[0].process_rows[0].kind, TimelineRowKind::AgentMessage);
        assert!(!turns[0].process_rows[0].streaming);
    }

    #[test]
    fn conversation_turn_projection_compacts_process_updates_at_the_start_position() {
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Inspect".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tool_read".into(),
                    tool_name: "read".into(),
                    status: ToolCallStatus::Started,
                    summary: "Reading".into(),
                    input_summary: Some("src/lib.rs".into()),
                    output_summary: None,
                    raw_extension: None,
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: "tool_read".into(),
                    tool_name: "read".into(),
                    status: ToolCallStatus::Completed,
                    summary: "Read".into(),
                    input_summary: Some("src/lib.rs".into()),
                    output_summary: Some("Done".into()),
                    raw_extension: None,
                }),
            ),
            item(
                4,
                None,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "Finished".into(),
                    is_final: true,
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);

        assert_eq!(turns[0].process_rows.len(), 1);
        assert_eq!(turns[0].process_rows[0].id, "tool:tool_read:2");
        assert_eq!(turns[0].process_rows[0].item_ids.len(), 2);
        assert_eq!(turns[0].process_rows[0].first_sequence, 2);
        assert_eq!(turns[0].process_rows[0].last_sequence, 3);
        assert_eq!(turns[0].process_rows[0].body, "Done");
    }

    #[test]
    fn conversation_turn_projection_groups_consecutive_activity_between_agent_messages() {
        let tool = |sequence: i64, tool_call_id: &str, summary: &str| {
            item(
                sequence,
                None,
                TimelinePayload::ToolCall(ToolCallPayload {
                    tool_call_id: tool_call_id.into(),
                    tool_name: tool_call_id.into(),
                    status: ToolCallStatus::Completed,
                    summary: summary.into(),
                    input_summary: None,
                    output_summary: None,
                    raw_extension: None,
                }),
            )
        };
        let items = [
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Inspect".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "I will inspect the project first.".into(),
                    is_final: false,
                }),
            ),
            tool(3, "tool_read", "Read the project guide"),
            tool(4, "tool_list", "Listed files"),
            item(
                5,
                None,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "The workspace contains Rust and TypeScript.".into(),
                    is_final: false,
                }),
            ),
            tool(6, "tool_search", "Searched code"),
            tool(7, "tool_check", "Checked the entry point"),
            item(
                8,
                None,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "Finished".into(),
                    is_final: true,
                }),
            ),
        ];

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);
        let turn = &turns[0];

        assert_eq!(turn.process_rows.len(), 6);
        assert_eq!(
            turn.process_activity_groups,
            vec![
                TimelineProcessActivityGroup {
                    id: "activity-group:tool:tool_read:3".into(),
                    start_row: 1,
                    end_row: 3,
                },
                TimelineProcessActivityGroup {
                    id: "activity-group:tool:tool_search:6".into(),
                    start_row: 4,
                    end_row: 6,
                },
            ]
        );
        assert_eq!(
            turn.process_rows[turn.process_activity_groups[0].end_row - 1].title,
            "tool_list"
        );
        assert_eq!(
            turn.process_rows[turn.process_activity_groups[1].end_row - 1].title,
            "tool_check"
        );
    }

    #[test]
    fn row_projection_marks_error_and_hidden_continue_as_separate_turns() {
        let rows = timeline_rows(&[
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "try".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::Error(vibex_core::TimelineErrorPayload {
                    code: "turn_failed".into(),
                    message: "failed".into(),
                    recoverable: true,
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "continued".into(),
                    is_final: true,
                }),
            ),
        ]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].turn_id, rows[1].turn_id);
        assert_ne!(rows[1].turn_id, rows[2].turn_id);
        assert!(rows[1].turn_failed);
        assert!(rows[1].conclusion);
        assert!(!rows[2].turn_failed);
        assert!(rows[2].conclusion);
    }

    #[test]
    fn goal_items_feed_the_composer_bar_without_transcript_rows() {
        let mut active = vibex_core::GoalSnapshot::new("ship it", vibex_core::GoalPhase::Active);
        active.tokens_used = Some(12);
        active.token_budget = Some(100);
        let items = vec![
            item(
                1,
                None,
                TimelinePayload::Goal(vibex_core::GoalPayload::snapshot(
                    active.clone(),
                    vec![vibex_core::GoalAction::Pause, vibex_core::GoalAction::Clear],
                )),
            ),
            item(
                2,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "/goal ship it".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
        ];

        let rows = timeline_rows(&items);
        assert_eq!(
            rows.len(),
            1,
            "goal state must not add transcript rows: {rows:?}"
        );
        assert_eq!(rows[0].kind, TimelineRowKind::UserMessage);
        let goal = current_active_goal(&items).expect("active goal");
        assert_eq!(goal.goal, active);
        assert_eq!(
            goal.actions,
            vec![vibex_core::GoalAction::Pause, vibex_core::GoalAction::Clear]
        );

        // A clear ends the goal; control bookkeeping does not.
        let cleared = vec![
            item(
                1,
                None,
                TimelinePayload::Goal(vibex_core::GoalPayload::snapshot(
                    active.clone(),
                    Vec::new(),
                )),
            ),
            item(
                2,
                None,
                TimelinePayload::Goal(vibex_core::GoalPayload::control_requested(
                    vibex_core::GoalAction::Pause,
                )),
            ),
        ];
        assert!(current_active_goal(&cleared).is_some());
        let cleared = vec![
            item(
                1,
                None,
                TimelinePayload::Goal(vibex_core::GoalPayload::snapshot(active, Vec::new())),
            ),
            item(
                2,
                None,
                TimelinePayload::Goal(vibex_core::GoalPayload::cleared(Vec::new())),
            ),
        ];
        assert!(current_active_goal(&cleared).is_none());
    }

    #[test]
    fn turn_preview_projection_keeps_first_virtual_row_per_turn() {
        let rows = timeline_rows(&[
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "try".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(
                2,
                None,
                TimelinePayload::Error(vibex_core::TimelineErrorPayload {
                    code: "turn_failed".into(),
                    message: "failed".into(),
                    recoverable: true,
                }),
            ),
            item(
                3,
                None,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "continued".into(),
                    is_final: true,
                }),
            ),
        ]);
        let previews = timeline_turn_previews(&rows);
        assert_eq!(previews.len(), 2);
        assert_eq!(previews[0].row_index, 0);
        assert_eq!(previews[0].item_count, 2);
        assert!(previews[0].failed);
        assert_eq!(previews[1].row_index, 2);
        assert_eq!(previews[1].item_count, 1);
        assert!(!previews[1].failed);
    }

    #[test]
    fn follow_state_does_not_steal_scroll_when_reader_is_displaced() {
        let mut state = TimelineFollowState::default();
        state.preserve_anchor("agent:turn_a", 18);
        state.content_appended(3);
        assert!(!state.following_bottom);
        assert_eq!(state.unread_count, 3);
        assert_eq!(state.anchor_row_id.as_deref(), Some("agent:turn_a"));
        state.set_following_bottom(true);
        assert_eq!(state.unread_count, 0);
        assert!(state.anchor_row_id.is_none());
        assert!(state.anchor_span.is_none());
        assert!(!state.has_anchor());
    }

    #[test]
    fn a_span_anchor_outlives_a_renamed_turn_but_not_a_different_one() {
        let mut state = TimelineFollowState::default();
        state.preserve_anchor_at(
            "turn:continuation:timeline_a",
            TimelineAnchorSpan {
                first_sequence: 30,
                last_sequence: 31,
            },
            84,
        );
        assert!(!state.following_bottom);
        assert!(state.has_anchor());
        assert_eq!(state.anchor_offset_px, 84);

        // The turn keeps every sequence it had when it only grows, and still
        // overlaps when a page widens the window's view of it.
        let span = state.anchor_span.expect("the span was recorded");
        assert_eq!(span.overlap(30, 999), 2);
        assert_eq!(span.overlap(10, 31), 2);
        // A different turn shares no sequence with it.
        assert_eq!(span.overlap(40, 41), 0);
        assert_eq!(span.overlap(1, 29), 0);

        // Returning to the bottom drops both names, so a later capture cannot
        // resurrect a stale range.
        state.set_following_bottom(true);
        assert!(state.anchor_span.is_none());
        assert!(!state.has_anchor());
    }

    #[test]
    fn capturing_a_new_anchor_does_not_keep_the_previous_span() {
        let mut state = TimelineFollowState::default();
        state.preserve_anchor_at(
            "turn:continuation:timeline_a",
            TimelineAnchorSpan {
                first_sequence: 30,
                last_sequence: 31,
            },
            84,
        );
        // A capture that only knows the id must not leave the old range behind:
        // the two would then describe different turns and resolve differently.
        state.preserve_anchor("turn:timeline_b", 12);
        assert_eq!(state.anchor_row_id.as_deref(), Some("turn:timeline_b"));
        assert!(state.anchor_span.is_none());
        assert_eq!(state.anchor_offset_px, 12);
    }

    #[test]
    fn user_message_is_projected_as_a_distinct_row() {
        let rows = timeline_rows(&[item(
            1,
            None,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "ship it".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        )]);
        assert_eq!(rows[0].kind, TimelineRowKind::UserMessage);
        assert_eq!(rows[0].body, "ship it");
    }

    #[test]
    fn permission_rows_resolve_independently_within_one_turn() {
        let session_id = VibexSessionId::parse("session_current").unwrap();
        let first_request_id = vibex_core::RequestId::parse("request_first").unwrap();
        let second_request_id = vibex_core::RequestId::parse("request_second").unwrap();
        let permission_request = |id: vibex_core::RequestId, requested_at_ms| {
            TimelinePayload::PermissionRequest(vibex_core::PermissionRequest {
                id,
                session_id: session_id.clone(),
                project_id: None,
                workspace_id: None,
                provider_request_id: None,
                risk_category: vibex_core::PermissionRiskCategory::Command,
                title: "Run command?".into(),
                details: Vec::new(),
                allowed_responses: vec![
                    vibex_core::PermissionResponseKind::Approve,
                    vibex_core::PermissionResponseKind::Deny,
                ],
                response_options: Vec::new(),
                status: PermissionRequestStatus::Pending,
                requested_at_ms,
                expires_at_ms: None,
            })
        };
        let rows = timeline_rows(&[
            item(
                1,
                None,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "run both".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            item(2, None, permission_request(first_request_id.clone(), 2)),
            item(3, None, permission_request(second_request_id, 3)),
            item(
                4,
                None,
                TimelinePayload::PermissionResolution(vibex_core::PermissionResolution {
                    request_id: first_request_id,
                    session_id,
                    response: vibex_core::PermissionResponseKind::Approve,
                    responder_device_id: None,
                    provider_resolution_id: None,
                    note: None,
                    resolved_at_ms: 4,
                    responder: None,
                }),
            ),
        ]);
        let permission_rows = rows
            .iter()
            .filter(|row| row.kind == TimelineRowKind::PermissionRequest)
            .collect::<Vec<_>>();

        assert_eq!(permission_rows.len(), 2);
        assert!(!permission_rows[0].pending_permission);
        assert!(permission_rows[0].turn_pending_permission);
        assert!(permission_rows[1].pending_permission);
        assert!(permission_rows[1].turn_pending_permission);
    }

    #[test]
    fn every_canonical_timeline_kind_has_a_product_row_projection() {
        let payloads = serde_json::from_str::<Vec<serde_json::Value>>(include_str!(
            "../tests/fixtures/agent-timeline-kinds-v1.json"
        ))
        .unwrap();
        let items = payloads
            .into_iter()
            .enumerate()
            .map(|(index, fixture)| {
                let kind = fixture["kind"].as_str().unwrap();
                let payload = fixture["payload"].clone();
                serde_json::from_value::<TimelineItem>(json!({
                    "id": format!("timeline_{}", index + 1),
                    "sessionId": "session_current",
                    "sequence": index + 1,
                    "timestampMs": index + 1,
                    "source": if kind == "user_message" { "user" } else { "agent" },
                    "kind": kind,
                    "correlationId": null,
                    "providerCorrelationId": null,
                    "redactionState": "none",
                    "payload": payload
                }))
                .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(timeline_kind_coverage(&items).len(), 19);
        let rows = timeline_rows(&items);
        assert_eq!(rows.len(), 18);
        assert_eq!(rows.iter().map(|row| row.item_ids.len()).sum::<usize>(), 19);
        assert!(rows.iter().any(|row| {
            row.kind == TimelineRowKind::PermissionRequest && !row.pending_permission
        }));
        assert!(
            rows.iter()
                .any(|row| row.kind == TimelineRowKind::Error && row.failed)
        );
        assert!(rows.iter().any(|row| {
            row.kind == TimelineRowKind::ElicitationRequest && !row.pending_permission
        }));
        assert!(rows.iter().any(|row| {
            row.kind == TimelineRowKind::AgentMessage && !row.streaming && row.item_ids.len() == 2
        }));
        assert!(
            rows.iter()
                .find(|row| row.kind == TimelineRowKind::FileOperation)
                .is_some_and(|row| row.file_path.as_deref() == Some("src/lib.rs"))
        );
    }

    #[test]
    fn large_timeline_and_streaming_projection_stay_row_bounded() {
        let session_id = VibexSessionId::parse("session_current").unwrap();
        let history = (1..=5_000)
            .map(|sequence| {
                item(
                    sequence,
                    None,
                    TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                        level: vibex_core::SystemNoticeLevel::Info,
                        message: format!("notice {sequence}"),
                    }),
                )
            })
            .collect::<Vec<_>>();
        let mut model = crate::TimelineModel::default();
        model.replace_authoritative(session_id, history);
        assert_eq!(model.rows().len(), 5_000);

        let streaming = (1..=1_800)
            .map(|sequence| {
                item(
                    sequence,
                    Some("correlation_stream"),
                    TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                        text_delta: "x".into(),
                        chunk_index: sequence as u32 - 1,
                        phase: None,
                    }),
                )
            })
            .collect::<Vec<_>>();
        let rows = timeline_rows(&streaming);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].body.len(), 1_800);
        assert_eq!(rows[0].item_ids.len(), 2);
        assert_eq!(rows[0].item_ids[0], streaming[0].id.as_str());
        assert_eq!(rows[0].item_ids[1], streaming[1_799].id.as_str());
        assert_eq!(rows[0].first_sequence, 1);
        assert_eq!(rows[0].last_sequence, 1_800);
    }

    #[test]
    fn large_conversation_projection_stays_turn_bounded() {
        let items = (0..2_500_i64)
            .flat_map(|turn_index| {
                let user_sequence = turn_index * 2 + 1;
                let agent_sequence = user_sequence + 1;
                [
                    item(
                        user_sequence,
                        None,
                        TimelinePayload::UserMessage(UserMessagePayload {
                            text: format!("message {turn_index}"),
                            attachments: Vec::new(),
                            ..Default::default()
                        }),
                    ),
                    item(
                        agent_sequence,
                        None,
                        TimelinePayload::AgentMessage(AgentMessagePayload {
                            text: format!("response {turn_index}"),
                            is_final: true,
                        }),
                    ),
                ]
            })
            .collect::<Vec<_>>();

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);

        assert_eq!(turns.len(), 2_500);
        assert_eq!(
            turns.iter().map(|turn| turn.item_count).sum::<usize>(),
            5_000
        );
        assert!(turns.iter().all(|turn| {
            turn.user_row.is_some() && turn.conclusion_row.is_some() && turn.process_rows.is_empty()
        }));
    }

    #[test]
    #[ignore = "five-minute wall-clock GPUI stream/session-switch soak gate"]
    fn agent_stream_switch_soak_is_bounded() {
        let duration_seconds = std::env::var("VIBEX_AGENT_SOAK_SECONDS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(300)
            .max(1);
        let sessions = [
            VibexSessionId::parse("session_soak_a").unwrap(),
            VibexSessionId::parse("session_soak_b").unwrap(),
        ];
        let mut active_index = 0_usize;
        let mut model = crate::TimelineModel::default();
        model.replace_authoritative(sessions[active_index].clone(), Vec::new());
        let started = std::time::Instant::now();
        let mut tick = 0_i64;
        let mut max_rows = 0_usize;
        let mut max_items = 0_usize;

        while started.elapsed() < std::time::Duration::from_secs(duration_seconds) {
            tick += 1;
            if tick % 30 == 0 {
                active_index = 1 - active_index;
                model.replace_authoritative(sessions[active_index].clone(), Vec::new());
            }
            let active = sessions[active_index].clone();
            let stale = sessions[1 - active_index].clone();
            let sequence = tick % 30 + 1;
            let active_item = TimelineItem {
                session_id: active.clone(),
                ..item(
                    sequence,
                    Some("correlation_soak"),
                    TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                        text_delta: "x".into(),
                        chunk_index: sequence as u32 - 1,
                        phase: None,
                    }),
                )
            };
            assert!(model.apply_live(vibex_core::TimelineLiveEvent {
                session_id: active,
                sequence,
                item: active_item,
            }));
            let stale_item = TimelineItem {
                session_id: stale.clone(),
                ..item(
                    sequence,
                    Some("correlation_stale"),
                    TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                        text_delta: "stale".into(),
                        chunk_index: sequence as u32 - 1,
                        phase: None,
                    }),
                )
            };
            assert!(!model.apply_live(vibex_core::TimelineLiveEvent {
                session_id: stale,
                sequence,
                item: stale_item,
            }));
            let rows = model.rows();
            max_rows = max_rows.max(rows.len());
            max_items = max_items.max(rows.iter().map(|row| row.item_ids.len()).sum());
            assert!(
                max_rows <= 1,
                "stream projection must remain one affected row"
            );
            assert!(
                max_items <= 30,
                "session switches must bound active stream items"
            );
            std::thread::sleep(std::time::Duration::from_millis(33));
        }

        assert!(tick >= duration_seconds as i64 * 25);
    }

    /// The transcript says who answered a card, not just what the answer was.
    ///
    /// A parent Agent may answer its own child's approval. If the row only said
    /// "Approved", a reader would reasonably conclude they had allowed it — and
    /// they never saw it.
    #[test]
    fn a_permission_row_names_the_owning_agent_when_it_answered() {
        let request_id = vibex_core::RequestId::new();
        let resolution = |responder| {
            item(
                1,
                None,
                TimelinePayload::PermissionResolution(vibex_core::PermissionResolution {
                    request_id: request_id.clone(),
                    session_id: VibexSessionId::parse("session_current").unwrap(),
                    response: vibex_core::PermissionResponseKind::Approve,
                    responder_device_id: None,
                    provider_resolution_id: None,
                    note: None,
                    resolved_at_ms: 1,
                    responder,
                }),
            )
        };

        let by_parent = timeline_rows(&[resolution(Some(
            vibex_core::ApprovalResponder::ParentAgent {
                session_id: VibexSessionId::parse("session_parent").unwrap(),
                task_id: AgentDelegationId::new(),
            },
        ))]);
        assert!(
            by_parent[0].body.contains("answered by the owning Agent"),
            "got {:?}",
            by_parent[0].body
        );

        let by_human = timeline_rows(&[resolution(Some(vibex_core::ApprovalResponder::Human))]);
        assert!(
            !by_human[0].body.contains("answered by the owning Agent"),
            "a human approval must not be attributed to an Agent: {:?}",
            by_human[0].body
        );
    }

    #[test]
    fn predicted_input_system_notices_are_omitted_from_timeline_rows() {
        let mut predicted = item(
            1,
            None,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "Run the desktop tests".into(),
            }),
        );
        predicted.provider_correlation_id = Some(format!(
            "{}item_user_1",
            vibex_core::VIBEX_USE_PREDICTED_INPUT_CORRELATION_PREFIX
        ));
        let visible = item(
            2,
            None,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "Regular notice".into(),
            }),
        );

        let rows = timeline_rows(&[predicted, visible]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, TimelineRowKind::SystemNotice);
        assert_eq!(rows[0].body, "Regular notice");
    }

    #[test]
    fn predicted_session_input_from_items_follows_newest_user_turn() {
        let user_one = item(
            1,
            None,
            TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                text: "First prompt".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        );
        let mut first_prediction = item(
            2,
            None,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "First guess".into(),
            }),
        );
        first_prediction.provider_correlation_id = Some(format!(
            "{}{}",
            vibex_core::VIBEX_USE_PREDICTED_INPUT_CORRELATION_PREFIX,
            user_one.id
        ));
        let mut updated_prediction = item(
            3,
            None,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "Updated guess".into(),
            }),
        );
        updated_prediction.provider_correlation_id = Some(format!(
            "{}{}",
            vibex_core::VIBEX_USE_PREDICTED_INPUT_CORRELATION_PREFIX,
            user_one.id
        ));

        let extracted = predicted_session_input_from_items(&[
            user_one.clone(),
            first_prediction.clone(),
            updated_prediction.clone(),
        ]);
        assert_eq!(
            extracted,
            Some(PredictedSessionInput {
                item_id: updated_prediction.id.to_string(),
                text: "Updated guess".into(),
            })
        );

        let user_two = item(
            4,
            None,
            TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                text: "Second prompt".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        );
        assert_eq!(
            predicted_session_input_from_items(&[
                user_one,
                first_prediction,
                updated_prediction,
                user_two,
            ]),
            None
        );
    }

    #[test]
    fn agent_initiated_turn_splits_conversation_without_erasing_prior_conclusion() {
        let user_prompt = item(
            1,
            None,
            TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                text: "Run tests in the background".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        );
        let first_answer = item(
            2,
            None,
            TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: "Started the background test run.".into(),
                is_final: true,
            }),
        );
        let mut agent_turn_notice = item(
            3,
            None,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "The agent continued on its own after its turn ended.".into(),
            }),
        );
        agent_turn_notice.source = vibex_core::TimelineSource::System;
        agent_turn_notice.provider_correlation_id = Some(format!(
            "{}agent-turn-1",
            vibex_core::AGENT_INITIATED_TURN_CORRELATION_PREFIX
        ));
        let streaming_thought = item(
            4,
            None,
            TimelinePayload::Reasoning(vibex_core::ReasoningPayload {
                text: "Checking background exit code".into(),
                is_final: false,
            }),
        );

        let streaming_items = vec![
            user_prompt.clone(),
            first_answer.clone(),
            agent_turn_notice.clone(),
            streaming_thought.clone(),
        ];
        assert_eq!(
            vibex_core::latest_timeline_turn_ended_normally(&streaming_items),
            Some(false)
        );
        let streaming_turns =
            timeline_conversation_turns(&streaming_items, Some(AgentSessionState::Running), false);
        assert_eq!(streaming_turns.len(), 2);
        assert_eq!(
            streaming_turns[0]
                .conclusion_row
                .as_ref()
                .map(|row| row.body.as_str()),
            Some("Started the background test run.")
        );
        assert!(streaming_turns[0].complete);
        assert!(streaming_turns[0].superseded);
        assert!(streaming_turns[1].user_row.is_none());
        assert!(!streaming_turns[1].complete);
        assert_eq!(
            streaming_turns[1].live_status.as_deref(),
            Some("Checking background exit code")
        );
        assert!(
            streaming_turns[1]
                .process_rows
                .iter()
                .any(|row| row.kind == TimelineRowKind::SystemNotice
                    && row.body == "The agent continued on its own after its turn ended.")
        );

        let second_answer = item(
            5,
            None,
            TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: "Background tests passed.".into(),
                is_final: true,
            }),
        );
        let settled_items = vec![
            user_prompt,
            first_answer,
            agent_turn_notice,
            streaming_thought,
            second_answer,
        ];
        assert_eq!(
            vibex_core::latest_timeline_turn_ended_normally(&settled_items),
            Some(true)
        );
        let settled_turns =
            timeline_conversation_turns(&settled_items, Some(AgentSessionState::Idle), false);
        assert_eq!(settled_turns.len(), 2);
        assert_eq!(
            settled_turns[0]
                .conclusion_row
                .as_ref()
                .map(|row| row.body.as_str()),
            Some("Started the background test run.")
        );
        assert!(settled_turns[1].user_row.is_none());
        assert!(settled_turns[1].complete);
        assert_eq!(
            settled_turns[1]
                .conclusion_row
                .as_ref()
                .map(|row| row.body.as_str()),
            Some("Background tests passed.")
        );
    }

    #[test]
    fn timeline_projection_hides_system_continuations_and_quiet_replies() {
        let session_id = VibexSessionId::parse("session_hidden_system").unwrap();
        let make_item = |seq: i64,
                         source: TimelineSource,
                         kind: TimelineItemKind,
                         provider_correlation_id: Option<&str>,
                         payload: TimelinePayload| TimelineItem {
            id: TimelineItemId::parse(format!("timeline_hidden_{seq}")).unwrap(),
            session_id: session_id.clone(),
            sequence: seq,
            timestamp_ms: 1_700_000_000_000 + seq * 1_000,
            source,
            kind,
            payload,
            correlation_id: None,
            provider_correlation_id: provider_correlation_id.map(str::to_string),
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        };

        let items = vec![
            make_item(
                1,
                TimelineSource::User,
                TimelineItemKind::UserMessage,
                None,
                TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                    text: "[From Routine: Daily Check · routine · authority=owner_routine]\nCheck repo".into(),
                    attachments: Vec::new(),
                    delivery: vibex_core::UserMessageDelivery::Prompt,
                    provenance: vibex_core::MessageProvenance::SystemContinuation {
                        policy_id: "scheduled_task".into(),
                        trigger_event_id: "run-1".into(),
                    },
                    mentions: Vec::new(),
                }),
            ),
            make_item(
                2,
                TimelineSource::System,
                TimelineItemKind::SystemNotice,
                Some("vibex:bot:noop:wait-1"),
                TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                    level: vibex_core::SystemNoticeLevel::Info,
                    message: "Bot noop (silent): nothing to report".into(),
                }),
            ),
            make_item(
                3,
                TimelineSource::Agent,
                TimelineItemKind::AgentMessage,
                None,
                TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                    text: "[[QUIET]]".into(),
                    is_final: true,
                }),
            ),
            make_item(
                4,
                TimelineSource::User,
                TimelineItemKind::UserMessage,
                None,
                TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                    text: "帮我看下最新提交".into(),
                    attachments: Vec::new(),
                    delivery: vibex_core::UserMessageDelivery::Prompt,
                    provenance: vibex_core::MessageProvenance::HumanInput,
                    mentions: Vec::new(),
                }),
            ),
            make_item(
                5,
                TimelineSource::Agent,
                TimelineItemKind::AgentMessage,
                None,
                TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                    text: "最新提交一切正常。".into(),
                    is_final: true,
                }),
            ),
        ];

        let rows = timeline_rows_from_refs(&items.iter().collect::<Vec<_>>());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].kind, TimelineRowKind::UserMessage);
        assert_eq!(rows[0].body, "帮我看下最新提交");
        assert_eq!(rows[1].kind, TimelineRowKind::AgentMessage);
        assert_eq!(rows[1].body, "最新提交一切正常。");

        let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Idle), false);
        assert_eq!(turns.len(), 1);
        assert_eq!(
            turns[0].user_row.as_ref().map(|r| r.body.as_str()),
            Some("帮我看下最新提交")
        );
        assert_eq!(
            turns[0].conclusion_row.as_ref().map(|r| r.body.as_str()),
            Some("最新提交一切正常。")
        );
    }
}
