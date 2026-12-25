use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use vibex_backend::{
    AgentBackend, BackendError, BackendEvent, BackendFuture, BackendOperation, BackendResult,
    DomainCapabilities, MutationRequest,
};
use vibex_core::{
    AgentSession, AgentSessionRuntimeSelectionState, AgentSessionState, ContinueAgentTurnRequest,
    CreateAgentSessionRequest, DismissUiSurfaceRequest, ElicitationAnswerValue,
    ElicitationFieldKind, ElicitationRequest, ElicitationRequestStatus, ElicitationResolution,
    ElicitationResolutionAction, FetchTimelineRequest, PermissionRequestStatus,
    ReadUiSurfaceHtmlRequest, ReadUiSurfaceHtmlResponse, ReadUiSurfaceSnapshotRequest,
    ReadUiSurfaceSnapshotResponse, RenameAgentSessionRequest, ResolveElicitationRequest,
    ResolvePermissionRequest, SendAgentMessageRequest, SessionRuntimeOptionCatalog,
    SubmitUiSurfaceRequest, TimelineItem, TimelineItemId, TimelineLiveEvent, TimelinePage,
    TimelinePayload, TimelinePayloadDepth, UiSurfaceId, VibexError, VibexResult, VibexSessionId,
};
use vibex_desktop_model::{
    AgentSidebarRow, ReasoningDisplayMode, SidebarState, TimelineConversationTurn, TimelineModel,
    project_sidebar_rows,
};

use crate::{
    AgentWorkflowView, ApprovalSurfaceModel, AsyncPhase, AsyncState, ElicitationSurfaceModel,
    ResolvedUiSurface, ShellKind, WorkflowViewGeneration, resolve_session_ui_surfaces,
    waiting_ui_surfaces,
};

/// The state a layout should show for a session.
///
/// A terminal-mode session's persisted state answers "is this session open",
/// while the Agent inside its PTY answers the question every list actually asks:
/// is it working, is it parked on the reader, has it settled. The projection
/// itself lives on [`AgentSession::display_state`] so every surface — the
/// desktop drawer, the phone list, the TUI, and the workspace aggregates built
/// in `vibex-desktop-model` — folds the observation in the same way, and
/// `Unknown` keeps the lifecycle state rather than inventing a state the reader
/// would act on.
pub fn display_state(session: &AgentSession) -> AgentSessionState {
    session.display_state()
}

/// Whether the reader is looking at a session whose interface is a terminal.
///
/// A layout uses this to say where the conversation lives instead of drawing an
/// empty timeline and a composer whose messages the runtime would refuse.
pub fn is_terminal_session(session: &AgentSession) -> bool {
    session.transport.is_terminal()
}

pub const AGENT_TIMELINE_PAGE_LIMIT: u32 = 500;
/// How many conversational turns one page covers.
///
/// Turns are the unit a reader thinks in, so a page that ends on a turn
/// boundary never shows half a question-answer pair. Eight covers a screen or
/// two of ordinary turns while keeping a cold open to a single round trip.
pub const AGENT_TIMELINE_TURN_LIMIT: u32 = 8;
/// Upper bound on the payload cost of one page.
///
/// Item counts alone cannot bound a page: one file operation snapshot can
/// outweigh hundreds of messages. A megabyte is roughly a screensful of
/// rendered conversation and is what makes a cold open over a phone connection
/// predictable instead of proportional to the session's history.
pub const AGENT_TIMELINE_PAGE_BYTES: u32 = 1_048_576;
/// How many older-history pages may be in flight at once.
///
/// Two is what prefetch needs: the reader is still scrolling through the page
/// that just arrived while the next one is already on its way, so reaching the
/// top does not mean waiting.
pub const AGENT_TIMELINE_OLDER_MAX_IN_FLIGHT: usize = 2;
pub const AGENT_TIMELINE_MAX_ITEMS: usize = 20_000;
/// How much a resumed load may pull before re-opening beats patching.
///
/// The point of a windowed open is that what a reader waits for does not grow
/// with the session. Resuming from a prefix that a long background run left
/// far behind would do exactly that, so past this bound the prefix is dropped
/// and the newest window is read again.
pub const AGENT_TIMELINE_RESUME_MAX_ITEMS: usize = 2_000;
/// Bounded LRU over previously loaded sessions. Switching back to a cached
/// session renders its stored authoritative prefix immediately and refreshes
/// only the newer tail instead of re-paginating the whole timeline.
pub const AGENT_SESSION_CACHE_SESSION_LIMIT: usize = 20;
/// The fewest cached sessions that survive eviction, whatever the byte budget
/// says. Switching back and forth between a handful of conversations is the
/// common case, and a byte budget alone would evict all of them for one very
/// long session.
pub const AGENT_SESSION_CACHE_MIN_SESSIONS: usize = 3;
/// Total cached payload bytes across all sessions.
///
/// Payload bytes, not item counts, are what a phone actually runs out of:
/// eight thousand streamed deltas and eight thousand file snapshots are the
/// same count and three orders of magnitude apart in size.
pub const AGENT_SESSION_CACHE_BYTE_BUDGET: usize = 32 * 1024 * 1024;

fn session_update_is_current(existing: &AgentSession, incoming: &AgentSession) -> bool {
    incoming.updated_at_ms >= existing.updated_at_ms
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElicitationDraftValue {
    Text(String),
    Boolean(bool),
    MultiSelect(BTreeSet<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElicitationFormDraft {
    pub request_id: vibex_core::RequestId,
    pub values: BTreeMap<String, ElicitationDraftValue>,
}

impl ElicitationFormDraft {
    pub fn from_request(request: &ElicitationRequest) -> Self {
        let values = request
            .fields
            .iter()
            .filter_map(|field| {
                let value = match &field.kind {
                    ElicitationFieldKind::Text { default, .. }
                    | ElicitationFieldKind::Number { default, .. } => {
                        default.clone().map(ElicitationDraftValue::Text)
                    }
                    ElicitationFieldKind::Integer { default, .. } => {
                        default.map(|value| ElicitationDraftValue::Text(value.to_string()))
                    }
                    ElicitationFieldKind::Boolean { default } => {
                        default.map(ElicitationDraftValue::Boolean)
                    }
                    ElicitationFieldKind::MultiSelect { default, .. } => Some(
                        ElicitationDraftValue::MultiSelect(default.iter().cloned().collect()),
                    ),
                    ElicitationFieldKind::Unsupported { .. } => None,
                }?;
                Some((field.id.clone(), value))
            })
            .collect();
        Self {
            request_id: request.id.clone(),
            values,
        }
    }

    pub fn set_text(&mut self, field_id: impl Into<String>, value: impl Into<String>) {
        self.values
            .insert(field_id.into(), ElicitationDraftValue::Text(value.into()));
    }

    pub fn set_boolean(&mut self, field_id: impl Into<String>, value: bool) {
        self.values
            .insert(field_id.into(), ElicitationDraftValue::Boolean(value));
    }

    pub fn select_option(&mut self, field_id: impl Into<String>, value: impl Into<String>) {
        self.set_text(field_id, value);
    }

    pub fn toggle_multi_option(&mut self, field_id: impl Into<String>, value: impl Into<String>) {
        let field_id = field_id.into();
        let value = value.into();
        let selected = self
            .values
            .entry(field_id)
            .or_insert_with(|| ElicitationDraftValue::MultiSelect(BTreeSet::new()));
        if let ElicitationDraftValue::MultiSelect(selected) = selected
            && !selected.insert(value.clone())
        {
            selected.remove(&value);
        }
    }

    pub fn text(&self, field_id: &str) -> Option<&str> {
        match self.values.get(field_id) {
            Some(ElicitationDraftValue::Text(value)) => Some(value),
            _ => None,
        }
    }

    pub fn boolean(&self, field_id: &str) -> Option<bool> {
        match self.values.get(field_id) {
            Some(ElicitationDraftValue::Boolean(value)) => Some(*value),
            _ => None,
        }
    }

    pub fn multi_selected(&self, field_id: &str, value: &str) -> bool {
        matches!(
            self.values.get(field_id),
            Some(ElicitationDraftValue::MultiSelect(selected)) if selected.contains(value)
        )
    }

    pub fn resolve_request(
        &self,
        request: &ElicitationRequest,
        action: ElicitationResolutionAction,
        resolved_at_ms: i64,
    ) -> VibexResult<ResolveElicitationRequest> {
        if self.request_id != request.id {
            return Err(VibexError::validation(
                "elicitation_draft_request_mismatch",
                "input draft belongs to another request",
            ));
        }
        let mut answers = BTreeMap::new();
        if action == ElicitationResolutionAction::Accept {
            for field in &request.fields {
                let answer = match (&field.kind, self.values.get(&field.id)) {
                    (
                        ElicitationFieldKind::Text { .. },
                        Some(ElicitationDraftValue::Text(value)),
                    ) if field.required || !value.is_empty() => {
                        Some(ElicitationAnswerValue::String(value.clone()))
                    }
                    (
                        ElicitationFieldKind::Number { .. },
                        Some(ElicitationDraftValue::Text(value)),
                    ) if field.required || !value.is_empty() => {
                        Some(ElicitationAnswerValue::Number(value.clone()))
                    }
                    (
                        ElicitationFieldKind::Integer { .. },
                        Some(ElicitationDraftValue::Text(value)),
                    ) if field.required || !value.is_empty() => Some(
                        ElicitationAnswerValue::Integer(value.parse::<i64>().map_err(|_| {
                            VibexError::validation(
                                "elicitation_answer_invalid",
                                "integer answer is invalid",
                            )
                            .with_diagnostic("fieldId", &field.id)
                        })?),
                    ),
                    (
                        ElicitationFieldKind::Boolean { .. },
                        Some(ElicitationDraftValue::Boolean(value)),
                    ) => Some(ElicitationAnswerValue::Boolean(*value)),
                    (ElicitationFieldKind::Boolean { .. }, None) if field.required => {
                        Some(ElicitationAnswerValue::Boolean(false))
                    }
                    (
                        ElicitationFieldKind::MultiSelect { .. },
                        Some(ElicitationDraftValue::MultiSelect(values)),
                    ) if field.required || !values.is_empty() => Some(
                        ElicitationAnswerValue::StringArray(values.iter().cloned().collect()),
                    ),
                    (ElicitationFieldKind::Unsupported { .. }, _) if field.required => {
                        return Err(VibexError::capability(
                            "elicitation_required_field_unsupported",
                            "a required input field is not supported by this client",
                        )
                        .with_diagnostic("fieldId", &field.id));
                    }
                    _ => None,
                };
                if let Some(answer) = answer {
                    answers.insert(field.id.clone(), answer);
                }
            }
        }
        let resolution = ElicitationResolution {
            request_id: request.id.clone(),
            session_id: request.session_id.clone(),
            action,
            answers,
            responder_device_id: None,
            resolved_at_ms,
        };
        request.validate_resolution(&resolution)?;
        Ok(ResolveElicitationRequest {
            session_id: request.session_id.clone(),
            request_id: request.id.clone(),
            resolution,
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentConnectionState {
    #[default]
    Online,
    Reconnecting,
    Offline,
}

#[derive(Clone, PartialEq, Eq)]
pub struct AgentWorkflowState {
    pub generation: WorkflowViewGeneration,
    /// Advances only when the selected session changes. Authoritative
    /// same-session refetches must not invalidate in-flight mutations.
    pub mutation_generation: WorkflowViewGeneration,
    pub selected_session_id: Option<VibexSessionId>,
    pub sessions: AsyncState<Vec<AgentSession>>,
    pub active_session: AsyncState<AgentSession>,
    pub timeline_status: AsyncState<()>,
    pub timeline: TimelineModel,
    pub runtime_options: AsyncState<SessionRuntimeOptionCatalog>,
    pub runtime_selection: AsyncState<AgentSessionRuntimeSelectionState>,
    pub latest_mutation: AsyncState<Vec<TimelineItem>>,
    pub connection: AgentConnectionState,
    pub last_runtime_event: Option<vibex_core::RuntimeSessionEvent>,
    /// Whether the authoritative projection is known to have history below
    /// its oldest item. Only an authoritative load or an applied older page
    /// updates it, so it never guesses from a gap in the sequence numbers.
    pub timeline_has_older: bool,
    /// In-flight state of an older-page fetch. Prefetch keeps more than one
    /// page on the way, so this reports whether any is outstanding rather than
    /// acting as the admission guard itself.
    pub timeline_older_status: AsyncState<()>,
    /// How many older pages are outstanding right now.
    pub(crate) timeline_older_in_flight: usize,
    /// Payloads read back at full depth, keyed by the sequence they belong to.
    ///
    /// A summary page replaces its items wholesale, so detail stored on the
    /// item itself would be lost by the next refresh and an activity the
    /// reader had opened would close under them. Keying it by sequence keeps
    /// the opened detail across a refresh.
    timeline_details: BTreeMap<i64, (TimelineItemId, TimelinePayload)>,
    pending_mutations: BTreeMap<String, AgentMutationKind>,
    pending_permission_resolutions: BTreeSet<String>,
    pending_elicitation_resolutions: BTreeSet<String>,
}

impl fmt::Debug for AgentWorkflowState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentWorkflowState")
            .field("generation", &self.generation)
            .field("selected_session_id", &self.selected_session_id)
            .field("sessions_phase", &self.sessions.phase)
            .field("has_sessions", &self.sessions.value.is_some())
            .field("active_session_phase", &self.active_session.phase)
            .field("has_active_session", &self.active_session.value.is_some())
            .field("timeline_status", &self.timeline_status.phase)
            .field("timeline_item_count", &self.timeline.items.len())
            .field("timeline_has_older", &self.timeline_has_older)
            .field("timeline_oldest_sequence", &self.timeline_oldest_sequence())
            .field("timeline_older_phase", &self.timeline_older_status.phase)
            .field("timeline_older_in_flight", &self.timeline_older_in_flight)
            .field("timeline_detail_count", &self.timeline_details.len())
            .field("runtime_options_phase", &self.runtime_options.phase)
            .field("runtime_selection_phase", &self.runtime_selection.phase)
            .field("latest_mutation_phase", &self.latest_mutation.phase)
            .field("connection", &self.connection)
            .field("has_runtime_event", &self.last_runtime_event.is_some())
            .field("pending_mutation_count", &self.pending_mutations.len())
            .field(
                "pending_permission_resolution_count",
                &self.pending_permission_resolutions.len(),
            )
            .field(
                "pending_elicitation_resolution_count",
                &self.pending_elicitation_resolutions.len(),
            )
            .finish()
    }
}

impl Default for AgentWorkflowState {
    fn default() -> Self {
        Self {
            generation: WorkflowViewGeneration::default(),
            mutation_generation: WorkflowViewGeneration::default(),
            selected_session_id: None,
            sessions: AsyncState::default(),
            active_session: AsyncState::default(),
            timeline_status: AsyncState::default(),
            timeline: TimelineModel::default(),
            runtime_options: AsyncState::default(),
            runtime_selection: AsyncState::default(),
            latest_mutation: AsyncState::default(),
            connection: AgentConnectionState::Online,
            last_runtime_event: None,
            timeline_has_older: false,
            timeline_older_status: AsyncState::default(),
            timeline_older_in_flight: 0,
            timeline_details: BTreeMap::new(),
            pending_mutations: BTreeMap::new(),
            pending_permission_resolutions: BTreeSet::new(),
            pending_elicitation_resolutions: BTreeSet::new(),
        }
    }
}

impl AgentWorkflowState {
    /// Oldest sequence in the authoritative projection, if any.
    ///
    /// Derived rather than stored: every path that rewrites `timeline` would
    /// otherwise have to remember to keep a second copy in step.
    pub fn timeline_oldest_sequence(&self) -> Option<i64> {
        self.timeline.items.first().map(|item| item.sequence)
    }

    pub fn view(&self, sidebar: &SidebarState, query: &str, shell: ShellKind) -> AgentWorkflowView {
        AgentWorkflowView {
            generation: self.generation.0,
            sessions: self.sidebar_rows(sidebar, query),
            active_session: self.active_session.value.clone(),
            timeline_rows: self.timeline.rows(),
            conversation_turns: self.conversation_turns(),
            approvals: self.approval_surfaces(shell),
            elicitations: self.elicitation_surfaces(shell),
            connection: self.connection,
        }
    }

    pub fn sidebar_rows(&self, sidebar: &SidebarState, query: &str) -> Vec<AgentSidebarRow> {
        project_sidebar_rows(
            self.sessions.value.as_deref().unwrap_or_default(),
            sidebar,
            query,
        )
    }

    pub fn conversation_turns(&self) -> Vec<TimelineConversationTurn> {
        self.conversation_turns_with_reasoning_mode(ReasoningDisplayMode::LatestAtBottom)
    }

    /// Whether the last turn could still be receiving output.
    ///
    /// The runtime's session state is the authority, and a just-accepted send
    /// counts as running while the snapshot catches up — the same rule the
    /// conversation projection applies.
    pub fn is_turn_live(&self) -> bool {
        let pending_turn = self.pending_mutations.values().any(|kind| {
            matches!(
                kind,
                AgentMutationKind::SendMessage | AgentMutationKind::ContinueTurn
            )
        });
        if pending_turn {
            return true;
        }
        !matches!(
            self.active_session
                .value
                .as_ref()
                .map(|session| session.state),
            Some(
                AgentSessionState::Idle
                    | AgentSessionState::Error
                    | AgentSessionState::Closed
                    | AgentSessionState::Archived
            )
        )
    }

    /// The timeline as rows, with the liveness of each turn settled.
    ///
    /// [`crate::TimelineModel::rows`] is state-free: it cannot know that the
    /// runtime has finished the turn, so a provider that streams its answer as
    /// deltas and never sends a final message leaves a row marked `streaming`
    /// for the rest of the session — and a client that draws a spinner from
    /// that flag keeps saying "running" over a finished answer. Only the last
    /// turn can still be live, and only while the runtime says so; everything
    /// else is settled here, once, for every client that renders rows.
    pub fn transcript_rows(&self) -> Vec<vibex_desktop_model::TimelineRow> {
        let mut rows = self.timeline.rows();
        let live = self.is_turn_live();
        let last_turn = rows
            .iter()
            .filter_map(|row| row.turn_id.clone())
            .next_back();
        for row in &mut rows {
            if !row.streaming {
                continue;
            }
            let is_last_turn = row.turn_id.is_some() && row.turn_id == last_turn;
            if !live || !is_last_turn {
                row.streaming = false;
            }
        }
        rows
    }

    /// Project the authoritative timeline using an explicit presentation mode
    /// so clients rendering the full timeline do not fall back to the legacy
    /// bottom-only reasoning adapter.
    pub fn conversation_turns_with_reasoning_mode(
        &self,
        reasoning_display_mode: ReasoningDisplayMode,
    ) -> Vec<TimelineConversationTurn> {
        let session_state = self
            .active_session
            .value
            .as_ref()
            .map(|session| session.state);
        let pending_turn = self.pending_mutations.values().any(|kind| {
            matches!(
                kind,
                AgentMutationKind::SendMessage | AgentMutationKind::ContinueTurn
            )
        });
        // The Desktop remains authoritative, but its session snapshot can lag a
        // just-accepted send/continue mutation. Keep that short gap visibly
        // running without mutating the cached authoritative session state.
        let session_state = if pending_turn
            && matches!(
                session_state,
                Some(AgentSessionState::Idle | AgentSessionState::Error)
            ) {
            Some(AgentSessionState::Running)
        } else {
            session_state
        };
        self.timeline.conversation_turns_with_reasoning_mode(
            session_state,
            pending_turn,
            reasoning_display_mode,
        )
    }

    pub fn approval_surfaces(&self, shell: ShellKind) -> Vec<ApprovalSurfaceModel> {
        let mut resolved = BTreeSet::new();
        for item in &self.timeline.items {
            if let TimelinePayload::PermissionResolution(resolution) = &item.payload {
                resolved.insert(resolution.request_id.to_string());
            }
        }
        let mut seen = BTreeSet::new();
        self.timeline
            .items
            .iter()
            .filter_map(|item| match &item.payload {
                TimelinePayload::PermissionRequest(request)
                    if request.status == PermissionRequestStatus::Pending
                        && !resolved.contains(request.id.as_str())
                        && seen.insert(request.id.to_string()) =>
                {
                    Some(ApprovalSurfaceModel::from_request(request, shell))
                }
                _ => None,
            })
            .collect()
    }

    pub fn pending_permission_resolution(&self, request_id: &str) -> bool {
        self.pending_permission_resolutions.contains(request_id)
    }

    pub fn elicitation_surfaces(&self, shell: ShellKind) -> Vec<ElicitationSurfaceModel> {
        let resolved = self
            .timeline
            .items
            .iter()
            .filter_map(|item| match &item.payload {
                TimelinePayload::ElicitationResolution(resolution) => {
                    Some(resolution.request_id.to_string())
                }
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        let mut seen = BTreeSet::new();
        self.timeline
            .items
            .iter()
            .filter_map(|item| match &item.payload {
                TimelinePayload::ElicitationRequest(request)
                    if request.status == ElicitationRequestStatus::Pending
                        && !resolved.contains(request.id.as_str())
                        && seen.insert(request.id.to_string()) =>
                {
                    Some(ElicitationSurfaceModel::from_request(request, shell))
                }
                _ => None,
            })
            .collect()
    }

    pub fn pending_elicitation_resolution(&self, request_id: &str) -> bool {
        self.pending_elicitation_resolutions.contains(request_id)
    }

    pub fn ui_surfaces(&self) -> BTreeMap<UiSurfaceId, ResolvedUiSurface> {
        resolve_session_ui_surfaces(&self.timeline.items)
    }

    pub fn waiting_ui_surfaces(&self) -> Vec<ResolvedUiSurface> {
        waiting_ui_surfaces(&self.timeline.items)
    }

    pub fn pinned_ui_surfaces(&self) -> Vec<ResolvedUiSurface> {
        crate::ui_surface::pinned_ui_surfaces(&self.timeline.items)
    }
}

/// What a timeline load is for.
///
/// A bare sequence could not say whether a load was rebuilding the whole
/// projection or resuming a cached one, and the two differ in how their answer
/// is applied as well as in what they ask for. Naming the kind keeps that
/// decision at the point the ticket is issued instead of re-deriving it from a
/// number at every call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineLoadKind {
    /// The newest window: a cold open, or a full rebuild after a gap.
    Cold,
    /// Only the tail above this sequence, merged into a restored prefix.
    Tail(i64),
    /// The page of history below this sequence.
    Before(i64),
}

impl TimelineLoadKind {
    /// The sequence the fetch resumes after, if it resumes at all.
    pub const fn after_sequence(self) -> Option<i64> {
        match self {
            Self::Cold | Self::Before(_) => None,
            Self::Tail(sequence) => Some(sequence),
        }
    }

    /// Whether the answer merges into an existing projection instead of
    /// replacing it.
    pub const fn resumes_prefix(self) -> bool {
        matches!(self, Self::Tail(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSessionLoadTicket {
    pub generation: WorkflowViewGeneration,
    pub session_id: VibexSessionId,
    pub load: TimelineLoadKind,
}

/// Identifies one older-history fetch.
///
/// The cursor is fixed when the request starts, so a page that comes back
/// after the reader kept scrolling is still validated against the window it
/// was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTimelineBeforeTicket {
    pub generation: WorkflowViewGeneration,
    pub session_id: VibexSessionId,
    /// Every item in the answered page must sit strictly below this sequence.
    pub before_sequence: i64,
}

/// Identifies one tool-detail read.
///
/// Pages and live events carry summary payloads, so opening an activity asks
/// for exactly the item it is about to render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTimelineItemTicket {
    pub generation: WorkflowViewGeneration,
    pub session_id: VibexSessionId,
    pub sequence: i64,
}

/// Authoritative projection of a previously loaded session. The stored
/// timeline is a persisted prefix — complete when the client loaded the whole
/// history, a bounded window when it hydrated only the newest page — so
/// persisted items are immutable and a later refresh only needs the tail after
/// the stored end sequence. `timeline_has_older` records whether the backend
/// reported history below the stored window.
#[derive(Clone)]
struct CachedAgentSession {
    session: AgentSession,
    timeline: Vec<TimelineItem>,
    runtime_selection: Option<AgentSessionRuntimeSelectionState>,
    /// Whether the backend reported history below this window when it was
    /// stored. Restoring the cache restores that knowledge with it.
    timeline_has_older: bool,
}

/// Most-recently-used-first LRU keyed by session id, bounded by session count
/// and by the total payload bytes it holds.
#[derive(Clone, Default)]
struct AgentSessionCache {
    entries: Vec<(VibexSessionId, CachedAgentSession)>,
}

impl AgentSessionCache {
    fn take(&mut self, session_id: &VibexSessionId) -> Option<CachedAgentSession> {
        let index = self.entries.iter().position(|(id, _)| id == session_id)?;
        Some(self.entries.remove(index).1)
    }

    fn put(&mut self, entry: CachedAgentSession) {
        let entry_bytes = cached_session_bytes(&entry.timeline);
        if entry_bytes > AGENT_SESSION_CACHE_BYTE_BUDGET {
            // One session larger than the whole budget would evict every other
            // session and still not fit. Caching nothing is the honest answer;
            // switching back pays a refetch, which is what it would have paid
            // anyway.
            return;
        }
        self.entries.retain(|(id, _)| id != &entry.session.id);
        self.entries.insert(0, (entry.session.id.clone(), entry));
        while self.entries.len() > AGENT_SESSION_CACHE_SESSION_LIMIT
            || self.entries.len() > AGENT_SESSION_CACHE_MIN_SESSIONS
                && self
                    .entries
                    .iter()
                    .map(|(_, entry)| cached_session_bytes(&entry.timeline))
                    .sum::<usize>()
                    > AGENT_SESSION_CACHE_BYTE_BUDGET
        {
            self.entries.pop();
        }
    }
}

/// The payload cost of one cached session's timeline.
fn cached_session_bytes(timeline: &[TimelineItem]) -> usize {
    timeline
        .iter()
        .map(|item| item.payload.approximate_bytes())
        .fold(0_usize, usize::saturating_add)
}

#[derive(Clone, PartialEq, Eq)]
pub struct AgentSessionSnapshot {
    pub session: AgentSession,
    pub timeline: Vec<TimelineItem>,
    pub runtime_selection: Option<AgentSessionRuntimeSelectionState>,
    /// Whether the backend reported history below `timeline`.
    ///
    /// A client that hydrates a bounded newest window sets this from the page
    /// it fetched; the controller's own complete-prefix loader leaves it
    /// `false` because nothing precedes sequence 0.
    pub timeline_has_older: bool,
}

impl fmt::Debug for AgentSessionSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentSessionSnapshot")
            .field("session_id", &self.session.id)
            .field("timeline_item_count", &self.timeline.len())
            .field("has_runtime_selection", &self.runtime_selection.is_some())
            .field("timeline_has_older", &self.timeline_has_older)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentMutationKind {
    SendMessage,
    ContinueTurn,
    Interrupt,
    ResolvePermission,
    ResolveElicitation,
    CreateSession,
    RenameSession,
    ArchiveSession,
    DeleteSession,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMutationTicket {
    pub generation: WorkflowViewGeneration,
    pub session_id: VibexSessionId,
    pub request_id: String,
    pub kind: AgentMutationKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentEventDecision {
    Applied,
    IgnoredStale,
    NeedsAuthoritativeRefetch,
    Disconnected,
}

#[derive(Clone)]
pub struct AgentWorkflowController {
    backend: Arc<dyn AgentBackend>,
    capabilities: DomainCapabilities,
    pub state: AgentWorkflowState,
    session_cache: AgentSessionCache,
}

impl AgentWorkflowController {
    pub fn new(backend: Arc<dyn AgentBackend>, capabilities: DomainCapabilities) -> Self {
        Self {
            backend,
            capabilities,
            state: AgentWorkflowState::default(),
            session_cache: AgentSessionCache::default(),
        }
    }

    pub fn set_capabilities(&mut self, capabilities: DomainCapabilities) {
        self.capabilities = capabilities;
    }

    pub fn capabilities(&self) -> &DomainCapabilities {
        &self.capabilities
    }

    pub fn list_sessions(
        &self,
        include_archived: bool,
    ) -> BackendFuture<'static, Vec<AgentSession>> {
        if let Err(error) = self.require(BackendOperation::AgentListSessions) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.list_sessions(include_archived).await })
    }

    /// Brings the root-session catalogue up to date; see
    /// [`AgentBackend::sync_session_catalog`]. Gated like [`Self::list_sessions`],
    /// whose rows it returns.
    pub fn sync_session_catalog(
        &self,
        force_full: bool,
    ) -> BackendFuture<'static, vibex_backend::SessionCatalogSync> {
        if let Err(error) = self.require(BackendOperation::AgentListSessions) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.sync_session_catalog(force_full).await })
    }

    /// Commits a catalogue sync; see [`AgentBackend::commit_session_catalog`].
    pub fn commit_session_catalog(&self, token: u64) {
        self.backend.commit_session_catalog(token);
    }

    /// Forgets the catalogue revision; see [`AgentBackend::reset_session_catalog`].
    pub fn reset_session_catalog(&self) {
        self.backend.reset_session_catalog();
    }

    /// Replaces root navigation rows without changing an explicitly opened
    /// session. Team workers remain valid selections outside this root list.
    ///
    /// A row for the *open* session is that session's own state, so the page's
    /// copy is reconciled against it. This read is authoritative for every
    /// client, and for a remote client it is the only one that carries a
    /// session's state: an authority announces a turn it has settled as a
    /// sidebar invalidation and never as a session update, so a client that
    /// only stored the rows would keep drawing the turn as running until the
    /// reader re-opened the session by hand.
    pub fn apply_sessions(
        &mut self,
        result: BackendResult<Vec<AgentSession>>,
    ) -> BackendResult<()> {
        match result {
            Ok(sessions) => {
                if let Some(row) = self
                    .state
                    .selected_session_id
                    .as_ref()
                    .and_then(|selected| sessions.iter().find(|session| &session.id == selected))
                {
                    self.reconcile_open_session(row.clone());
                }
                self.state.sessions.resolve(sessions);
                Ok(())
            }
            Err(error) => {
                self.state.sessions.reject(error.clone());
                Err(error)
            }
        }
    }

    /// Fold one authoritative row for the open session into the copy its page
    /// reads.
    ///
    /// A session's state is a property of the session rather than an event, so
    /// every read of the record is a chance to be current. The rule is the one
    /// a pushed update obeys: the row has to be at least as new as what the
    /// page holds, so a read issued before the snapshot now on screen can never
    /// put an older state — a turn that has already ended, say — back.
    ///
    /// Only the selected session is folded in, and only while the page already
    /// holds a loaded copy: a load in flight answers with its own authoritative
    /// snapshot, and resolving the page against a read that generation has
    /// since replaced would show a session the reader has not finished opening.
    ///
    /// Answers whether the page's copy changed.
    pub fn reconcile_open_session(&mut self, session: AgentSession) -> bool {
        if self.state.selected_session_id.as_ref() != Some(&session.id)
            || self.state.active_session.phase != AsyncPhase::Ready
        {
            return false;
        }
        let Some(existing) = self.state.active_session.value.as_ref() else {
            return false;
        };
        if existing == &session || !session_update_is_current(existing, &session) {
            return false;
        }
        self.state.active_session.resolve(session);
        true
    }

    pub fn begin_sessions_refresh(&mut self) {
        self.state.sessions.begin();
    }

    pub fn list_runtime_options(&self) -> BackendFuture<'static, SessionRuntimeOptionCatalog> {
        if let Err(error) = self.require(BackendOperation::AgentSwitchRuntime) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.list_runtime_options().await })
    }

    pub fn apply_runtime_options(
        &mut self,
        result: BackendResult<SessionRuntimeOptionCatalog>,
    ) -> BackendResult<()> {
        match result {
            Ok(catalog) => {
                self.state.runtime_options.resolve(catalog);
                Ok(())
            }
            Err(error) => {
                self.state.runtime_options.reject(error.clone());
                Err(error)
            }
        }
    }

    pub fn begin_session_load(
        &mut self,
        session_id: VibexSessionId,
    ) -> BackendResult<AgentSessionLoadTicket> {
        self.begin_session_load_after(session_id, None)
    }

    /// Opens a session that already has a persisted prefix.
    ///
    /// `resume_after` is the sequence of the last item a disk-backed cache
    /// holds. It is only consulted when no in-memory snapshot can restore the
    /// session, and the ordinary `Tail` path still falls back to a cold window
    /// when the authority no longer has that history.
    pub fn begin_session_load_after(
        &mut self,
        session_id: VibexSessionId,
        resume_after: Option<i64>,
    ) -> BackendResult<AgentSessionLoadTicket> {
        self.require(BackendOperation::AgentOpenSession)?;
        self.require(BackendOperation::AgentFetchTimeline)?;
        Ok(self.select_session_for_load(session_id, resume_after))
    }

    /// Seeds the projection with a persisted prefix before its tail arrives.
    ///
    /// The ticket was issued with `Tail`, so the snapshot that follows is
    /// merged into whatever the projection holds. A cold process has the
    /// prefix on disk, not in memory; installing it here is what keeps an
    /// incremental load from replacing the conversation with only its tail.
    pub fn seed_timeline_prefix(
        &mut self,
        session_id: &VibexSessionId,
        items: Vec<TimelineItem>,
        has_older: bool,
    ) -> bool {
        if self.state.selected_session_id.as_ref() != Some(session_id) {
            return false;
        }
        let items = self.restore_timeline_details(items);
        self.state
            .timeline
            .replace_authoritative(session_id.clone(), items);
        self.state.timeline_has_older = has_older;
        true
    }

    /// Reserve the client's selected route before creation is acknowledged.
    /// This shares normal navigation's cache and generation invalidation, but
    /// performs no backend read against a session that does not exist yet.
    pub fn select_pending_session(&mut self, session_id: VibexSessionId) {
        self.select_session_for_load(session_id, None);
    }

    fn select_session_for_load(
        &mut self,
        session_id: VibexSessionId,
        resume_after: Option<i64>,
    ) -> AgentSessionLoadTicket {
        let switching_session = self.state.selected_session_id.as_ref() != Some(&session_id);
        if switching_session {
            self.cache_live_session_snapshot();
        }
        let generation = self.state.generation.advance();
        self.state.selected_session_id = Some(session_id.clone());
        let cached = if switching_session {
            self.session_cache.take(&session_id)
        } else {
            None
        };
        if switching_session {
            self.state.active_session.clear();
            self.state.timeline = TimelineModel::default();
            self.state.timeline_status.clear();
            self.state.runtime_selection.clear();
            self.state.timeline_has_older = false;
            self.state.timeline_older_status.clear();
            self.state.timeline_older_in_flight = 0;
            // Opened tool detail belongs to the session that was on screen.
            self.state.timeline_details.clear();
        }
        if let Some(cached) = cached {
            // Restoring a cached prefix keeps the conversation visible while
            // only the newer tail refreshes.
            self.state.active_session.resolve(cached.session);
            let restored = self.restore_timeline_details(cached.timeline);
            self.state
                .timeline
                .replace_authoritative(session_id.clone(), restored);
            self.state.timeline_has_older = cached.timeline_has_older;
            if let Some(runtime_selection) = cached.runtime_selection {
                self.state.runtime_selection.resolve(runtime_selection);
            }
        }
        self.state.active_session.begin();
        self.state.timeline_status.begin();
        if self.supports(BackendOperation::AgentSwitchRuntime) {
            self.state.runtime_selection.begin();
        }
        if switching_session {
            // A same-session reload is an authoritative refetch (recovery or
            // event catch-up); mutations already accepted by the backend stay
            // valid and their completion state must survive the reload.
            self.state.mutation_generation.advance();
            self.state.latest_mutation.clear();
            self.state.pending_mutations.clear();
            self.state.pending_permission_resolutions.clear();
            self.state.pending_elicitation_resolutions.clear();
        }
        self.state.last_runtime_event = None;
        // Only a restored cache prefix resumes; a same-session recovery reload
        // must always rebuild the authoritative window so dropped-event gaps
        // are repaired. A restored prefix that is already the whole history
        // has nothing above it, and asking from its end still answers with an
        // empty tail rather than a second window.
        let load = if switching_session {
            self.state
                .timeline
                .items
                .last()
                .map(|item| TimelineLoadKind::Tail(item.sequence))
                .or_else(|| {
                    resume_after
                        .filter(|sequence| *sequence > 0)
                        .map(TimelineLoadKind::Tail)
                })
                .unwrap_or(TimelineLoadKind::Cold)
        } else {
            TimelineLoadKind::Cold
        };
        AgentSessionLoadTicket {
            generation,
            session_id,
            load,
        }
    }

    /// Re-applies tool detail the reader already opened.
    ///
    /// A summary page replaces its items wholesale, so without this an
    /// activity that was open would close on the next refresh and its output
    /// would have to be fetched again.
    fn restore_timeline_details(&mut self, items: Vec<TimelineItem>) -> Vec<TimelineItem> {
        if self.state.timeline_details.is_empty() {
            return items;
        }
        let mut present = BTreeSet::new();
        let restored = items
            .into_iter()
            .map(|item| {
                present.insert(item.sequence);
                if item.has_complete_payload() {
                    return item;
                }
                let Some((id, payload)) = self.state.timeline_details.get(&item.sequence) else {
                    return item;
                };
                if id != &item.id {
                    // The sequence carries a different item now, so the stored
                    // detail describes something that is gone.
                    return item;
                }
                TimelineItem {
                    payload: payload.clone(),
                    payload_depth: TimelinePayloadDepth::Detail,
                    ..item
                }
            })
            .collect();
        self.state
            .timeline_details
            .retain(|sequence, _| present.contains(sequence));
        restored
    }

    /// Preserves the outgoing session's authoritative projection so switching
    /// back to it can render instantly and refresh only the newer tail. A
    /// timeline with a pending authoritative refetch may contain sequence gaps
    /// and must not be treated as a complete prefix.
    fn cache_live_session_snapshot(&mut self) {
        let Some(session_id) = self.state.selected_session_id.clone() else {
            return;
        };
        if self.state.timeline.needs_authoritative_refetch
            || self.state.timeline.session_id.as_ref() != Some(&session_id)
        {
            return;
        }
        let Some(session) = self.state.active_session.value.clone() else {
            return;
        };
        if session.id != session_id {
            return;
        }
        self.session_cache.put(CachedAgentSession {
            session,
            timeline: self.state.timeline.items.clone(),
            runtime_selection: self.state.runtime_selection.value.clone(),
            timeline_has_older: self.state.timeline_has_older,
        });
    }

    pub fn load_session(
        &self,
        ticket: AgentSessionLoadTicket,
    ) -> BackendFuture<'static, AgentSessionSnapshot> {
        let backend = self.backend.clone();
        let include_runtime = self.supports(BackendOperation::AgentSwitchRuntime);
        Box::pin(async move {
            let session = backend.open_session(ticket.session_id.clone()).await?;
            if session.id != ticket.session_id {
                return Err(BackendError::failed(
                    "agent_session_response_mismatch",
                    "the backend returned a different Agent session",
                ));
            }
            // The window read repeats a banded page without its turn band when
            // that page reported a hole, so a running session whose live turn
            // had to be cut still opens onto its conversation instead of onto an
            // empty timeline — which is what a reader on a phone saw while the
            // desktop showed the same session in full.
            let (timeline, timeline_has_older) = match ticket.load {
                // A cold open reads the newest window only. Older history is
                // a reader gesture, not part of opening a session.
                TimelineLoadKind::Cold | TimelineLoadKind::Before(_) => {
                    let page = load_timeline_window(backend.as_ref(), &ticket.session_id).await?;
                    (page.items, page.has_older)
                }
                // Resuming a restored prefix only needs what arrived above it,
                // and only while that is cheaper than opening the session
                // again. A prefix left behind by a long background run is
                // replaced by a fresh window rather than patched.
                TimelineLoadKind::Tail(after_sequence) => {
                    match load_timeline_tail(backend.as_ref(), &ticket.session_id, after_sequence)
                        .await
                    {
                        Ok(resumed) => resumed,
                        Err(error) if error.code == "agent_timeline_resume_too_far_behind" => {
                            let page =
                                load_timeline_window(backend.as_ref(), &ticket.session_id).await?;
                            (page.items, page.has_older)
                        }
                        Err(error) => return Err(error),
                    }
                }
            };
            // Runtime metadata is a best-effort sibling query. The
            // authoritative timeline must still render when a provider or
            // remote device cannot expose runtime-selection details.
            let runtime_selection = if include_runtime {
                backend
                    .runtime_selection(ticket.session_id.clone())
                    .await
                    .ok()
            } else {
                None
            };
            Ok(AgentSessionSnapshot {
                session,
                timeline,
                runtime_selection,
                timeline_has_older,
            })
        })
    }

    /// Fetches one page of history below `ticket.before_sequence`.
    ///
    /// The sibling of [`Self::load_session`] for the older direction: the
    /// window is bounded to a single page because the reader asked for one
    /// screenful more, not for the rest of the archive.
    pub fn load_timeline_before(
        &self,
        ticket: AgentTimelineBeforeTicket,
    ) -> BackendFuture<'static, TimelinePage> {
        let backend = self.backend.clone();
        Box::pin(async move {
            load_timeline_before(backend.as_ref(), &ticket.session_id, ticket.before_sequence).await
        })
    }

    /// Starts an older-history fetch for the selected session.
    ///
    /// Fails when nothing is selected, when the projection is already known
    /// to start at sequence 0, or when an older page is already in flight —
    /// the last is what keeps a transcript parked at the top from firing a
    /// request per keypress.
    pub fn begin_timeline_before(&mut self) -> BackendResult<AgentTimelineBeforeTicket> {
        self.require(BackendOperation::AgentFetchTimeline)?;
        let Some(session_id) = self.state.selected_session_id.clone() else {
            return Err(BackendError::conflict(
                "agent_timeline_session_missing",
                "no Agent session is selected",
            ));
        };
        let Some(before_sequence) = self.state.timeline_oldest_sequence() else {
            return Err(BackendError::conflict(
                "agent_timeline_empty",
                "the Agent timeline has no items to page before",
            ));
        };
        if !self.state.timeline_has_older {
            return Err(BackendError::conflict(
                "agent_timeline_older_unavailable",
                "the Agent timeline starts at the beginning of the history",
            ));
        }
        if self.state.timeline_older_in_flight >= AGENT_TIMELINE_OLDER_MAX_IN_FLIGHT {
            return Err(BackendError::conflict(
                "agent_timeline_older_pending",
                "the older Agent timeline pages already being fetched are enough",
            ));
        }
        self.state.timeline_older_in_flight += 1;
        self.state.timeline_older_status.begin();
        Ok(AgentTimelineBeforeTicket {
            generation: self.state.generation,
            session_id,
            before_sequence,
        })
    }

    /// Whether the reader may ask for older history right now.
    ///
    /// Clients use this to decide when to prefetch: a reader who is within a
    /// page of the top should have the next page already on the way, and one
    /// who is parked at the top must not queue a request per keypress.
    pub fn can_load_older(&self) -> bool {
        self.state.timeline_has_older
            && self.state.timeline_older_in_flight < AGENT_TIMELINE_OLDER_MAX_IN_FLIGHT
    }

    /// Retires one outstanding older-history fetch.
    ///
    /// The display state only settles once nothing is outstanding, and it
    /// settles as a failure when the page that ended the batch was rejected,
    /// so a reader still learns that the history below them is unreachable.
    fn finish_older_fetch(&mut self, error: Option<BackendError>) {
        self.state.timeline_older_in_flight = self.state.timeline_older_in_flight.saturating_sub(1);
        if self.state.timeline_older_in_flight > 0 {
            return;
        }
        match error {
            Some(error) => self.state.timeline_older_status.reject(error),
            None => self.state.timeline_older_status.resolve(()),
        }
    }

    /// The sequence of the oldest item the projection holds.
    pub fn timeline_oldest_sequence(&self) -> Option<i64> {
        self.state.timeline_oldest_sequence()
    }

    /// Prepends the page an older-history fetch produced.
    ///
    /// `Ok(true)` means the page was merged, `Ok(false)` that the ticket is
    /// stale and the caller should drop the result, and `Err` that the page
    /// was rejected — a backend that ignored the cursor and answered with a
    /// newer page cannot serve older history at all, so the capability is
    /// turned off rather than retried on every scroll.
    pub fn apply_timeline_before(
        &mut self,
        ticket: &AgentTimelineBeforeTicket,
        result: BackendResult<TimelinePage>,
    ) -> BackendResult<bool> {
        if self.state.generation != ticket.generation
            || self.state.selected_session_id.as_ref() != Some(&ticket.session_id)
        {
            self.finish_older_fetch(None);
            return Ok(false);
        }
        let page = match result {
            Ok(page) => page,
            Err(error) => {
                self.finish_older_fetch(Some(error.clone()));
                return Err(error);
            }
        };
        if let Err(error) =
            validate_timeline_before_page(&ticket.session_id, ticket.before_sequence, &page)
        {
            // The backend answered a cursor it did not understand. Retrying
            // would return the same newest page forever, so the projection
            // stops claiming to have older history.
            self.state.timeline_has_older = false;
            self.finish_older_fetch(Some(error.clone()));
            return Err(error);
        }
        self.prepend_timeline_page(&ticket.session_id, page);
        self.finish_older_fetch(None);
        Ok(true)
    }

    /// Merges one older page into the head of the projection.
    fn prepend_timeline_page(&mut self, session_id: &VibexSessionId, page: TimelinePage) {
        let has_older = page.has_older;
        let added_history = !page.items.is_empty();
        let mut merged = page
            .items
            .into_iter()
            .chain(self.state.timeline.items.iter().cloned())
            .filter(|item| item.session_id == *session_id)
            .collect::<Vec<_>>();
        merged.sort_by_key(|item| item.sequence);
        merged.dedup_by_key(|item| item.sequence);
        // The budget is a hard cap and a prepend must never fail or panic to
        // respect it. Overflow drops the NEWEST items and keeps the oldest
        // `AGENT_TIMELINE_MAX_ITEMS`: the reader asked for older history and
        // that is what must survive. The dropped tail is recoverable by the
        // next authoritative load; older history is only reachable page by
        // page, so losing it would lose it for good.
        if merged.len() > AGENT_TIMELINE_MAX_ITEMS {
            merged.truncate(AGENT_TIMELINE_MAX_ITEMS);
        }
        let merged = self.restore_timeline_details(merged);
        self.state
            .timeline
            .replace_authoritative(session_id.clone(), merged);
        // An empty page is the end of the history whatever it claims: a page
        // below the cursor that carries no items proves there is nothing down
        // there, and trusting `has_older` instead would re-ask for the same
        // cursor on every scroll gesture.
        self.state.timeline_has_older = has_older && added_history;
    }

    /// How many older pages are outstanding right now.
    pub fn timeline_older_in_flight(&self) -> usize {
        self.state.timeline_older_in_flight
    }

    pub fn apply_session_snapshot(
        &mut self,
        ticket: &AgentSessionLoadTicket,
        result: BackendResult<AgentSessionSnapshot>,
    ) -> bool {
        if self.state.generation != ticket.generation
            || self.state.selected_session_id.as_ref() != Some(&ticket.session_id)
        {
            return false;
        }
        match result {
            Ok(snapshot) => {
                if snapshot.session.id != ticket.session_id {
                    let error = BackendError::failed(
                        "agent_session_response_mismatch",
                        "the backend returned a different Agent session",
                    );
                    self.state.active_session.reject(error.clone());
                    self.state.timeline_status.reject(error);
                    return true;
                }
                self.state.active_session.resolve(snapshot.session);
                if ticket.load.resumes_prefix() {
                    // Merge the refreshed tail into the restored prefix;
                    // sequence normalization deduplicates items that live
                    // events already applied while the refresh ran. The
                    // restored window keeps the older-history knowledge it was
                    // cached with: this page is above it, not below.
                    // The snapshot is newer than the prefix, so a sequence
                    // both hold must keep the snapshot's row; inserting it
                    // second is what `normalize_items` does as well.
                    let mut by_sequence = BTreeMap::new();
                    for item in self.state.timeline.items.iter().cloned() {
                        by_sequence.insert(item.sequence, item);
                    }
                    for item in snapshot.timeline.iter().cloned() {
                        by_sequence.insert(item.sequence, item);
                    }
                    let merged = by_sequence.into_values().collect::<Vec<_>>();
                    // A persisted prefix can be too old to resume from. The
                    // read then answers with a fresh window instead of a
                    // tail; appending that window to the stale prefix would
                    // leave a hole in the middle of the conversation.
                    //
                    // An empty answer is not a fresh window. A tail read that
                    // found nothing new returns no items, and replacing the
                    // restored prefix with that empty set is what made a cold
                    // phone flash the conversation and then say it had no
                    // messages. Only a non-empty answer may replace the prefix.
                    let gap = merged
                        .windows(2)
                        .any(|pair| pair[1].sequence != pair[0].sequence.saturating_add(1));
                    if gap && !snapshot.timeline.is_empty() {
                        let restored = self.restore_timeline_details(snapshot.timeline);
                        self.state
                            .timeline
                            .replace_authoritative(ticket.session_id.clone(), restored);
                        self.state.timeline_has_older = snapshot.timeline_has_older;
                    } else {
                        let merged = self.restore_timeline_details(merged);
                        self.state
                            .timeline
                            .replace_authoritative(ticket.session_id.clone(), merged);
                    }
                } else {
                    let restored = self.restore_timeline_details(snapshot.timeline);
                    self.state
                        .timeline
                        .replace_authoritative(ticket.session_id.clone(), restored);
                    self.state.timeline_has_older = snapshot.timeline_has_older;
                }
                self.state.timeline_status.resolve(());
                self.state.timeline_older_status.clear();
                self.state.timeline_older_in_flight = 0;
                if let Some(runtime_selection) = snapshot.runtime_selection {
                    self.state.runtime_selection.resolve(runtime_selection);
                } else if self.state.runtime_selection.phase == AsyncPhase::Loading {
                    self.state.runtime_selection.clear();
                }
                self.state.connection = AgentConnectionState::Online;
                // Remember the refreshed projection so switching back to this
                // session is instant and only refreshes the newer tail.
                if let Some(session) = self.state.active_session.value.clone() {
                    self.session_cache.put(CachedAgentSession {
                        session,
                        timeline: self.state.timeline.items.clone(),
                        runtime_selection: self.state.runtime_selection.value.clone(),
                        timeline_has_older: self.state.timeline_has_older,
                    });
                }
            }
            Err(error) => {
                self.state.active_session.reject(error.clone());
                self.state.timeline_status.reject(error.clone());
                if self.state.runtime_selection.phase == AsyncPhase::Loading {
                    self.state.runtime_selection.reject(error);
                }
                // The failed reload advanced the generation, so any older page
                // still in flight is already dead; its status must not stay
                // `Loading` and block the next request.
                self.state.timeline_older_status.clear();
                self.state.timeline_older_in_flight = 0;
            }
        }
        true
    }

    /// Reserves the read that opens one activity's tool detail.
    ///
    /// A page carries summary payloads, so this is how the output and file
    /// snapshots behind a collapsed activity come back. The ticket pins the
    /// sequence, so a detail that arrives after the reader navigated away is
    /// recognized as stale instead of applied to the wrong session.
    pub fn begin_timeline_item(&mut self, sequence: i64) -> BackendResult<AgentTimelineItemTicket> {
        self.require(BackendOperation::AgentFetchTimelineItem)?;
        let Some(session_id) = self.state.selected_session_id.clone() else {
            return Err(BackendError::conflict(
                "agent_timeline_session_missing",
                "no Agent session is selected",
            ));
        };
        if self.state.timeline.session_id.as_ref() != Some(&session_id) {
            return Err(BackendError::conflict(
                "agent_timeline_empty",
                "the Agent timeline has not loaded yet",
            ));
        }
        if !self
            .state
            .timeline
            .items
            .iter()
            .any(|item| item.sequence == sequence)
        {
            return Err(BackendError::conflict(
                "agent_timeline_item_missing",
                "the requested Agent timeline item is not loaded",
            ));
        }
        Ok(AgentTimelineItemTicket {
            generation: self.state.generation,
            session_id,
            sequence,
        })
    }

    pub fn load_timeline_item(
        &self,
        ticket: AgentTimelineItemTicket,
    ) -> BackendFuture<'static, TimelineItem> {
        let backend = self.backend.clone();
        Box::pin(async move {
            backend
                .fetch_timeline_item(vibex_core::FetchTimelineItemRequest {
                    session_id: ticket.session_id,
                    sequence: ticket.sequence,
                    include_full_detail: true,
                })
                .await
        })
    }

    /// Installs the full payload an activity read produced.
    ///
    /// `Ok(true)` means the detail was applied, `Ok(false)` that the ticket is
    /// stale and the caller should drop the result.
    pub fn apply_timeline_item(
        &mut self,
        ticket: &AgentTimelineItemTicket,
        result: BackendResult<TimelineItem>,
    ) -> BackendResult<bool> {
        if self.state.generation != ticket.generation
            || self.state.selected_session_id.as_ref() != Some(&ticket.session_id)
        {
            return Ok(false);
        }
        let item = result?;
        if item.session_id != ticket.session_id || item.sequence != ticket.sequence {
            return Err(BackendError::failed(
                "agent_timeline_item_invalid",
                "the backend returned a different Agent timeline item",
            ));
        }
        // Remember the detail even when the projection no longer holds the
        // sequence: a reader who reopened the same activity right after a
        // refresh should not pay for the read twice.
        self.state
            .timeline_details
            .insert(item.sequence, (item.id.clone(), item.payload.clone()));
        let Ok(index) = self
            .state
            .timeline
            .items
            .binary_search_by_key(&item.sequence, |existing| existing.sequence)
        else {
            return Ok(true);
        };
        if self.state.timeline.items[index].id != item.id {
            return Ok(true);
        }
        self.state.timeline.items[index].payload = item.payload;
        self.state.timeline.items[index].payload_depth = TimelinePayloadDepth::Detail;
        self.state.timeline.revision = self.state.timeline.revision.wrapping_add(1);
        Ok(true)
    }

    pub fn create_session(
        &self,
        request: MutationRequest<CreateAgentSessionRequest>,
    ) -> BackendFuture<'static, AgentSession> {
        if let Err(error) = self.require(BackendOperation::AgentCreateSession) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.create_session(request).await })
    }

    pub fn rename_session(
        &self,
        request: MutationRequest<RenameAgentSessionRequest>,
    ) -> BackendFuture<'static, AgentSession> {
        if let Err(error) = self.require(BackendOperation::AgentManageSession) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.rename_session(request).await })
    }

    pub fn archive_session(
        &self,
        request: MutationRequest<VibexSessionId>,
    ) -> BackendFuture<'static, ()> {
        if let Err(error) = self.require(BackendOperation::AgentManageSession) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.archive_session(request).await })
    }

    pub fn delete_session(
        &self,
        request: MutationRequest<VibexSessionId>,
    ) -> BackendFuture<'static, ()> {
        if let Err(error) = self.require(BackendOperation::AgentManageSession) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.delete_session(request).await })
    }

    pub fn begin_send_message(
        &mut self,
        request: &MutationRequest<SendAgentMessageRequest>,
    ) -> BackendResult<AgentMutationTicket> {
        self.begin_mutation(
            request.request_id.as_str(),
            &request.payload.session_id,
            AgentMutationKind::SendMessage,
            BackendOperation::AgentSendMessage,
        )
    }

    pub fn send_message(
        &self,
        request: MutationRequest<SendAgentMessageRequest>,
    ) -> BackendFuture<'static, Vec<TimelineItem>> {
        if let Err(error) = self.require(BackendOperation::AgentSendMessage) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.send_message(request).await })
    }

    pub fn begin_continue_turn(
        &mut self,
        request: &MutationRequest<ContinueAgentTurnRequest>,
    ) -> BackendResult<AgentMutationTicket> {
        self.begin_mutation(
            request.request_id.as_str(),
            &request.payload.session_id,
            AgentMutationKind::ContinueTurn,
            BackendOperation::AgentContinueTurn,
        )
    }

    pub fn continue_turn(
        &self,
        request: MutationRequest<ContinueAgentTurnRequest>,
    ) -> BackendFuture<'static, Vec<TimelineItem>> {
        if let Err(error) = self.require(BackendOperation::AgentContinueTurn) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.continue_turn(request).await })
    }

    pub fn begin_interrupt(
        &mut self,
        request: &MutationRequest<VibexSessionId>,
    ) -> BackendResult<AgentMutationTicket> {
        self.begin_mutation(
            request.request_id.as_str(),
            &request.payload,
            AgentMutationKind::Interrupt,
            BackendOperation::AgentInterrupt,
        )
    }

    pub fn interrupt(
        &self,
        request: MutationRequest<VibexSessionId>,
    ) -> BackendFuture<'static, bool> {
        if let Err(error) = self.require(BackendOperation::AgentInterrupt) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.interrupt(request).await })
    }

    pub fn begin_resolve_permission(
        &mut self,
        request: &MutationRequest<ResolvePermissionRequest>,
    ) -> BackendResult<AgentMutationTicket> {
        self.require(BackendOperation::AgentResolveApproval)?;
        let permission_id = request.payload.request_id.as_str();
        let pending = self.state.timeline.items.iter().find_map(|item| {
            let TimelinePayload::PermissionRequest(permission) = &item.payload else {
                return None;
            };
            (permission.id == request.payload.request_id
                && permission.session_id == request.payload.session_id
                && permission.status == PermissionRequestStatus::Pending)
                .then_some(permission)
        });
        let Some(permission) = pending else {
            return Err(BackendError::conflict(
                "agent_permission_not_pending",
                "the permission request is no longer pending",
            ));
        };
        if !permission
            .allowed_responses
            .contains(&request.payload.resolution.response)
        {
            return Err(BackendError::permission(
                "agent_permission_response_not_allowed",
                "the selected permission response is not allowed",
            ));
        }
        if !self
            .state
            .pending_permission_resolutions
            .insert(permission_id.to_string())
        {
            return Err(BackendError::conflict(
                "agent_permission_resolution_pending",
                "this permission response is already being submitted",
            ));
        }
        match self.begin_mutation(
            request.request_id.as_str(),
            &request.payload.session_id,
            AgentMutationKind::ResolvePermission,
            BackendOperation::AgentResolveApproval,
        ) {
            Ok(ticket) => Ok(ticket),
            Err(error) => {
                self.state
                    .pending_permission_resolutions
                    .remove(permission_id);
                Err(error)
            }
        }
    }

    pub fn resolve_permission(
        &self,
        request: MutationRequest<ResolvePermissionRequest>,
    ) -> BackendFuture<'static, TimelineItem> {
        if let Err(error) = self.require(BackendOperation::AgentResolveApproval) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.resolve_permission(request).await })
    }

    pub fn begin_resolve_elicitation(
        &mut self,
        request: &MutationRequest<ResolveElicitationRequest>,
    ) -> BackendResult<AgentMutationTicket> {
        self.require(BackendOperation::AgentRespondElicitation)?;
        request.payload.validate().map_err(BackendError::from)?;
        let elicitation_id = request.payload.request_id.as_str();
        let pending = self.state.timeline.items.iter().find_map(|item| {
            let TimelinePayload::ElicitationRequest(elicitation) = &item.payload else {
                return None;
            };
            (elicitation.id == request.payload.request_id
                && elicitation.session_id == request.payload.session_id
                && elicitation.status == ElicitationRequestStatus::Pending)
                .then_some(elicitation)
        });
        let Some(elicitation) = pending else {
            return Err(BackendError::conflict(
                "agent_elicitation_not_pending",
                "the input request is no longer pending",
            ));
        };
        elicitation
            .validate_resolution(&request.payload.resolution)
            .map_err(BackendError::from)?;
        if !self
            .state
            .pending_elicitation_resolutions
            .insert(elicitation_id.to_string())
        {
            return Err(BackendError::conflict(
                "agent_elicitation_resolution_pending",
                "this input response is already being submitted",
            ));
        }
        match self.begin_mutation(
            request.request_id.as_str(),
            &request.payload.session_id,
            AgentMutationKind::ResolveElicitation,
            BackendOperation::AgentRespondElicitation,
        ) {
            Ok(ticket) => Ok(ticket),
            Err(error) => {
                self.state
                    .pending_elicitation_resolutions
                    .remove(elicitation_id);
                Err(error)
            }
        }
    }

    pub fn resolve_elicitation(
        &self,
        request: MutationRequest<ResolveElicitationRequest>,
    ) -> BackendFuture<'static, TimelineItem> {
        if let Err(error) = self.require(BackendOperation::AgentRespondElicitation) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.resolve_elicitation(request).await })
    }

    pub fn submit_ui_surface(
        &self,
        request: MutationRequest<SubmitUiSurfaceRequest>,
    ) -> BackendFuture<'static, TimelineItem> {
        if let Err(error) = self.require(BackendOperation::AgentRespondElicitation) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.submit_ui_surface(request).await })
    }

    pub fn dismiss_ui_surface(
        &self,
        request: MutationRequest<DismissUiSurfaceRequest>,
    ) -> BackendFuture<'static, TimelineItem> {
        if let Err(error) = self.require(BackendOperation::AgentRespondElicitation) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.dismiss_ui_surface(request).await })
    }

    pub fn read_ui_surface_html(
        &self,
        request: ReadUiSurfaceHtmlRequest,
    ) -> BackendFuture<'static, ReadUiSurfaceHtmlResponse> {
        if let Err(error) = self.require(BackendOperation::AgentFetchTimeline) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.read_ui_surface_html(request).await })
    }

    pub fn read_ui_surface_snapshot(
        &self,
        request: ReadUiSurfaceSnapshotRequest,
    ) -> BackendFuture<'static, ReadUiSurfaceSnapshotResponse> {
        if let Err(error) = self.require(BackendOperation::AgentFetchTimeline) {
            return error_future(error);
        }
        let backend = self.backend.clone();
        Box::pin(async move { backend.read_ui_surface_snapshot(request).await })
    }

    pub fn apply_timeline_mutation(
        &mut self,
        ticket: &AgentMutationTicket,
        result: BackendResult<Vec<TimelineItem>>,
    ) -> bool {
        if !matches!(
            ticket.kind,
            AgentMutationKind::SendMessage | AgentMutationKind::ContinueTurn
        ) {
            return false;
        }
        if !self.finish_mutation(ticket) {
            return false;
        }
        match result {
            Ok(items)
                if items.iter().any(|item| {
                    item.session_id != ticket.session_id
                        || item.sequence <= 0
                        || item.kind != item.payload.kind()
                }) =>
            {
                self.state.latest_mutation.reject(BackendError::failed(
                    "agent_mutation_response_mismatch",
                    "the backend returned timeline items for another Agent session",
                ));
            }
            Ok(items) => {
                for item in &items {
                    let _ = self.state.timeline.apply_live(TimelineLiveEvent {
                        session_id: ticket.session_id.clone(),
                        sequence: item.sequence,
                        item: item.clone(),
                    });
                }
                self.state.latest_mutation.resolve(items);
            }
            Err(error) => self.state.latest_mutation.reject(error),
        }
        true
    }

    pub fn apply_permission_mutation(
        &mut self,
        ticket: &AgentMutationTicket,
        permission_request_id: &str,
        result: BackendResult<TimelineItem>,
    ) -> bool {
        if ticket.kind != AgentMutationKind::ResolvePermission {
            return false;
        }
        if !self.finish_mutation(ticket) {
            return false;
        }
        self.state
            .pending_permission_resolutions
            .remove(permission_request_id);
        match result {
            Ok(item)
                if item.session_id != ticket.session_id
                    || item.sequence <= 0
                    || !matches!(
                        &item.payload,
                        TimelinePayload::PermissionResolution(resolution)
                            if resolution.session_id == ticket.session_id
                                && resolution.request_id.as_str() == permission_request_id
                    ) =>
            {
                self.state.latest_mutation.reject(BackendError::failed(
                    "agent_permission_response_mismatch",
                    "the backend returned a different permission resolution",
                ));
            }
            Ok(item) => {
                let _ = self.state.timeline.apply_live(TimelineLiveEvent {
                    session_id: ticket.session_id.clone(),
                    sequence: item.sequence,
                    item: item.clone(),
                });
                self.state.latest_mutation.resolve(vec![item]);
            }
            Err(error) => self.state.latest_mutation.reject(error),
        }
        true
    }

    pub fn apply_elicitation_mutation(
        &mut self,
        ticket: &AgentMutationTicket,
        elicitation_request_id: &str,
        result: BackendResult<TimelineItem>,
    ) -> bool {
        if ticket.kind != AgentMutationKind::ResolveElicitation {
            return false;
        }
        if !self.finish_mutation(ticket) {
            return false;
        }
        self.state
            .pending_elicitation_resolutions
            .remove(elicitation_request_id);
        match result {
            Ok(item)
                if item.session_id != ticket.session_id
                    || item.sequence <= 0
                    || !matches!(
                        &item.payload,
                        TimelinePayload::ElicitationResolution(resolution)
                            if resolution.session_id == ticket.session_id
                                && resolution.request_id.as_str() == elicitation_request_id
                    ) =>
            {
                self.state.latest_mutation.reject(BackendError::failed(
                    "agent_elicitation_response_mismatch",
                    "the backend returned a different input-request resolution",
                ));
            }
            Ok(item) => {
                let _ = self.state.timeline.apply_live(TimelineLiveEvent {
                    session_id: ticket.session_id.clone(),
                    sequence: item.sequence,
                    item: item.clone(),
                });
                self.state.latest_mutation.resolve(vec![item]);
            }
            Err(error) => self.state.latest_mutation.reject(error),
        }
        true
    }

    pub fn apply_simple_mutation(
        &mut self,
        ticket: &AgentMutationTicket,
        result: BackendResult<bool>,
    ) -> bool {
        if ticket.kind != AgentMutationKind::Interrupt {
            return false;
        }
        if !self.finish_mutation(ticket) {
            return false;
        }
        match result {
            Ok(_) => self.state.latest_mutation.resolve(Vec::new()),
            Err(error) => self.state.latest_mutation.reject(error),
        }
        true
    }

    pub fn apply_event(&mut self, event: BackendEvent) -> AgentEventDecision {
        match event {
            BackendEvent::Timeline(event) => {
                if self.state.selected_session_id.as_ref() != Some(&event.session_id) {
                    return AgentEventDecision::IgnoredStale;
                }
                let changed = self.state.timeline.apply_live(event);
                if self.state.timeline.needs_authoritative_refetch {
                    AgentEventDecision::NeedsAuthoritativeRefetch
                } else if changed {
                    AgentEventDecision::Applied
                } else {
                    AgentEventDecision::IgnoredStale
                }
            }
            BackendEvent::SessionUpdated(session) => {
                let mut changed = false;
                let mut known_root = false;
                if let Some(sessions) = self.state.sessions.value.as_mut()
                    && let Some(existing) = sessions.iter_mut().find(|item| item.id == session.id)
                {
                    known_root = true;
                    if existing != &session && session_update_is_current(existing, &session) {
                        *existing = session.clone();
                        changed = true;
                    }
                }
                if self.state.selected_session_id.as_ref() == Some(&session.id)
                    && self
                        .state
                        .active_session
                        .value
                        .as_ref()
                        .is_none_or(|existing| {
                            existing != &session && session_update_is_current(existing, &session)
                        })
                {
                    changed = true;
                    self.state.active_session.resolve(session);
                }
                if !known_root {
                    // Updates include workers as well as roots. Only the
                    // authoritative list can establish navigation membership.
                    AgentEventDecision::NeedsAuthoritativeRefetch
                } else if changed {
                    AgentEventDecision::Applied
                } else {
                    AgentEventDecision::IgnoredStale
                }
            }
            BackendEvent::SessionsRemoved(session_ids) => {
                // A removal names sessions that no longer exist, so the list is
                // the only surface that can act on it: dropping the rows here is
                // what keeps a read issued before the deletion from rebuilding
                // them. The open session is dropped too, because continuing to
                // show a timeline for a deleted row is how a client offers to
                // work in something the runtime no longer has.
                let mut changed = false;
                let removed = session_ids.iter().collect::<BTreeSet<_>>();
                if let Some(sessions) = self.state.sessions.value.as_mut() {
                    let before = sessions.len();
                    sessions.retain(|session| !removed.contains(&session.id));
                    changed |= sessions.len() != before;
                }
                if self
                    .state
                    .selected_session_id
                    .as_ref()
                    .is_some_and(|selected| removed.contains(selected))
                {
                    self.state.selected_session_id = None;
                    self.state.active_session = AsyncState::default();
                    self.state.timeline = TimelineModel::default();
                    changed = true;
                }
                if changed {
                    AgentEventDecision::Applied
                } else {
                    AgentEventDecision::IgnoredStale
                }
            }
            BackendEvent::SessionInterrupted(_) | BackendEvent::MessageSubmission(_) => {
                AgentEventDecision::IgnoredStale
            }
            BackendEvent::Notification(_) => AgentEventDecision::IgnoredStale,
            BackendEvent::Runtime(event) => {
                if self.state.selected_session_id.as_ref() != Some(&event.session_id) {
                    return AgentEventDecision::IgnoredStale;
                }
                self.state.last_runtime_event = Some(event);
                AgentEventDecision::Applied
            }
            BackendEvent::RuntimeSelection(event) => {
                if self.state.selected_session_id.as_ref() != Some(&event.session_id) {
                    return AgentEventDecision::IgnoredStale;
                }
                self.state.runtime_selection.resolve(event.state);
                AgentEventDecision::Applied
            }
            BackendEvent::RuntimeRenamed(_) | BackendEvent::DeviceRenamed(_) => {
                // Runtime identity is not session state. The shells own the
                // runtime list and apply a rename before this controller sees
                // it; a controller that still receives one ignores it.
                AgentEventDecision::IgnoredStale
            }
            BackendEvent::ProjectionInvalidated(_) | BackendEvent::PluginsChanged(_) => {
                AgentEventDecision::IgnoredStale
            }
            // A gateway request belongs to the Config Center's route graph. The
            // Agent projection draws a timeline, not routing, so it has nothing
            // to apply and must not repaint for each of a request's events.
            BackendEvent::ModelGateway(_)
            | BackendEvent::AgentQuotaUpdated(_)
            | BackendEvent::AgentQuotaLimitNotice(_) => AgentEventDecision::IgnoredStale,
            BackendEvent::Lagged { refetch, .. } => {
                if refetch.session_id.is_some()
                    && refetch.session_id.as_ref() != self.state.selected_session_id.as_ref()
                {
                    return AgentEventDecision::IgnoredStale;
                }
                if refetch.timeline {
                    self.state.timeline.mark_lagged();
                }
                AgentEventDecision::NeedsAuthoritativeRefetch
            }
            BackendEvent::Disconnected => {
                self.state.connection = AgentConnectionState::Offline;
                AgentEventDecision::Disconnected
            }
        }
    }

    pub fn mark_reconnecting(&mut self) {
        self.state.connection = AgentConnectionState::Reconnecting;
    }

    fn begin_mutation(
        &mut self,
        request_id: &str,
        session_id: &VibexSessionId,
        kind: AgentMutationKind,
        operation: BackendOperation,
    ) -> BackendResult<AgentMutationTicket> {
        self.require(operation)?;
        if self.state.selected_session_id.as_ref() != Some(session_id) {
            return Err(BackendError::conflict(
                "agent_session_generation_stale",
                "the Agent action targets a session that is no longer selected",
            ));
        }
        if self.state.pending_mutations.contains_key(request_id) {
            return Err(BackendError::conflict(
                "agent_mutation_already_pending",
                "this Agent mutation is already pending",
            ));
        }
        self.state
            .pending_mutations
            .insert(request_id.to_string(), kind);
        self.state.latest_mutation.begin();
        Ok(AgentMutationTicket {
            generation: self.state.mutation_generation,
            session_id: session_id.clone(),
            request_id: request_id.to_string(),
            kind,
        })
    }

    fn finish_mutation(&mut self, ticket: &AgentMutationTicket) -> bool {
        if self.state.mutation_generation != ticket.generation
            || self.state.selected_session_id.as_ref() != Some(&ticket.session_id)
        {
            return false;
        }
        self.state
            .pending_mutations
            .remove(&ticket.request_id)
            .is_some()
    }

    fn require(&self, operation: BackendOperation) -> BackendResult<()> {
        if self.capabilities.supports(operation) {
            Ok(())
        } else {
            Err(capability_error(&self.capabilities, operation))
        }
    }

    fn supports(&self, operation: BackendOperation) -> bool {
        self.capabilities.supports(operation)
    }
}

/// Fetches the newest turn-aligned window of a session.
///
/// One request, one bounded answer. Opening a session used to mean paging the
/// whole archive in 500-item chunks, which made the wait proportional to the
/// session's history; the window is what makes it constant, and older history
/// is a reader gesture from here on.
///
/// A banded window can cut the middle of the turn being written and says so
/// through `omitted`. Refusing it and asking again without a turn band is part
/// of this read rather than of each client: the alternative was a client that
/// refused the page and installed nothing, which is a conversation that looks
/// empty while the desktop is showing it.
pub async fn load_timeline_window(
    backend: &dyn AgentBackend,
    session_id: &VibexSessionId,
) -> BackendResult<TimelinePage> {
    match fetch_timeline_window(backend, session_id, false).await {
        Ok(page) => match validate_timeline_window(session_id, &page) {
            Ok(()) => Ok(page),
            Err(error) if error.code == "agent_timeline_page_incomplete" => {
                let page = fetch_timeline_window(backend, session_id, true).await?;
                validate_timeline_window(session_id, &page)?;
                Ok(page)
            }
            Err(error) => Err(error),
        },
        Err(error) => Err(error),
    }
}

/// Fetches a window that cannot skip stored rows.
///
/// The twin of [`load_timeline_window`] for the session that just reported a
/// banded page: a window assembled from a live turn can cut that turn's middle
/// and declares the range it skipped through `omitted`. Asking again without a
/// turn band reads the same span row by row, so the answer is contiguous by
/// construction and a client that refuses the banded page still opens the
/// conversation.
pub async fn load_timeline_contiguous_window(
    backend: &dyn AgentBackend,
    session_id: &VibexSessionId,
) -> BackendResult<TimelinePage> {
    let page = fetch_timeline_window(backend, session_id, true).await?;
    validate_timeline_window(session_id, &page)?;
    Ok(page)
}

async fn fetch_timeline_window(
    backend: &dyn AgentBackend,
    session_id: &VibexSessionId,
    contiguous: bool,
) -> BackendResult<TimelinePage> {
    backend
        .fetch_timeline(FetchTimelineRequest {
            session_id: session_id.clone(),
            after_sequence: None,
            before_sequence: None,
            limit: AGENT_TIMELINE_PAGE_LIMIT,
            // A banded window is what opens a running session onto its history
            // in one round trip; dropping the turn band is what makes the same
            // span contiguous for a caller that refused the banded answer.
            max_turns: (!contiguous).then_some(AGENT_TIMELINE_TURN_LIMIT),
            max_bytes: Some(AGENT_TIMELINE_PAGE_BYTES),
        })
        .await
}

/// Fetches only what arrived above a restored prefix.
///
/// A cache hit already holds a contiguous prefix, so the refresh is the tail
/// above it. The tail can span several pages when a session streamed while the
/// reader was elsewhere, so this one loops — and stops at the same hard bound
/// the full projection has always had.
pub async fn load_timeline_tail(
    backend: &dyn AgentBackend,
    session_id: &VibexSessionId,
    after_sequence: i64,
) -> BackendResult<(Vec<TimelineItem>, bool)> {
    let mut after_sequence = after_sequence.max(0);
    let mut by_sequence = BTreeMap::new();
    let mut has_older = false;
    loop {
        let page = backend
            .fetch_timeline(FetchTimelineRequest {
                session_id: session_id.clone(),
                after_sequence: Some(after_sequence),
                before_sequence: None,
                limit: AGENT_TIMELINE_PAGE_LIMIT,
                max_turns: None,
                max_bytes: None,
            })
            .await?;
        validate_timeline_page(session_id, after_sequence, &page)?;
        // Only the first page can report history below the window; the later
        // pages of this loop are above it by construction.
        if by_sequence.is_empty() {
            has_older = page.has_older;
        }
        for item in page.items {
            if item.session_id == *session_id {
                by_sequence.insert(item.sequence, item);
            }
        }
        if by_sequence.len() > AGENT_TIMELINE_RESUME_MAX_ITEMS {
            // A prefix this far behind is not worth patching: the reader is
            // looking at the end of the conversation, and walking the history
            // between the two is exactly the wait a windowed open exists to
            // avoid. The caller re-opens the newest window instead.
            return Err(BackendError::failed(
                "agent_timeline_resume_too_far_behind",
                "the cached Agent timeline is too far behind to resume",
            ));
        }
        if !page.has_newer {
            return Ok((by_sequence.into_values().collect(), has_older));
        }
        let Some(next) = page.end_sequence.filter(|next| *next > after_sequence) else {
            return Err(BackendError::failed(
                "agent_timeline_pagination_stalled",
                "the Agent timeline cursor did not advance",
            ));
        };
        after_sequence = next;
    }
}

/// Fetches exactly one page below `before_sequence`.
///
/// Older history is loaded a screenful at a time as the reader scrolls up, so
/// this deliberately does not loop: one gesture, one bounded request. The page
/// ends on a turn boundary and respects the byte budget, so prefetching the
/// next one costs a predictable amount of work and traffic.
pub async fn load_timeline_before(
    backend: &dyn AgentBackend,
    session_id: &VibexSessionId,
    before_sequence: i64,
) -> BackendResult<TimelinePage> {
    let page = backend
        .fetch_timeline(FetchTimelineRequest {
            session_id: session_id.clone(),
            after_sequence: None,
            before_sequence: Some(before_sequence),
            limit: AGENT_TIMELINE_PAGE_LIMIT,
            max_turns: Some(AGENT_TIMELINE_TURN_LIMIT),
            max_bytes: Some(AGENT_TIMELINE_PAGE_BYTES),
        })
        .await?;
    validate_timeline_before_page(session_id, before_sequence, &page)?;
    Ok(page)
}

/// Validates a windowed answer that carries no cursor of its own.
fn validate_timeline_window(session_id: &VibexSessionId, page: &TimelinePage) -> BackendResult<()> {
    if page.session_id != *session_id {
        return Err(BackendError::failed(
            "agent_timeline_session_mismatch",
            "the Agent timeline page belongs to another session",
        ));
    }
    if page
        .items
        .iter()
        .any(|item| item.session_id != *session_id || item.sequence < 0)
    {
        return Err(BackendError::failed(
            "agent_timeline_page_invalid",
            "the Agent timeline page contains an invalid item",
        ));
    }
    // A page assembled from a live turn reports the rows its tail cap skipped.
    // Installing it as a whole projection would leave a hole the client has no
    // way to notice: `has_older` is false when the page still carries the
    // session's first row, so nothing would ever ask for the missing range.
    // Refusing the page sends the caller down its authoritative path, which
    // reads a contiguous window instead.
    if page.omitted.is_some_and(|gap| !gap.is_empty()) {
        return Err(BackendError::failed(
            "agent_timeline_page_incomplete",
            "the Agent timeline window omits rows the session still holds",
        ));
    }
    Ok(())
}

fn validate_timeline_page(
    session_id: &VibexSessionId,
    after_sequence: i64,
    page: &TimelinePage,
) -> BackendResult<()> {
    if page.session_id != *session_id {
        return Err(BackendError::failed(
            "agent_timeline_session_mismatch",
            "the Agent timeline page belongs to another session",
        ));
    }
    if page
        .items
        .iter()
        .any(|item| item.session_id != *session_id || item.sequence <= after_sequence)
    {
        return Err(BackendError::failed(
            "agent_timeline_page_invalid",
            "the Agent timeline page contains an invalid sequence or session",
        ));
    }
    Ok(())
}

/// Validates a page fetched with the `before` cursor.
///
/// Serde ignores unknown fields, so a backend built before the cursor existed
/// answers a `beforeSequence` request with the newest page instead of failing.
/// That page looks perfectly well formed; the only thing wrong with it is that
/// it is not below the cursor. Rejecting it here is what stops the client from
/// prepending newer items and scrolling the reader to the wrong end.
fn validate_timeline_before_page(
    session_id: &VibexSessionId,
    before_sequence: i64,
    page: &TimelinePage,
) -> BackendResult<()> {
    if page.session_id != *session_id {
        return Err(BackendError::failed(
            "agent_timeline_session_mismatch",
            "the Agent timeline page belongs to another session",
        ));
    }
    if page
        .items
        .iter()
        .any(|item| item.session_id != *session_id || item.sequence >= before_sequence)
    {
        return Err(BackendError::failed(
            "agent_timeline_before_page_invalid",
            "the Agent timeline backend ignored the before cursor and answered with a newer page",
        ));
    }
    Ok(())
}

fn capability_error(
    capabilities: &DomainCapabilities,
    operation: BackendOperation,
) -> BackendError {
    use vibex_backend::CapabilityAvailability;
    let code = format!("{}_unavailable", agent_operation_label(operation));
    if capabilities.requires_permission(operation) {
        return BackendError::permission(
            code,
            "the current device lacks permission for this Agent operation",
        );
    }
    match capabilities.availability {
        CapabilityAvailability::Offline => {
            BackendError::offline(code, "the authoritative Agent backend is offline")
        }
        CapabilityAvailability::Degraded => BackendError::loading(
            code,
            "the authoritative Agent backend is temporarily degraded",
        ),
        CapabilityAvailability::RequiresPermission => BackendError::permission(
            code,
            "the current device lacks permission for this Agent operation",
        ),
        CapabilityAvailability::Available | CapabilityAvailability::Unsupported => {
            BackendError::unsupported(code, "this Agent operation is not supported")
        }
    }
}

fn agent_operation_label(operation: BackendOperation) -> &'static str {
    use BackendOperation::*;
    match operation {
        AgentListSessions => "agent_list_sessions",
        AgentCreateSession => "agent_create_session",
        AgentOpenSession => "agent_open_session",
        AgentFetchTimeline => "agent_fetch_timeline",
        AgentSendMessage => "agent_send_message",
        AgentContinueTurn => "agent_continue_turn",
        AgentInterrupt => "agent_interrupt",
        AgentResolveApproval => "agent_resolve_approval",
        AgentRespondElicitation => "agent_respond_elicitation",
        AgentManageSession => "agent_manage_session",
        AgentSwitchRuntime => "agent_switch_runtime",
        _ => "agent_operation",
    }
}

fn error_future<T: 'static>(error: BackendError) -> BackendFuture<'static, T> {
    Box::pin(async move { Err(error) })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use vibex_backend::{BackendEventSubscription, MutationRequest};
    use vibex_core::{
        AgentId, AgentMessagePayload, AgentRuntimeOptionProbeRequest,
        AgentRuntimeOptionProbeResult, AgentSessionSafety, AgentSessionState, CorrelationId,
        ElicitationAnswerValue, ElicitationField, ElicitationFieldKind, ElicitationOption,
        ElicitationRequest, ElicitationRequestStatus, ElicitationResolutionAction,
        PermissionActionDetail, PermissionRequest, PermissionResolution, PermissionResponseKind,
        PermissionResponseOption, PermissionRiskCategory, ProjectId, ProviderProfileId,
        ReasoningPayload, RequestId, SessionRuntimeSelection, TimelineItemId,
        TimelineRedactionState, TimelineSource, UserMessageDelivery, UserMessagePayload,
        WorkspaceId, WorkspaceMode,
    };

    #[derive(Clone)]
    struct MockAgentBackend {
        session: AgentSession,
        timeline: Arc<Mutex<Vec<TimelineItem>>>,
        permission_resolution: Arc<Mutex<Option<TimelineItem>>>,
        elicitation_resolution: Arc<Mutex<Option<TimelineItem>>>,
        /// Models a backend built before the `before` cursor existed: it drops
        /// the unknown field and answers with the newest page.
        ignores_before_cursor: bool,
        /// Models the banded read of a session whose newest turn is still being
        /// written: a turn-banded window that cut the live turn declares the
        /// range it skipped, while a read without a turn band pages the same
        /// span contiguously.
        omits_live_turn_middle: bool,
    }

    impl MockAgentBackend {
        fn new(session: AgentSession, timeline: Vec<TimelineItem>) -> Self {
            Self {
                session,
                timeline: Arc::new(Mutex::new(timeline)),
                permission_resolution: Arc::new(Mutex::new(None)),
                elicitation_resolution: Arc::new(Mutex::new(None)),
                ignores_before_cursor: false,
                omits_live_turn_middle: false,
            }
        }

        fn ignoring_before_cursor(mut self) -> Self {
            self.ignores_before_cursor = true;
            self
        }

        fn omitting_live_turn_middle(mut self) -> Self {
            self.omits_live_turn_middle = true;
            self
        }
    }

    use vibex_core::{AgentAuthCatalog, AgentAuthContext, ReplaceUserMessagePayload};

    impl AgentBackend for MockAgentBackend {
        fn subscribe(&self) -> BackendResult<Box<dyn BackendEventSubscription>> {
            Err(BackendError::unsupported("mock", "mock"))
        }

        fn ensure_default_agent_auth_context(
            &self,
            _request: MutationRequest<AgentId>,
        ) -> BackendFuture<'_, AgentAuthContext> {
            Box::pin(async { Err(BackendError::unsupported("mock", "mock")) })
        }

        fn refresh_agent_auth_methods(
            &self,
            _request: MutationRequest<AgentId>,
        ) -> BackendFuture<'_, AgentAuthCatalog> {
            Box::pin(async { Err(BackendError::unsupported("mock", "mock")) })
        }

        fn list_sessions(&self, _include_archived: bool) -> BackendFuture<'_, Vec<AgentSession>> {
            let session = self.session.clone();
            Box::pin(async move { Ok(vec![session]) })
        }

        fn open_session(&self, session_id: VibexSessionId) -> BackendFuture<'_, AgentSession> {
            let session = self.session.clone();
            Box::pin(async move {
                if session.id == session_id {
                    Ok(session)
                } else {
                    Err(BackendError::failed("session_not_found", "not found"))
                }
            })
        }

        fn create_session(
            &self,
            _request: MutationRequest<CreateAgentSessionRequest>,
        ) -> BackendFuture<'_, AgentSession> {
            let session = self.session.clone();
            Box::pin(async move { Ok(session) })
        }

        fn fetch_timeline(&self, request: FetchTimelineRequest) -> BackendFuture<'_, TimelinePage> {
            let timeline = self.timeline.clone();
            let ignores_before_cursor = self.ignores_before_cursor;
            let omits_live_turn_middle = self.omits_live_turn_middle;
            Box::pin(async move {
                let limit = request.limit as usize;
                let items = timeline
                    .lock()
                    .map_err(|_| BackendError::failed("mock", "mock poisoned"))?;
                if let Some(before) = request.before_sequence.filter(|_| !ignores_before_cursor) {
                    // The newest `limit` items strictly below the cursor,
                    // oldest first, mirroring the repository's own window.
                    let below = items
                        .iter()
                        .filter(|item| item.sequence < before)
                        .cloned()
                        .collect::<Vec<_>>();
                    let start = below.len().saturating_sub(limit);
                    let page = below[start..].to_vec();
                    return Ok(TimelinePage {
                        session_id: request.session_id,
                        start_sequence: page.first().map(|item| item.sequence),
                        end_sequence: page.last().map(|item| item.sequence),
                        has_older: start > 0,
                        has_newer: true,
                        starts_at_turn_start: true,
                        leading_turn_start: None,
                        omitted: None,
                        items: page,
                    });
                }
                let after = request.after_sequence.unwrap_or_default();
                let mut page = items
                    .iter()
                    .filter(|item| item.sequence > after)
                    .take(limit)
                    .cloned()
                    .collect::<Vec<_>>();
                let total_after = items.iter().filter(|item| item.sequence > after).count();
                // A turn-banded read of a session that is still writing its
                // newest turn hands over the newest rows and drops the middle
                // of that turn, which is exactly the page a client must refuse.
                // A read without a turn band carries the same span whole.
                let omitted = (omits_live_turn_middle
                    && after == 0
                    && request.max_turns.is_some()
                    && page.len() > 2)
                    .then(|| {
                        let dropped = page.remove(1);
                        vibex_core::TimelineSequenceGap {
                            after: dropped.sequence.saturating_sub(1),
                            before: dropped.sequence.saturating_add(1),
                        }
                    })
                    .filter(|gap| !gap.is_empty());
                Ok(TimelinePage {
                    session_id: request.session_id,
                    start_sequence: page.first().map(|item| item.sequence),
                    end_sequence: page.last().map(|item| item.sequence),
                    has_older: omitted.is_some(),
                    has_newer: total_after > page.len(),
                    starts_at_turn_start: true,
                    leading_turn_start: None,
                    omitted,
                    items: page,
                })
            })
        }

        fn send_message(
            &self,
            _request: MutationRequest<SendAgentMessageRequest>,
        ) -> BackendFuture<'_, Vec<TimelineItem>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn continue_turn(
            &self,
            _request: MutationRequest<ContinueAgentTurnRequest>,
        ) -> BackendFuture<'_, Vec<TimelineItem>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn interrupt(&self, _request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, bool> {
            Box::pin(async { Ok(true) })
        }

        fn resolve_permission(
            &self,
            _request: MutationRequest<ResolvePermissionRequest>,
        ) -> BackendFuture<'_, TimelineItem> {
            let item = self.permission_resolution.clone();
            Box::pin(async move {
                item.lock()
                    .map_err(|_| BackendError::failed("mock", "mock poisoned"))?
                    .clone()
                    .ok_or_else(|| BackendError::failed("mock", "missing resolution"))
            })
        }

        fn resolve_elicitation(
            &self,
            _request: MutationRequest<ResolveElicitationRequest>,
        ) -> BackendFuture<'_, TimelineItem> {
            let item = self.elicitation_resolution.clone();
            Box::pin(async move {
                item.lock()
                    .map_err(|_| BackendError::failed("mock", "mock poisoned"))?
                    .clone()
                    .ok_or_else(|| BackendError::failed("mock", "missing resolution"))
            })
        }

        fn replace_user_message(
            &self,
            _request: MutationRequest<ReplaceUserMessagePayload>,
        ) -> BackendFuture<'_, Vec<TimelineItem>> {
            Box::pin(async { Err(BackendError::unsupported("mock", "mock")) })
        }

        fn rename_session(
            &self,
            _request: MutationRequest<RenameAgentSessionRequest>,
        ) -> BackendFuture<'_, AgentSession> {
            let session = self.session.clone();
            Box::pin(async move { Ok(session) })
        }

        fn archive_session(
            &self,
            _request: MutationRequest<VibexSessionId>,
        ) -> BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn unarchive_session(
            &self,
            _request: MutationRequest<VibexSessionId>,
        ) -> BackendFuture<'_, AgentSession> {
            let mut session = self.session.clone();
            session.archived_at_ms = None;
            Box::pin(async move { Ok(session) })
        }

        fn delete_session(
            &self,
            _request: MutationRequest<VibexSessionId>,
        ) -> BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn list_runtime_options(&self) -> BackendFuture<'_, SessionRuntimeOptionCatalog> {
            Box::pin(async {
                Ok(SessionRuntimeOptionCatalog {
                    revision: 1,
                    agents: Vec::new(),
                    auth_sources: Vec::new(),
                    options: Vec::new(),
                })
            })
        }

        fn probe_agent_runtime_options(
            &self,
            _request: MutationRequest<AgentRuntimeOptionProbeRequest>,
        ) -> BackendFuture<'_, AgentRuntimeOptionProbeResult> {
            Box::pin(async { Ok(AgentRuntimeOptionProbeResult::default()) })
        }

        fn runtime_selection(
            &self,
            _session_id: VibexSessionId,
        ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
            error_future(BackendError::unsupported("mock", "runtime not needed"))
        }

        fn set_desired_runtime(
            &self,
            _request: MutationRequest<vibex_core::SetDesiredAgentSessionRuntimeRequest>,
        ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
            error_future(BackendError::unsupported("mock", "runtime not needed"))
        }

        fn cancel_runtime_switch(
            &self,
            _request: MutationRequest<vibex_core::CancelAgentSessionRuntimeSwitchRequest>,
        ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
            error_future(BackendError::unsupported("mock", "runtime not needed"))
        }
    }

    fn session() -> AgentSession {
        AgentSession {
            id: VibexSessionId::new(),
            title: "Shared workflow".into(),
            project_id: ProjectId::new(),
            workspace_id: WorkspaceId::new(),
            workspace_root: "/fixture".into(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1,
            updated_at_ms: 1,
            last_message_at_ms: 1,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        }
    }

    fn timeline_item(
        session_id: &VibexSessionId,
        sequence: i64,
        payload: TimelinePayload,
    ) -> TimelineItem {
        TimelineItem {
            id: TimelineItemId::new(),
            session_id: session_id.clone(),
            sequence,
            timestamp_ms: sequence,
            source: if matches!(payload, TimelinePayload::UserMessage(_)) {
                TimelineSource::User
            } else {
                TimelineSource::Agent
            },
            kind: payload.kind(),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload,
        }
    }

    fn capabilities() -> DomainCapabilities {
        DomainCapabilities::available([
            BackendOperation::AgentListSessions,
            BackendOperation::AgentCreateSession,
            BackendOperation::AgentOpenSession,
            BackendOperation::AgentFetchTimeline,
            BackendOperation::AgentSendMessage,
            BackendOperation::AgentContinueTurn,
            BackendOperation::AgentInterrupt,
            BackendOperation::AgentResolveApproval,
            BackendOperation::AgentRespondElicitation,
            BackendOperation::AgentManageSession,
        ])
    }

    #[tokio::test]
    async fn agent_loads_complete_authoritative_timeline_and_rejects_stale_generation() {
        let session = session();
        let items = vec![
            timeline_item(
                &session.id,
                1,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "go".into(),
                    attachments: Vec::new(),

                    ..Default::default()
                }),
            ),
            timeline_item(
                &session.id,
                2,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "done".into(),
                    is_final: true,
                }),
            ),
        ];
        let backend = Arc::new(MockAgentBackend::new(session.clone(), items));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        let stale = controller.begin_session_load(session.id.clone()).unwrap();
        let snapshot = controller.load_session(stale.clone()).await.unwrap();
        let current = controller.begin_session_load(session.id.clone()).unwrap();
        assert!(!controller.apply_session_snapshot(&stale, Ok(snapshot.clone())));
        assert!(controller.apply_session_snapshot(&current, Ok(snapshot)));
        assert_eq!(controller.state.timeline.items.len(), 2);
        assert_eq!(controller.state.conversation_turns().len(), 1);
    }

    /// One user message per sequence, so a test can name a window by its
    /// sequence numbers alone.
    fn sequenced_items(
        session_id: &VibexSessionId,
        sequences: std::ops::RangeInclusive<i64>,
    ) -> Vec<TimelineItem> {
        sequences
            .map(|sequence| {
                timeline_item(
                    session_id,
                    sequence,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: format!("message-{sequence}"),
                        attachments: Vec::new(),
                        ..Default::default()
                    }),
                )
            })
            .collect()
    }

    fn windowed_controller(
        session: &AgentSession,
        sequences: std::ops::RangeInclusive<i64>,
        has_older: bool,
    ) -> AgentWorkflowController {
        let backend = Arc::new(MockAgentBackend::new(
            session.clone(),
            sequenced_items(&session.id, 1..=100),
        ));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.state.selected_session_id = Some(session.id.clone());
        controller.state.active_session.resolve(session.clone());
        controller
            .state
            .timeline
            .replace_authoritative(session.id.clone(), sequenced_items(&session.id, sequences));
        controller.state.timeline_has_older = has_older;
        controller
    }

    /// A cached prefix a long background run left behind is replaced, not
    /// patched.
    ///
    /// Patching it means walking every row between where the view stopped and
    /// where the session is, which is the wait a windowed open exists to
    /// remove — and it grows with how long the reader was away. Past the bound
    /// the resume is abandoned and the newest window is read instead.
    #[tokio::test]
    async fn a_prefix_left_too_far_behind_is_reopened_instead_of_replayed() {
        let session = session();
        let beyond_resume = AGENT_TIMELINE_RESUME_MAX_ITEMS as i64 + 200;
        let backend = Arc::new(MockAgentBackend::new(
            session.clone(),
            sequenced_items(&session.id, 1..=beyond_resume),
        ));
        let controller = AgentWorkflowController::new(backend, capabilities());

        let ticket = AgentSessionLoadTicket {
            generation: WorkflowViewGeneration::default(),
            session_id: session.id.clone(),
            load: TimelineLoadKind::Tail(1),
        };
        let snapshot = controller
            .load_session(ticket)
            .await
            .expect("a stale prefix must not fail the open");

        // The answer is one bounded window, not the whole history.
        assert!(
            snapshot.timeline.len() <= AGENT_TIMELINE_PAGE_LIMIT as usize,
            "the reopened window is one page, got {}",
            snapshot.timeline.len()
        );
        assert!(
            snapshot.timeline.len() < beyond_resume as usize,
            "the resume was abandoned rather than walked to the end"
        );
    }

    /// A banded window that cut the live turn is re-read without a turn band.
    ///
    /// Opening a running session reads a turn-banded window, and that window can
    /// declare a hole in the middle of the turn being written. The controller
    /// used to install nothing in that case, so the conversation opened onto an
    /// empty timeline — the reported phone bug, where the desktop had the
    /// conversation and the phone said there were no messages. The retry asks
    /// for the same span without a turn band, which cannot skip stored rows.
    #[tokio::test]
    async fn a_banded_window_that_skipped_rows_is_read_again_contiguously() {
        let session = session();
        let mut items = sequenced_items(&session.id, 1..=6);
        // A user message starts the turn, so the projection reads the page as a
        // conversation rather than as unattached activity.
        items[2].payload = TimelinePayload::UserMessage(UserMessagePayload {
            text: "keep going".into(),
            attachments: Vec::new(),
            ..Default::default()
        });
        items[2].kind = items[2].payload.kind();
        let backend = Arc::new(
            MockAgentBackend::new(session.clone(), items.clone()).omitting_live_turn_middle(),
        );
        let mut controller = AgentWorkflowController::new(backend, capabilities());

        let ticket = controller.begin_session_load(session.id.clone()).unwrap();
        let snapshot = controller.load_session(ticket.clone()).await.unwrap();
        assert!(controller.apply_session_snapshot(&ticket, Ok(snapshot)));

        // The banded answer dropped a row and the retry carried the span whole:
        // every stored row is on screen, in order.
        assert_eq!(
            controller
                .state
                .timeline
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            items.iter().map(|item| item.sequence).collect::<Vec<_>>(),
        );
        assert!(controller.state.timeline.session_id.is_some());
    }

    #[tokio::test]
    async fn older_history_prepends_below_the_window_and_stops_at_the_start() {
        let session = session();
        let mut controller = windowed_controller(&session, 5..=8, true);
        assert_eq!(controller.state.timeline_oldest_sequence(), Some(5));

        let ticket = controller.begin_timeline_before().unwrap();
        assert_eq!(ticket.before_sequence, 5);
        assert_eq!(ticket.session_id, session.id);
        assert_eq!(
            controller.state.timeline_older_status.phase,
            AsyncPhase::Loading
        );

        // Prefetch keeps a second page on the way while the reader is still
        // moving through the first, so the wait never lands on them. A third
        // is refused, which is what keeps a transcript parked at the top from
        // firing a request per keypress.
        let second = controller.begin_timeline_before().unwrap();
        assert_eq!(second.before_sequence, 5);
        assert_eq!(controller.timeline_older_in_flight(), 2);
        let pending = controller.begin_timeline_before().unwrap_err();
        assert_eq!(pending.code, "agent_timeline_older_pending");

        let page = controller
            .load_timeline_before(ticket.clone())
            .await
            .unwrap();
        assert_eq!(
            page.items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
        assert!(!page.has_older);
        assert!(controller.apply_timeline_before(&ticket, Ok(page)).unwrap());
        assert_eq!(
            controller
                .state
                .timeline
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            (1..=8).collect::<Vec<_>>()
        );
        assert!(!controller.state.timeline_has_older);
        // The prefetched sibling is still outstanding, so the display state
        // has not settled yet.
        assert_eq!(
            controller.state.timeline_older_status.phase,
            AsyncPhase::Loading
        );
        let empty = vibex_core::TimelinePage {
            session_id: session.id.clone(),
            items: Vec::new(),
            start_sequence: None,
            end_sequence: None,
            has_older: false,
            has_newer: false,
            starts_at_turn_start: true,
            leading_turn_start: None,
            omitted: None,
        };
        assert!(
            controller
                .apply_timeline_before(&second, Ok(empty))
                .unwrap()
        );
        assert_eq!(
            controller.state.timeline_older_status.phase,
            AsyncPhase::Ready
        );

        // The projection is now known to start at sequence 1, so there is
        // nothing left to ask for.
        let exhausted = controller.begin_timeline_before().unwrap_err();
        assert_eq!(exhausted.code, "agent_timeline_older_unavailable");
    }

    /// A window that skipped stored rows is not a projection of the history.
    ///
    /// `has_older` only describes the edge the page starts at, so a page can
    /// carry the session's first row and still be missing its middle — which is
    /// what a window assembled from a live turn does when its tail cap cuts.
    /// Installing such a page leaves a hole nothing fetches back, so the shared
    /// validator refuses it and the caller reads a contiguous window instead.
    #[tokio::test]
    async fn a_window_that_skipped_stored_rows_is_refused() {
        let session = session();
        let page = TimelinePage {
            session_id: session.id.clone(),
            items: sequenced_items(&session.id, 1..=4),
            start_sequence: Some(1),
            end_sequence: Some(4),
            has_older: false,
            has_newer: false,
            starts_at_turn_start: true,
            leading_turn_start: None,
            omitted: Some(vibex_core::TimelineSequenceGap {
                after: 1,
                before: 4,
            }),
        };

        let error = validate_timeline_window(&session.id, &page)
            .expect_err("a page with a hole in it is not a projectable window");
        assert_eq!(error.code, "agent_timeline_page_incomplete");

        // A page whose reported range is adjacent skips nothing and stays
        // installable: the field describes a range, it does not mark the page.
        let contiguous = TimelinePage {
            omitted: Some(vibex_core::TimelineSequenceGap {
                after: 3,
                before: 4,
            }),
            ..page
        };
        validate_timeline_window(&session.id, &contiguous).expect("an empty gap claims nothing");
    }

    #[tokio::test]
    async fn an_empty_older_page_ends_the_history_whatever_it_claims() {
        let session = session();
        let mut controller = windowed_controller(&session, 5..=8, true);
        let ticket = controller.begin_timeline_before().unwrap();
        // A page below the cursor with no items proves the history ends here,
        // even if the backend still advertises more; believing it would make
        // every scroll gesture ask for the same cursor again.
        let page = TimelinePage {
            session_id: session.id.clone(),
            items: Vec::new(),
            start_sequence: None,
            end_sequence: None,
            has_older: true,
            has_newer: true,
            starts_at_turn_start: true,
            leading_turn_start: None,
            omitted: None,
        };
        assert!(controller.apply_timeline_before(&ticket, Ok(page)).unwrap());
        assert!(!controller.state.timeline_has_older);
        assert_eq!(
            controller.state.timeline_older_status.phase,
            AsyncPhase::Ready
        );
        assert_eq!(
            controller.begin_timeline_before().unwrap_err().code,
            "agent_timeline_older_unavailable"
        );
    }

    #[tokio::test]
    async fn a_backend_that_ignores_the_before_cursor_is_rejected_and_not_asked_again() {
        let session = session();
        let backend = Arc::new(
            MockAgentBackend::new(session.clone(), sequenced_items(&session.id, 1..=8))
                .ignoring_before_cursor(),
        );
        let mut controller = AgentWorkflowController::new(backend.clone(), capabilities());
        controller.state.selected_session_id = Some(session.id.clone());
        controller.state.active_session.resolve(session.clone());
        controller
            .state
            .timeline
            .replace_authoritative(session.id.clone(), sequenced_items(&session.id, 5..=8));
        controller.state.timeline_has_older = true;

        let ticket = controller.begin_timeline_before().unwrap();
        assert_eq!(ticket.before_sequence, 5);
        // What the stale backend actually answers: a perfectly valid newest
        // page that simply is not below the cursor.
        let stale_page = backend
            .fetch_timeline(FetchTimelineRequest {
                session_id: session.id.clone(),
                after_sequence: None,
                before_sequence: Some(5),
                limit: AGENT_TIMELINE_PAGE_LIMIT,
                max_turns: None,
                max_bytes: None,
            })
            .await
            .unwrap();
        assert!(stale_page.items.iter().any(|item| item.sequence >= 5));

        let error = controller
            .apply_timeline_before(&ticket, Ok(stale_page))
            .unwrap_err();
        assert_eq!(error.code, "agent_timeline_before_page_invalid");
        // The page was not merged, and the projection stopped claiming to have
        // older history instead of retrying the same losing request forever.
        assert_eq!(
            controller
                .state
                .timeline
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            (5..=8).collect::<Vec<_>>()
        );
        assert!(!controller.state.timeline_has_older);
        assert_eq!(
            controller.state.timeline_older_status.phase,
            AsyncPhase::Failed
        );
        assert_eq!(
            controller.begin_timeline_before().unwrap_err().code,
            "agent_timeline_older_unavailable"
        );

        // The controller's own loader rejects the same answer before it ever
        // reaches the projection.
        controller.state.timeline_has_older = true;
        let ticket = controller.begin_timeline_before().unwrap();
        let error = controller.load_timeline_before(ticket).await.unwrap_err();
        assert_eq!(error.code, "agent_timeline_before_page_invalid");
    }

    #[tokio::test]
    async fn a_prepend_that_overflows_the_budget_keeps_the_oldest_items() {
        let session = session();
        let limit = AGENT_TIMELINE_MAX_ITEMS as i64;
        let backend = Arc::new(MockAgentBackend::new(session.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.state.selected_session_id = Some(session.id.clone());
        controller.state.active_session.resolve(session.clone());
        // A full window: sequences 2..=20_001.
        controller.state.timeline.replace_authoritative(
            session.id.clone(),
            sequenced_items(&session.id, 2..=limit + 1),
        );
        controller.state.timeline_has_older = true;
        assert_eq!(
            controller.state.timeline.items.len(),
            AGENT_TIMELINE_MAX_ITEMS
        );

        let ticket = controller.begin_timeline_before().unwrap();
        assert_eq!(ticket.before_sequence, 2);
        let page = TimelinePage {
            session_id: session.id.clone(),
            items: sequenced_items(&session.id, 1..=1),
            start_sequence: Some(1),
            end_sequence: Some(1),
            has_older: false,
            has_newer: true,
            starts_at_turn_start: true,
            leading_turn_start: None,
            omitted: None,
        };
        assert!(controller.apply_timeline_before(&ticket, Ok(page)).unwrap());

        // The budget is a hard cap that a prepend must never trip. The oldest
        // items survive and the newest tail is what gets dropped.
        let sequences = controller
            .state
            .timeline
            .items
            .iter()
            .map(|item| item.sequence)
            .collect::<Vec<_>>();
        assert_eq!(sequences.len(), AGENT_TIMELINE_MAX_ITEMS);
        assert_eq!(sequences.first(), Some(&1));
        assert_eq!(sequences.last(), Some(&limit));
    }

    #[test]
    fn a_stale_older_page_ticket_is_dropped_instead_of_applied() {
        let session = session();
        let mut controller = windowed_controller(&session, 5..=8, true);
        let ticket = controller.begin_timeline_before().unwrap();
        // Opening another session advances the generation; the page that
        // arrives afterwards belongs to the previous window.
        controller.begin_session_load(session.id.clone()).unwrap();
        let page = TimelinePage {
            session_id: session.id.clone(),
            items: sequenced_items(&session.id, 1..=4),
            start_sequence: Some(1),
            end_sequence: Some(4),
            has_older: false,
            has_newer: true,
            starts_at_turn_start: true,
            leading_turn_start: None,
            omitted: None,
        };
        assert!(!controller.apply_timeline_before(&ticket, Ok(page)).unwrap());
    }

    #[test]
    fn timeline_reasoning_mode_preserves_streaming_reasoning_for_compact_clients() {
        let mut running_session = session();
        running_session.state = AgentSessionState::Running;
        let mut state = AgentWorkflowState::default();
        state.active_session.resolve(running_session.clone());
        state.timeline.replace_authoritative(
            running_session.id.clone(),
            [
                timeline_item(
                    &running_session.id,
                    1,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: "Inspect the change".into(),
                        attachments: Vec::new(),

                        ..Default::default()
                    }),
                ),
                timeline_item(
                    &running_session.id,
                    2,
                    TimelinePayload::Reasoning(ReasoningPayload {
                        text: "Checking the timeline projection".into(),
                        is_final: false,
                    }),
                ),
            ],
        );

        let timeline_turn = state
            .conversation_turns_with_reasoning_mode(ReasoningDisplayMode::Timeline)
            .pop()
            .expect("running session should produce a conversation turn");
        assert!(timeline_turn.process_rows.iter().any(|row| row.kind
            == vibex_desktop_model::TimelineRowKind::Reasoning
            && row.streaming));

        let compact_turn = state
            .conversation_turns()
            .pop()
            .expect("running session should produce a compact conversation turn");
        assert!(
            compact_turn
                .process_rows
                .iter()
                .all(|row| row.kind != vibex_desktop_model::TimelineRowKind::Reasoning)
        );
    }

    #[test]
    fn pending_send_keeps_an_idle_user_turn_visibly_running() {
        let session = session();
        let backend = Arc::new(MockAgentBackend::new(session.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.state.selected_session_id = Some(session.id.clone());
        controller.state.active_session.resolve(session.clone());
        controller.state.timeline.replace_authoritative(
            session.id.clone(),
            [timeline_item(
                &session.id,
                1,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "Inspect the mobile timeline".into(),
                    attachments: Vec::new(),

                    ..Default::default()
                }),
            )],
        );

        let request = MutationRequest::new(SendAgentMessageRequest {
            mentions: Vec::new(),
            session_id: session.id.clone(),
            message_idempotency_key: "pending-message".into(),
            desired_runtime: SessionRuntimeSelection::provider(
                AgentId::parse("codex").unwrap(),
                ProviderProfileId::new(),
                "model",
            ),
            text: "Inspect the mobile timeline".into(),
            attachments: Vec::new(),
            reasoning_effort: None,
            correlation_id: None,

            delivery: UserMessageDelivery::Prompt,
            prompt_context: None,
            provenance: vibex_core::MessageProvenance::HumanInput,
        });
        controller.begin_send_message(&request).unwrap();

        let turn = controller
            .state
            .conversation_turns()
            .pop()
            .expect("pending send should retain the user turn");
        assert!(turn.user_row.is_some());
        assert!(!turn.complete);
    }

    #[test]
    fn a_removed_session_leaves_the_list_and_the_open_page() {
        // A deletion deletes the row rather than updating it, so a client learns
        // of it only from the ids. The open session goes with the row: offering
        // to keep working in a session the runtime no longer has is the failure
        // the event exists to prevent.
        let mut session = session();
        session.updated_at_ms = 10;
        let backend = Arc::new(MockAgentBackend::new(session.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.state.sessions.resolve(vec![session.clone()]);
        controller.state.selected_session_id = Some(session.id.clone());
        controller.state.active_session.resolve(session.clone());

        assert_eq!(
            controller.apply_event(BackendEvent::SessionsRemoved(vec![session.id.clone()])),
            AgentEventDecision::Applied
        );
        assert_eq!(controller.state.sessions.value, Some(Vec::new()));
        assert_eq!(controller.state.selected_session_id, None);
        assert!(controller.state.active_session.value.is_none());

        // A second arrival for the same ids changes nothing, and one for a
        // session this client never listed does not even count as a change.
        assert_eq!(
            controller.apply_event(BackendEvent::SessionsRemoved(vec![session.id])),
            AgentEventDecision::IgnoredStale
        );
    }

    #[test]
    fn session_updates_refresh_selected_and_listed_titles_without_accepting_older_snapshots() {
        let mut session = session();
        session.updated_at_ms = 10;
        let backend = Arc::new(MockAgentBackend::new(session.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.state.sessions.resolve(vec![session.clone()]);
        controller.state.selected_session_id = Some(session.id.clone());
        controller.state.active_session.resolve(session.clone());

        let mut generated = session.clone();
        generated.title = "Release plan".to_string();
        generated.updated_at_ms = 11;
        assert_eq!(
            controller.apply_event(BackendEvent::SessionUpdated(generated.clone())),
            AgentEventDecision::Applied
        );
        assert_eq!(
            controller.state.sessions.value.as_ref().unwrap()[0].title,
            "Release plan"
        );
        assert_eq!(
            controller
                .state
                .active_session
                .value
                .as_ref()
                .unwrap()
                .title,
            "Release plan"
        );

        let mut stale = session;
        stale.title = "Older title".to_string();
        assert_eq!(
            controller.apply_event(BackendEvent::SessionUpdated(stale)),
            AgentEventDecision::IgnoredStale
        );
        assert_eq!(
            controller.state.sessions.value.as_ref().unwrap()[0].title,
            "Release plan"
        );
        assert_eq!(
            controller
                .state
                .active_session
                .value
                .as_ref()
                .unwrap()
                .title,
            "Release plan"
        );
    }

    #[test]
    fn a_root_list_read_settles_the_open_sessions_turn() {
        // A remote client has no session event to hear about a settled turn:
        // the authority announces it as a sidebar invalidation, and the list
        // read that follows is the only copy of the state this client gets.
        let mut running = session();
        running.state = AgentSessionState::Running;
        running.updated_at_ms = 10;
        let backend = Arc::new(MockAgentBackend::new(running.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.state.selected_session_id = Some(running.id.clone());
        controller.state.active_session.resolve(running.clone());

        let mut settled = running.clone();
        settled.state = AgentSessionState::Idle;
        settled.updated_at_ms = 11;
        controller
            .apply_sessions(Ok(vec![settled.clone()]))
            .expect("the list read applies");
        assert_eq!(controller.state.active_session.value, Some(settled.clone()));
        assert_eq!(controller.state.sessions.value, Some(vec![settled.clone()]));

        // A read issued before the state moved cannot put the running turn
        // back, and a read that changes nothing is not one either.
        controller
            .apply_sessions(Ok(vec![running.clone()]))
            .expect("the stale read applies");
        assert_eq!(controller.state.active_session.value, Some(settled));
        assert!(!controller.reconcile_open_session(running.clone()));

        // A read while the page is still opening is not the page's state: the
        // snapshot on its way answers for this session.
        controller.state.active_session.begin();
        let mut newer = running;
        newer.updated_at_ms = 12;
        assert!(!controller.reconcile_open_session(newer));
    }

    #[test]
    fn unknown_session_updates_require_authoritative_root_membership() {
        let root = session();
        let unknown = session();
        for listed in [None, Some(Vec::new()), Some(vec![root.clone()])] {
            let backend = Arc::new(MockAgentBackend::new(root.clone(), Vec::new()));
            let mut controller = AgentWorkflowController::new(backend, capabilities());
            if let Some(sessions) = listed.clone() {
                controller.apply_sessions(Ok(sessions)).unwrap();
            }

            assert_eq!(
                controller.apply_event(BackendEvent::SessionUpdated(unknown.clone())),
                AgentEventDecision::NeedsAuthoritativeRefetch
            );
            assert_eq!(controller.state.sessions.value, listed);
            assert!(controller.state.selected_session_id.is_none());
            assert!(controller.state.active_session.value.is_none());

            // A worker stays out of the root list when the backend confirms
            // only the existing root. A real new root can enter through a
            // subsequent authoritative list, never through the event alone.
            controller.begin_sessions_refresh();
            controller.apply_sessions(Ok(vec![root.clone()])).unwrap();
            assert_eq!(controller.state.sessions.value, Some(vec![root.clone()]));
            controller
                .apply_sessions(Ok(vec![root.clone(), unknown.clone()]))
                .unwrap();
            assert_eq!(
                controller.state.sessions.value,
                Some(vec![root.clone(), unknown.clone()])
            );
        }
    }

    #[tokio::test]
    async fn root_refetch_preserves_a_team_worker_and_its_updated_metadata() {
        let root = session();
        let worker = session();
        let item = timeline_item(
            &worker.id,
            1,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "Worker result".into(),
                is_final: true,
            }),
        );
        let backend = Arc::new(MockAgentBackend::new(worker.clone(), vec![item.clone()]));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.apply_sessions(Ok(vec![root.clone()])).unwrap();
        let ticket = controller.begin_session_load(worker.id.clone()).unwrap();
        let snapshot = controller.load_session(ticket.clone()).await;
        // A root-list refresh while the worker read is outstanding must not
        // invalidate the explicit Team navigation or its load ticket.
        assert_eq!(
            controller.apply_event(BackendEvent::SessionUpdated(session())),
            AgentEventDecision::NeedsAuthoritativeRefetch
        );
        controller.begin_sessions_refresh();
        controller.apply_sessions(Ok(vec![root.clone()])).unwrap();
        assert!(controller.apply_session_snapshot(&ticket, snapshot));
        let generation = controller.state.generation;
        let mutation_generation = controller.state.mutation_generation;

        let updated = AgentSession {
            title: "Worker review finished".into(),
            updated_at_ms: worker.updated_at_ms + 1,
            ..worker.clone()
        };
        assert_eq!(
            controller.apply_event(BackendEvent::SessionUpdated(updated.clone())),
            AgentEventDecision::NeedsAuthoritativeRefetch
        );
        assert_eq!(controller.state.active_session.value, Some(updated.clone()));
        assert_eq!(controller.state.sessions.value, Some(vec![root.clone()]));
        assert_eq!(
            controller.apply_event(BackendEvent::SessionUpdated(session())),
            AgentEventDecision::NeedsAuthoritativeRefetch
        );

        for roots in [vec![root], Vec::new()] {
            controller.begin_sessions_refresh();
            controller.apply_sessions(Ok(roots)).unwrap();
            assert_eq!(
                controller.state.selected_session_id,
                Some(worker.id.clone())
            );
            assert_eq!(controller.state.active_session.value, Some(updated.clone()));
            assert_eq!(controller.state.timeline.items, vec![item.clone()]);
            assert_eq!(controller.state.generation, generation);
            assert_eq!(controller.state.mutation_generation, mutation_generation);
        }
        assert_eq!(
            controller.apply_event(BackendEvent::SessionUpdated(worker)),
            AgentEventDecision::NeedsAuthoritativeRefetch
        );
        assert_eq!(controller.state.active_session.value, Some(updated));
        assert_eq!(controller.state.sessions.value, Some(Vec::new()));
    }

    #[test]
    fn same_session_refetch_keeps_content_while_a_session_switch_clears_it() {
        let session = session();
        let item = timeline_item(
            &session.id,
            1,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "completed response".into(),
                is_final: true,
            }),
        );
        let backend = Arc::new(MockAgentBackend::new(session.clone(), vec![item.clone()]));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.state.selected_session_id = Some(session.id.clone());
        controller.state.active_session.resolve(session.clone());
        controller.state.timeline_status.resolve(());
        controller
            .state
            .timeline
            .replace_authoritative(session.id.clone(), [item]);

        controller
            .begin_session_load(session.id.clone())
            .expect("same-session refetch should start");

        assert_eq!(controller.state.active_session.phase, AsyncPhase::Loading);
        assert_eq!(controller.state.active_session.value, Some(session));
        assert_eq!(controller.state.timeline_status.value, Some(()));
        assert_eq!(controller.state.timeline.items.len(), 1);
        assert_eq!(controller.state.conversation_turns().len(), 1);

        controller
            .begin_session_load(VibexSessionId::new())
            .expect("session switch should start");

        assert!(controller.state.active_session.value.is_none());
        assert!(controller.state.timeline_status.value.is_none());
        assert!(controller.state.timeline.items.is_empty());
    }

    #[test]
    fn a_persisted_prefix_resumes_from_its_last_sequence() {
        let session = session();
        let backend = Arc::new(MockAgentBackend::new(session.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());

        let ticket = controller
            .begin_session_load_after(session.id.clone(), Some(7))
            .expect("a persisted prefix should resume");

        assert_eq!(ticket.load, TimelineLoadKind::Tail(7));
    }

    #[test]
    fn a_stale_persisted_prefix_is_replaced_when_the_tail_is_not_contiguous() {
        let session = session();
        let backend = Arc::new(MockAgentBackend::new(session.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        let ticket = controller
            .begin_session_load_after(session.id.clone(), Some(1))
            .expect("a persisted prefix should resume");
        assert_eq!(ticket.load, TimelineLoadKind::Tail(1));
        assert!(controller.seed_timeline_prefix(
            &session.id,
            vec![timeline_item(
                &session.id,
                1,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "old".into(),
                    ..Default::default()
                }),
            )],
            true,
        ));

        // The tail read found the prefix too old and answered with a fresh
        // window; appending it would leave rows 2..100 missing.
        let snapshot = AgentSessionSnapshot {
            session: session.clone(),
            timeline: vec![timeline_item(
                &session.id,
                100,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "new".into(),
                    ..Default::default()
                }),
            )],
            runtime_selection: None,
            timeline_has_older: true,
        };
        assert!(controller.apply_session_snapshot(&ticket, Ok(snapshot)));
        assert_eq!(
            controller
                .state
                .timeline
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![100]
        );
    }

    #[test]
    fn an_empty_tail_keeps_the_persisted_prefix_on_screen() {
        let session = session();
        let backend = Arc::new(MockAgentBackend::new(session.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        let ticket = controller
            .begin_session_load_after(session.id.clone(), Some(3))
            .expect("a persisted prefix should resume");
        assert_eq!(ticket.load, TimelineLoadKind::Tail(3));
        assert!(controller.seed_timeline_prefix(
            &session.id,
            vec![
                timeline_item(
                    &session.id,
                    1,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: "first".into(),
                        ..Default::default()
                    }),
                ),
                timeline_item(
                    &session.id,
                    3,
                    TimelinePayload::AgentMessage(AgentMessagePayload {
                        text: "last".into(),
                        is_final: true,
                    }),
                ),
            ],
            true,
        ));

        // The persisted window is not contiguous (row 2 was compacted), and
        // the tail read found nothing newer. The empty answer must not erase
        // the conversation the reader is already looking at.
        let snapshot = AgentSessionSnapshot {
            session: session.clone(),
            timeline: Vec::new(),
            runtime_selection: None,
            timeline_has_older: true,
        };
        assert!(controller.apply_session_snapshot(&ticket, Ok(snapshot)));
        assert_eq!(
            controller
                .state
                .timeline
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![1, 3]
        );
    }

    #[tokio::test]
    async fn switching_back_to_cached_session_renders_prefix_and_refreshes_tail_incrementally() {
        let session = session();
        let items = vec![
            timeline_item(
                &session.id,
                1,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "go".into(),
                    attachments: Vec::new(),

                    ..Default::default()
                }),
            ),
            timeline_item(
                &session.id,
                2,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "done".into(),
                    is_final: true,
                }),
            ),
        ];
        let backend = Arc::new(MockAgentBackend::new(session.clone(), items));
        let mut controller = AgentWorkflowController::new(backend.clone(), capabilities());
        let first = controller.begin_session_load(session.id.clone()).unwrap();
        assert_eq!(first.load, TimelineLoadKind::Cold);
        let snapshot = controller.load_session(first.clone()).await.unwrap();
        assert!(controller.apply_session_snapshot(&first, Ok(snapshot)));

        // The Agent keeps working while another session is selected.
        for sequence in 3..=4 {
            backend.timeline.lock().unwrap().push(timeline_item(
                &session.id,
                sequence,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: format!("update {sequence}"),
                    is_final: true,
                }),
            ));
        }
        controller
            .begin_session_load(VibexSessionId::new())
            .expect("switching away should start");

        let back = controller.begin_session_load(session.id.clone()).unwrap();
        assert_eq!(back.load, TimelineLoadKind::Tail(2));
        assert_eq!(controller.state.active_session.phase, AsyncPhase::Loading);
        assert_eq!(
            controller.state.active_session.value.as_ref().unwrap().id,
            session.id
        );
        assert_eq!(
            controller
                .state
                .timeline
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );

        // Only the tail after the cached prefix is fetched.
        let tail = controller.load_session(back.clone()).await.unwrap();
        assert_eq!(
            tail.timeline
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![3, 4]
        );

        // A failed refresh keeps the cached prefix visible.
        assert!(controller.apply_session_snapshot(
            &back,
            Err(BackendError::failed(
                "backend_unavailable",
                "refresh failed"
            ))
        ));
        assert_eq!(controller.state.timeline.items.len(), 2);

        assert!(controller.apply_session_snapshot(&back, Ok(tail)));
        assert_eq!(
            controller
                .state
                .timeline
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
        assert_eq!(controller.state.active_session.phase, AsyncPhase::Ready);
        assert_eq!(controller.state.timeline_status.phase, AsyncPhase::Ready);
    }

    #[tokio::test]
    async fn lagged_live_timeline_does_not_overwrite_the_cached_complete_prefix() {
        let session = session();
        let items = vec![timeline_item(
            &session.id,
            1,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "one".into(),
                is_final: true,
            }),
        )];
        let backend = Arc::new(MockAgentBackend::new(session.clone(), items));
        let mut controller = AgentWorkflowController::new(backend.clone(), capabilities());
        let first = controller.begin_session_load(session.id.clone()).unwrap();
        let snapshot = controller.load_session(first.clone()).await.unwrap();
        assert!(controller.apply_session_snapshot(&first, Ok(snapshot)));

        // A dropped event leaves a sequence gap in the live model: sequence 3
        // arrives without 2. The gapped model must not replace the cached
        // complete prefix, or the missing item could never be recovered.
        let gap_item = timeline_item(
            &session.id,
            3,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "three".into(),
                is_final: true,
            }),
        );
        assert!(controller.state.timeline.apply_live(TimelineLiveEvent {
            session_id: session.id.clone(),
            sequence: 3,
            item: gap_item,
        }));
        assert!(controller.state.timeline.needs_authoritative_refetch);
        for (sequence, text) in [(2, "two"), (3, "three")] {
            backend.timeline.lock().unwrap().push(timeline_item(
                &session.id,
                sequence,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: text.into(),
                    is_final: true,
                }),
            ));
        }
        controller
            .begin_session_load(VibexSessionId::new())
            .expect("switching away should start");

        let back = controller.begin_session_load(session.id.clone()).unwrap();
        assert_eq!(back.load, TimelineLoadKind::Tail(1));
        assert_eq!(
            controller
                .state
                .timeline
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![1]
        );

        // The tail fetch after the cached prefix repairs the gap.
        let tail = controller.load_session(back.clone()).await.unwrap();
        assert_eq!(
            tail.timeline
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        assert!(controller.apply_session_snapshot(&back, Ok(tail)));
        assert_eq!(
            controller
                .state
                .timeline
                .items
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert!(!controller.state.timeline.needs_authoritative_refetch);
    }

    #[test]
    fn session_cache_evicts_least_recently_used_and_respects_byte_budget() {
        fn put_entry(cache: &mut AgentSessionCache, timeline_len: usize) -> VibexSessionId {
            let session = session();
            cache.put(CachedAgentSession {
                session: session.clone(),
                timeline: vec![
                    timeline_item(
                        &session.id,
                        1,
                        TimelinePayload::AgentMessage(AgentMessagePayload {
                            text: "done".into(),
                            is_final: true,
                        })
                    );
                    timeline_len
                ],
                runtime_selection: None,
                timeline_has_older: false,
            });
            session.id
        }

        /// One cached item that costs roughly `bytes` payload bytes.
        fn put_sized_entry(cache: &mut AgentSessionCache, bytes: usize) -> VibexSessionId {
            let session = session();
            cache.put(CachedAgentSession {
                session: session.clone(),
                timeline: vec![timeline_item(
                    &session.id,
                    1,
                    TimelinePayload::AgentMessage(AgentMessagePayload {
                        text: "x".repeat(bytes),
                        is_final: true,
                    }),
                )],
                runtime_selection: None,
                timeline_has_older: false,
            });
            session.id
        }

        let mut cache = AgentSessionCache::default();
        let mut ids = Vec::new();
        for _ in 0..AGENT_SESSION_CACHE_SESSION_LIMIT {
            ids.push(put_entry(&mut cache, 0));
        }
        assert_eq!(cache.entries.len(), AGENT_SESSION_CACHE_SESSION_LIMIT);

        // Refreshing the oldest entry makes it most-recently used, so the
        // next eviction drops the new least-recently-used tail instead.
        let oldest = ids[0].clone();
        let refreshed = cache.take(&oldest).expect("oldest entry is cached");
        cache.put(refreshed);
        assert_eq!(cache.entries[0].0, oldest);
        let lru_tail = ids[1].clone();
        let fresh = put_entry(&mut cache, 0);
        assert!(cache.entries.len() <= AGENT_SESSION_CACHE_SESSION_LIMIT);
        assert!(!cache.entries.iter().any(|(id, _)| *id == lru_tail));
        assert!(cache.entries.iter().any(|(id, _)| *id == oldest));
        assert!(cache.entries.iter().any(|(id, _)| *id == fresh));

        // A single snapshot larger than the whole budget is never cached: it
        // would evict every other session and still not fit.
        let oversized = put_sized_entry(&mut cache, AGENT_SESSION_CACHE_BYTE_BUDGET + 1);
        assert!(!cache.entries.iter().any(|(id, _)| *id == oversized));

        // Byte pressure evicts down to the floor, never below it, even when
        // each entry is large enough that two of them exceed the budget.
        let mut pressured = AgentSessionCache::default();
        for _ in 0..6 {
            put_sized_entry(&mut pressured, AGENT_SESSION_CACHE_BYTE_BUDGET / 3);
        }
        assert!(pressured.entries.len() >= AGENT_SESSION_CACHE_MIN_SESSIONS);
        assert!(pressured.entries.len() < 6);
        assert!(
            pressured
                .entries
                .iter()
                .map(|(_, entry)| cached_session_bytes(&entry.timeline))
                .sum::<usize>()
                <= AGENT_SESSION_CACHE_BYTE_BUDGET * 2
        );
    }

    #[test]
    fn runtime_selection_event_without_switch_projection_applies_to_selected_session() {
        let session = session();
        let selection = SessionRuntimeSelection::provider(
            AgentId::parse("claude").unwrap(),
            ProviderProfileId::new(),
            "claude-sonnet",
        );
        let backend = Arc::new(MockAgentBackend::new(session.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.state.selected_session_id = Some(session.id.clone());
        controller.state.runtime_selection.begin();

        let decision = controller.apply_event(BackendEvent::RuntimeSelection(
            vibex_core::AgentSessionRuntimeSelectionEvent {
                session_id: session.id.clone(),
                state: AgentSessionRuntimeSelectionState {
                    desired: selection.clone(),
                    effective: selection,
                    status: vibex_core::SessionRuntimeSelectionStatus::Ready,
                    session_revision: 2,
                    selection_revision: 1,
                    current_binding_id: None,
                    activation_generation: 1,
                    pending_switch_id: None,
                    actionable_error: None,
                },
                event: None,
            },
        ));

        assert_eq!(decision, AgentEventDecision::Applied);
        assert_eq!(controller.state.runtime_selection.phase, AsyncPhase::Ready);
    }

    #[test]
    fn compact_approval_is_prominent_touch_discoverable_and_deduplicated() {
        let session = session();
        let request = PermissionRequest {
            id: RequestId::new(),
            session_id: session.id.clone(),
            project_id: Some(session.project_id.clone()),
            workspace_id: Some(session.workspace_id.clone()),
            provider_request_id: None,
            risk_category: PermissionRiskCategory::Command,
            title: "Run tests?".into(),
            details: vec![PermissionActionDetail {
                label: "Command".into(),
                value: "cargo test".into(),
            }],
            allowed_responses: vec![
                PermissionResponseKind::Approve,
                PermissionResponseKind::Deny,
            ],
            response_options: vec![
                PermissionResponseOption {
                    option_id: "allow-once".into(),
                    label: "Allow".into(),
                    response: PermissionResponseKind::Approve,
                },
                PermissionResponseOption {
                    option_id: "allow-cargo-prefix".into(),
                    label: "Allow commands starting with cargo".into(),
                    response: PermissionResponseKind::AlwaysAllowForSession,
                },
                PermissionResponseOption {
                    option_id: "reject-once".into(),
                    label: "Reject".into(),
                    response: PermissionResponseKind::Deny,
                },
            ],
            status: PermissionRequestStatus::Pending,
            requested_at_ms: 1,
            expires_at_ms: None,
        };
        let backend = Arc::new(MockAgentBackend::new(session.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.state.selected_session_id = Some(session.id.clone());
        controller.state.generation = WorkflowViewGeneration(1);
        controller.state.timeline.replace_authoritative(
            session.id.clone(),
            [
                timeline_item(
                    &session.id,
                    1,
                    TimelinePayload::PermissionRequest(request.clone()),
                ),
                timeline_item(
                    &session.id,
                    2,
                    TimelinePayload::PermissionRequest(request.clone()),
                ),
            ],
        );
        let surfaces = controller.state.approval_surfaces(ShellKind::Compact);
        assert_eq!(surfaces.len(), 1);
        assert!(surfaces[0].high_priority);
        assert!(surfaces[0].is_touch_discoverable());
        assert_eq!(surfaces[0].presentation, crate::ApprovalPresentation::Sheet);
        assert_eq!(surfaces[0].response_options, request.response_options);

        let resolution = ResolvePermissionRequest {
            session_id: session.id.clone(),
            request_id: request.id.clone(),
            resolution: PermissionResolution {
                request_id: request.id,
                session_id: session.id.clone(),
                response: PermissionResponseKind::Approve,
                responder_device_id: None,
                provider_resolution_id: None,
                note: None,
                responder: None,
                resolved_at_ms: 2,
            },
        };
        let mutation = MutationRequest::new(resolution);
        controller.begin_resolve_permission(&mutation).unwrap();
        assert_eq!(
            controller
                .begin_resolve_permission(&mutation)
                .unwrap_err()
                .code,
            "agent_permission_resolution_pending"
        );
    }

    #[test]
    fn elicitation_draft_builds_typed_answers_and_validates_fields() {
        let session_id = VibexSessionId::new();
        let request = ElicitationRequest {
            id: RequestId::new(),
            session_id: session_id.clone(),
            provider_request_id: None,
            tool_call_id: None,
            message: "Configure the run".into(),
            title: Some("Configuration".into()),
            description: None,
            fields: vec![
                ElicitationField {
                    id: "name".into(),
                    title: "Name".into(),
                    description: None,
                    required: true,
                    kind: ElicitationFieldKind::Text {
                        min_length: Some(2),
                        max_length: Some(20),
                        pattern: None,
                        format: None,
                        default: None,
                        options: Vec::new(),
                    },
                },
                ElicitationField {
                    id: "count".into(),
                    title: "Count".into(),
                    description: None,
                    required: true,
                    kind: ElicitationFieldKind::Integer {
                        minimum: Some(1),
                        maximum: Some(3),
                        default: Some(2),
                    },
                },
                ElicitationField {
                    id: "confirm".into(),
                    title: "Confirm".into(),
                    description: None,
                    required: true,
                    kind: ElicitationFieldKind::Boolean {
                        default: Some(true),
                    },
                },
                ElicitationField {
                    id: "tags".into(),
                    title: "Tags".into(),
                    description: None,
                    required: true,
                    kind: ElicitationFieldKind::MultiSelect {
                        options: vec![
                            ElicitationOption {
                                value: "rust".into(),
                                title: "Rust".into(),
                                description: None,
                            },
                            ElicitationOption {
                                value: "ui".into(),
                                title: "UI".into(),
                                description: None,
                            },
                        ],
                        min_items: Some(1),
                        max_items: Some(2),
                        default: vec!["rust".into()],
                    },
                },
            ],
            status: ElicitationRequestStatus::Pending,
            requested_at_ms: 1,
        };
        let mut draft = ElicitationFormDraft::from_request(&request);
        draft.set_text("name", "Ada");
        draft.toggle_multi_option("tags", "ui");
        let payload = draft
            .resolve_request(&request, ElicitationResolutionAction::Accept, 2)
            .unwrap();
        assert_eq!(payload.session_id, session_id);
        assert_eq!(
            payload.resolution.answers.get("name"),
            Some(&ElicitationAnswerValue::String("Ada".into()))
        );
        assert_eq!(
            payload.resolution.answers.get("count"),
            Some(&ElicitationAnswerValue::Integer(2))
        );
        assert_eq!(
            payload.resolution.answers.get("confirm"),
            Some(&ElicitationAnswerValue::Boolean(true))
        );
        assert_eq!(
            payload.resolution.answers.get("tags"),
            Some(&ElicitationAnswerValue::StringArray(vec![
                "rust".into(),
                "ui".into(),
            ]))
        );

        draft.set_text("count", "not-an-integer");
        assert_eq!(
            draft
                .resolve_request(&request, ElicitationResolutionAction::Accept, 3)
                .unwrap_err()
                .code,
            "elicitation_answer_invalid"
        );
    }

    #[test]
    fn elicitation_surface_and_resolution_are_deduplicated_and_fenced() {
        let session = session();
        let request = ElicitationRequest {
            id: RequestId::new(),
            session_id: session.id.clone(),
            provider_request_id: None,
            tool_call_id: None,
            message: "Continue?".into(),
            title: None,
            description: None,
            fields: Vec::new(),
            status: ElicitationRequestStatus::Pending,
            requested_at_ms: 1,
        };
        let backend = Arc::new(MockAgentBackend::new(session.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.state.selected_session_id = Some(session.id.clone());
        controller.state.generation = WorkflowViewGeneration(1);
        controller.state.timeline.replace_authoritative(
            session.id.clone(),
            [
                timeline_item(
                    &session.id,
                    1,
                    TimelinePayload::ElicitationRequest(request.clone()),
                ),
                timeline_item(
                    &session.id,
                    2,
                    TimelinePayload::ElicitationRequest(request.clone()),
                ),
            ],
        );
        let surfaces = controller.state.elicitation_surfaces(ShellKind::Compact);
        assert_eq!(surfaces.len(), 1);
        assert!(surfaces[0].high_priority);
        assert!(surfaces[0].is_touch_discoverable());
        assert_eq!(surfaces[0].presentation, crate::ApprovalPresentation::Sheet);

        let payload = ElicitationFormDraft::from_request(&request)
            .resolve_request(&request, ElicitationResolutionAction::Decline, 2)
            .unwrap();
        let mutation = MutationRequest::new(payload.clone());
        let ticket = controller.begin_resolve_elicitation(&mutation).unwrap();
        assert_eq!(
            controller
                .begin_resolve_elicitation(&mutation)
                .unwrap_err()
                .code,
            "agent_elicitation_resolution_pending"
        );
        let item = timeline_item(
            &session.id,
            3,
            TimelinePayload::ElicitationResolution(payload.resolution),
        );
        assert!(controller.apply_elicitation_mutation(&ticket, request.id.as_str(), Ok(item),));
        assert!(
            !controller
                .state
                .pending_elicitation_resolution(request.id.as_str())
        );
        assert!(
            controller
                .state
                .elicitation_surfaces(ShellKind::Compact)
                .is_empty()
        );
    }

    #[test]
    fn agent_message_ticket_is_session_and_generation_fenced() {
        let session = session();
        let backend = Arc::new(MockAgentBackend::new(session.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.state.selected_session_id = Some(session.id.clone());
        controller.state.generation = WorkflowViewGeneration(4);
        controller
            .state
            .timeline
            .replace_authoritative(session.id.clone(), Vec::new());
        let request = MutationRequest::new(SendAgentMessageRequest {
            mentions: Vec::new(),
            session_id: session.id.clone(),
            message_idempotency_key: "message-1".into(),
            desired_runtime: SessionRuntimeSelection::provider(
                AgentId::parse("codex").unwrap(),
                ProviderProfileId::new(),
                "model",
            ),
            text: "hello".into(),
            attachments: Vec::new(),
            reasoning_effort: None,
            correlation_id: Some(CorrelationId::new()),

            delivery: UserMessageDelivery::Prompt,
            prompt_context: None,
            provenance: vibex_core::MessageProvenance::HumanInput,
        });
        let ticket = controller.begin_send_message(&request).unwrap();
        // A same-session authoritative reload advances the view generation but
        // must keep the accepted mutation applicable.
        controller.state.generation = WorkflowViewGeneration(5);
        assert!(controller.apply_timeline_mutation(&ticket, Ok(Vec::new())));
        assert_eq!(controller.state.latest_mutation.phase, AsyncPhase::Ready);

        // Switching sessions advances the mutation generation and fences the
        // stale ticket out.
        let stale = controller.begin_send_message(&request).unwrap();
        controller.state.mutation_generation.advance();
        controller.state.pending_mutations.clear();
        assert!(!controller.apply_timeline_mutation(&stale, Ok(Vec::new())));
    }

    #[test]
    fn agent_mutation_rejects_cross_session_timeline_items() {
        let session = session();
        let backend = Arc::new(MockAgentBackend::new(session.clone(), Vec::new()));
        let mut controller = AgentWorkflowController::new(backend, capabilities());
        controller.state.selected_session_id = Some(session.id.clone());
        controller.state.generation = WorkflowViewGeneration(1);
        controller
            .state
            .timeline
            .replace_authoritative(session.id.clone(), Vec::new());
        let request = MutationRequest::new(SendAgentMessageRequest {
            mentions: Vec::new(),
            session_id: session.id.clone(),
            message_idempotency_key: "message-2".into(),
            desired_runtime: SessionRuntimeSelection::provider(
                AgentId::parse("codex").unwrap(),
                ProviderProfileId::new(),
                "model",
            ),
            text: "hello".into(),
            attachments: Vec::new(),
            reasoning_effort: None,
            correlation_id: None,

            delivery: UserMessageDelivery::Prompt,
            prompt_context: None,
            provenance: vibex_core::MessageProvenance::HumanInput,
        });
        let ticket = controller.begin_send_message(&request).unwrap();
        let other_session = VibexSessionId::new();
        let item = timeline_item(
            &other_session,
            1,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "private wrong-session response".into(),
                is_final: true,
            }),
        );
        assert!(controller.apply_timeline_mutation(&ticket, Ok(vec![item])));
        assert_eq!(
            controller
                .state
                .latest_mutation
                .error
                .as_ref()
                .map(|error| error.code.as_str()),
            Some("agent_mutation_response_mismatch")
        );
        assert!(controller.state.timeline.items.is_empty());
    }

    #[test]
    fn agent_state_and_snapshot_debug_redact_session_and_timeline_text() {
        let mut session = session();
        session.title = "private session title".into();
        session.workspace_root = "/private/workspace/root".into();
        let item = timeline_item(
            &session.id,
            1,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "private timeline response".into(),
                is_final: true,
            }),
        );
        let snapshot = AgentSessionSnapshot {
            session: session.clone(),
            timeline: vec![item.clone()],
            runtime_selection: None,
            timeline_has_older: false,
        };
        let mut state = AgentWorkflowState::default();
        state.sessions.resolve(vec![session.clone()]);
        state.active_session.resolve(session.clone());
        state
            .timeline
            .replace_authoritative(session.id.clone(), [item]);
        let debug = format!("{state:?} {snapshot:?}");
        for secret in [
            "private session title",
            "/private/workspace/root",
            "private timeline response",
        ] {
            assert!(!debug.contains(secret), "debug leaked {secret}");
        }
        assert!(debug.contains("timeline_item_count"));
    }
}

#[cfg(test)]
mod terminal_session_display_tests {
    use super::*;
    use vibex_core::{
        AgentId, AgentSessionSafety, SessionTransport, TerminalActivity, TerminalActivitySource,
        TerminalSessionFacts, VibexSessionId, WorkspaceMode,
    };

    fn session(transport: SessionTransport, activity: Option<TerminalActivity>) -> AgentSession {
        let now = 1;
        AgentSession {
            id: VibexSessionId::new(),
            title: "s".to_string(),
            project_id: vibex_core::ProjectId::new(),
            workspace_id: vibex_core::WorkspaceId::new(),
            workspace_root: "/tmp".to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("claude").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport,
            terminal: activity.map(|activity| {
                Box::new(TerminalSessionFacts {
                    activity,
                    source: TerminalActivitySource::Screen,
                    observed_at_ms: now,
                    ..Default::default()
                })
            }),
        }
    }

    /// An ACP session answers with its own state; the observation field is not a
    /// second source of truth for it.
    #[test]
    fn an_acp_session_keeps_its_lifecycle_state() {
        let mut acp = session(SessionTransport::Acp, None);
        acp.state = AgentSessionState::Running;
        assert_eq!(display_state(&acp), AgentSessionState::Running);
        assert!(!is_terminal_session(&acp));
        assert_eq!(acp.terminal_activity(), None);
    }

    /// A terminal session reports the Agent's activity, which is the question
    /// every list actually asks.
    #[test]
    fn a_terminal_session_reports_its_agent_activity() {
        assert_eq!(
            display_state(&session(
                SessionTransport::Terminal,
                Some(TerminalActivity::Working)
            )),
            AgentSessionState::Running
        );
        assert_eq!(
            display_state(&session(
                SessionTransport::Terminal,
                Some(TerminalActivity::Waiting)
            )),
            AgentSessionState::NeedsInput
        );
        assert_eq!(
            display_state(&session(
                SessionTransport::Terminal,
                Some(TerminalActivity::Idle)
            )),
            AgentSessionState::Idle
        );
        // A program that reported a failure is still running, and the row has
        // to say so: drawing it as idle would hide the one thing the reader
        // needs to look at.
        assert_eq!(
            display_state(&session(
                SessionTransport::Terminal,
                Some(TerminalActivity::Failed)
            )),
            AgentSessionState::Error
        );
    }

    /// `Unknown` is not `Idle`: a session whose observation has not landed, or
    /// has aged out, keeps reporting its lifecycle state rather than claiming
    /// the Agent is resting.
    #[test]
    fn an_unobserved_terminal_session_does_not_claim_idleness() {
        let mut failed = session(SessionTransport::Terminal, None);
        failed.state = AgentSessionState::Error;
        assert_eq!(display_state(&failed), AgentSessionState::Error);

        let unknown = session(SessionTransport::Terminal, Some(TerminalActivity::Unknown));
        assert_eq!(display_state(&unknown), AgentSessionState::Idle);
        // And a failed launch is not overwritten by an observation.
        let mut error_with_unknown = unknown.clone();
        error_with_unknown.state = AgentSessionState::Error;
        assert_eq!(display_state(&error_with_unknown), AgentSessionState::Error);
    }

    /// A terminal session is what a layout keys off to say where the
    /// conversation lives.
    #[test]
    fn terminal_sessions_are_identifiable() {
        assert!(is_terminal_session(&session(
            SessionTransport::Terminal,
            None
        )));
        assert!(!is_terminal_session(&session(SessionTransport::Acp, None)));
    }

    /// Every surface resolves the same answer from the same place.
    ///
    /// The desktop drawer, the phone list, the TUI and the workspace aggregates
    /// all fold a terminal observation in, so the projection has to live on the
    /// session both of them hold rather than in each layout. A copy here that
    /// drifted from the core one is how the sidebar and the workspace card
    /// ended up disagreeing about one session.
    #[test]
    fn the_shared_projection_is_the_sessions_own() {
        for activity in [
            TerminalActivity::Working,
            TerminalActivity::Waiting,
            TerminalActivity::Failed,
            TerminalActivity::Idle,
            TerminalActivity::Unknown,
        ] {
            let terminal = session(SessionTransport::Terminal, Some(activity));
            assert_eq!(display_state(&terminal), terminal.display_state());
        }
        let acp = session(SessionTransport::Acp, None);
        assert_eq!(display_state(&acp), acp.display_state());
    }
}
